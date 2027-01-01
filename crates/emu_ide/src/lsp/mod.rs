//! Multiplexed Language Server Protocol (LSP) client exposing 14 semantic IDE operations
//! plus an automatic `PostEditHook` feeding fresh diagnostics back to `emu` after edits.

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
    tools_api::PostEditHook,
};
use emu_protocol::acp::ToolCallDiff;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

#[derive(Debug, Clone)]
pub struct LspServerPreset {
    pub language_id: &'static str,
    pub extensions: &'static [&'static str],
    pub command: &'static str,
    pub args: &'static [&'static str],
}

pub const DEFAULT_LSP_PRESETS: &[LspServerPreset] = &[
    LspServerPreset {
        language_id: "rust",
        extensions: &["rs"],
        command: "rust-analyzer",
        args: &[],
    },
    LspServerPreset {
        language_id: "typescript",
        extensions: &["ts", "tsx", "js", "jsx", "mjs", "cjs"],
        command: "typescript-language-server",
        args: &["--stdio"],
    },
    LspServerPreset {
        language_id: "python",
        extensions: &["py"],
        command: "pyright-langserver",
        args: &["--stdio"],
    },
    LspServerPreset {
        language_id: "go",
        extensions: &["go"],
        command: "gopls",
        args: &["serve"],
    },
    LspServerPreset {
        language_id: "c",
        extensions: &["c", "h", "cpp", "hpp", "cc"],
        command: "clangd",
        args: &[],
    },
    LspServerPreset {
        language_id: "zig",
        extensions: &["zig"],
        command: "zls",
        args: &[],
    },
];

pub struct LspConnection {
    language_id: String,
    stdin: AsyncMutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>,
    diagnostics: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    open_versions: Mutex<HashMap<String, i64>>,
    next_id: AtomicI64,
    _child: AsyncMutex<Child>,
}

impl LspConnection {
    pub async fn spawn(
        language_id: &str,
        command: &str,
        args: &[&str],
        root_dir: &Path,
    ) -> Result<Arc<Self>> {
        let mut child = Command::new(command)
            .args(args)
            .current_dir(root_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawning LSP server `{command}`"))?;

        let stdin = child.stdin.take().context("LSP child missing stdin")?;
        let stdout = child.stdout.take().context("LSP child missing stdout")?;

        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let diagnostics: Arc<Mutex<HashMap<String, Vec<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_r = pending.clone();
        let diags_r = diagnostics.clone();

        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut content_len: Option<usize> = None;
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = trimmed.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().ok();
                    }
                }
                let Some(len) = content_len else {
                    continue;
                };
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).await.is_err() {
                    return;
                }
                let Ok(val) = serde_json::from_slice::<Value>(&body) else {
                    continue;
                };

                if let Some(id) = val.get("id").and_then(|v| v.as_i64())
                    && val.get("method").is_none()
                    && let Some(tx) = pending_r.lock().remove(&id)
                {
                    if let Some(err) = val.get("error") {
                        let _ = tx.send(Err(anyhow::anyhow!("LSP error: {err}")));
                    } else {
                        let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                    }
                } else if val.get("method").and_then(|v| v.as_str())
                    == Some("textDocument/publishDiagnostics")
                    && let Some(uri) = val.pointer("/params/uri").and_then(|v| v.as_str())
                {
                    let list = val
                        .pointer("/params/diagnostics")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    diags_r.lock().insert(uri.to_string(), list);
                }
            }
        });

        let conn = Arc::new(Self {
            language_id: language_id.to_string(),
            stdin: AsyncMutex::new(stdin),
            pending,
            diagnostics,
            open_versions: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            _child: AsyncMutex::new(child),
        });

        let root_uri = path_to_uri(root_dir)?;
        let _ = conn
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri,
                    "capabilities": {
                        "textDocument": {
                            "publishDiagnostics": {},
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "rename": { "prepareSupport": true },
                            "codeAction": {}
                        },
                        "workspace": {
                            "applyEdit": true,
                            "fileOperations": { "willRename": true }
                        }
                    }
                }),
            )
            .await?;
        conn.notify("initialized", json!({})).await?;
        Ok(conn)
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().insert(id, tx);
        let payload = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        self.write_framed(&payload).await?;
        tokio::time::timeout(std::time::Duration::from_secs(20), rx)
            .await
            .context("LSP request timed out")??
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let payload = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }))?;
        self.write_framed(&payload).await
    }

    async fn write_framed(&self, payload: &[u8]) -> Result<()> {
        let header = format!("Content-Length: {}\r\n\r\n", payload.len());
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(header.as_bytes()).await?;
        stdin.write_all(payload).await?;
        stdin.flush().await?;
        Ok(())
    }

    pub async fn sync_document(&self, path: &Path) -> Result<String> {
        let uri = path_to_uri(path)?;
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let next_ver = {
            let mut map = self.open_versions.lock();
            let v = map.entry(uri.clone()).or_insert(0);
            *v += 1;
            *v
        };
        if next_ver == 1 {
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri,
                        "languageId": self.language_id,
                        "version": 1,
                        "text": text
                    }
                }),
            )
            .await?;
        } else {
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": next_ver },
                    "contentChanges": [{ "text": text }]
                }),
            )
            .await?;
        }
        Ok(uri)
    }

    pub fn cached_diagnostics(&self, uri: &str) -> Vec<Value> {
        self.diagnostics.lock().get(uri).cloned().unwrap_or_default()
    }
}

pub struct LspManager {
    root_dir: PathBuf,
    conns: AsyncMutex<HashMap<String, Arc<LspConnection>>>,
    custom_overrides: Mutex<HashMap<String, (String, Vec<String>)>>,
}

impl LspManager {
    pub fn new(root_dir: PathBuf) -> Self {
        Self {
            root_dir,
            conns: AsyncMutex::new(HashMap::new()),
            custom_overrides: Mutex::new(HashMap::new()),
        }
    }

    pub fn set_custom_server(&self, language_id: impl Into<String>, cmd: impl Into<String>, args: Vec<String>) {
        self.custom_overrides
            .lock()
            .insert(language_id.into(), (cmd.into(), args));
    }

    pub async fn connection_for_path(&self, path: &Path) -> Result<Arc<LspConnection>> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let preset = DEFAULT_LSP_PRESETS
            .iter()
            .find(|p| p.extensions.contains(&ext.as_str()))
            .with_context(|| format!("no LSP preset for extension `.{ext}`"))?;

        let mut map = self.conns.lock().await;
        if let Some(conn) = map.get(preset.language_id) {
            return Ok(conn.clone());
        }

        let custom = self.custom_overrides.lock().get(preset.language_id).cloned();
        let conn = if let Some((cmd, args)) = custom {
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            LspConnection::spawn(preset.language_id, &cmd, &arg_refs, &self.root_dir).await?
        } else {
            LspConnection::spawn(preset.language_id, preset.command, preset.args, &self.root_dir)
                .await?
        };
        map.insert(preset.language_id.to_string(), conn.clone());
        Ok(conn)
    }
}

#[async_trait]
impl PostEditHook for LspManager {
    async fn after_edit(&self, path: &PathBuf) -> Option<String> {
        // Only query already-running language servers to avoid cold-spawning on every edit
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let lang = DEFAULT_LSP_PRESETS
            .iter()
            .find(|p| p.extensions.contains(&ext.as_str()))?
            .language_id;
        let conn = self.conns.lock().await.get(lang)?.clone();
        let uri = conn.sync_document(path).await.ok()?;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let diags = conn.cached_diagnostics(&uri);
        if diags.is_empty() {
            return None;
        }
        let lines: Vec<String> = diags
            .iter()
            .take(12)
            .map(format_diagnostic)
            .collect();
        Some(lines.join("\n"))
    }
}

pub struct LspTool {
    manager: Arc<LspManager>,
}

impl LspTool {
    pub fn new(manager: Arc<LspManager>) -> Self {
        Self { manager }
    }
}

#[async_trait]
impl Tool for LspTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "lsp".into(),
            category: ToolCategory::Lsp,
            description: "Execute 14 IDE-grade Language Server Protocol operations (diagnostics, hover, definition, type_definition, implementation, references, document_symbols, workspace_symbols, incoming_calls, outgoing_calls, rename, code_action, format, will_rename_files).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "diagnostics", "hover", "definition", "type_definition", "implementation",
                            "references", "document_symbols", "workspace_symbols",
                            "incoming_calls", "outgoing_calls", "rename", "code_action",
                            "format", "will_rename_files"
                        ]
                    },
                    "path": { "type": "string" },
                    "line": { "type": "integer", "description": "1-based line number" },
                    "character": { "type": "integer", "description": "0-based UTF-16 column" },
                    "new_name": { "type": "string" },
                    "new_path": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let raw_path = input.get("path").and_then(|v| v.as_str()).unwrap_or("");
        let abs_path = if raw_path.is_empty() {
            ctx.cwd.join("src/lib.rs")
        } else {
            let p = PathBuf::from(raw_path);
            if p.is_absolute() { p } else { ctx.cwd.join(p) }
        };

        let conn = match self.manager.connection_for_path(&abs_path).await {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("LSP unavailable: {e}")),
        };
        let uri = match conn.sync_document(&abs_path).await {
            Ok(u) => u,
            Err(e) => return ToolOutput::err(format!("LSP sync failed: {e}")),
        };

        let line0 = input.get("line").and_then(|v| v.as_u64()).unwrap_or(1).saturating_sub(1);
        let col0 = input.get("character").and_then(|v| v.as_u64()).unwrap_or(0);
        let pos_params = json!({
            "textDocument": { "uri": uri },
            "position": { "line": line0, "character": col0 }
        });

        let result = match action {
            "diagnostics" => {
                match conn
                    .request(
                        "textDocument/diagnostic",
                        json!({ "textDocument": { "uri": uri } }),
                    )
                    .await
                {
                    Ok(v) => Ok(v),
                    Err(_) => Ok(Value::Array(conn.cached_diagnostics(&uri))),
                }
            }
            "hover" => conn.request("textDocument/hover", pos_params).await,
            "definition" => conn.request("textDocument/definition", pos_params).await,
            "type_definition" => conn.request("textDocument/typeDefinition", pos_params).await,
            "implementation" => conn.request("textDocument/implementation", pos_params).await,
            "references" => {
                conn.request(
                    "textDocument/references",
                    json!({
                        "textDocument": { "uri": uri },
                        "position": { "line": line0, "character": col0 },
                        "context": { "includeDeclaration": true }
                    }),
                )
                .await
            }
            "document_symbols" => {
                conn.request(
                    "textDocument/documentSymbol",
                    json!({ "textDocument": { "uri": uri } }),
                )
                .await
            }
            "workspace_symbols" => {
                let q = input.get("query").and_then(|v| v.as_str()).unwrap_or("");
                conn.request("workspace/symbol", json!({ "query": q })).await
            }
            "incoming_calls" | "outgoing_calls" => {
                let items = conn
                    .request("textDocument/prepareCallHierarchy", pos_params)
                    .await;
                match items {
                    Ok(Value::Array(arr)) if !arr.is_empty() => {
                        let method = if action == "incoming_calls" {
                            "callHierarchy/incomingCalls"
                        } else {
                            "callHierarchy/outgoingCalls"
                        };
                        conn.request(method, json!({ "item": arr[0] })).await
                    }
                    other => other,
                }
            }
            "rename" => {
                let new_name = input.get("new_name").and_then(|v| v.as_str()).unwrap_or("");
                if new_name.is_empty() {
                    return ToolOutput::err("`rename` requires `new_name`");
                }
                match conn
                    .request(
                        "textDocument/rename",
                        json!({
                            "textDocument": { "uri": uri },
                            "position": { "line": line0, "character": col0 },
                            "newName": new_name
                        }),
                    )
                    .await
                {
                    Ok(ws_edit) => match apply_workspace_edit(&ws_edit) {
                        Ok(diffs) => {
                            return ToolOutput {
                                content: format!("Renamed symbol to `{new_name}` across {} file(s).", diffs.len()),
                                is_error: false,
                                diffs,
                                ..Default::default()
                            };
                        }
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                }
            }
            "code_action" => {
                conn.request(
                    "textDocument/codeAction",
                    json!({
                        "textDocument": { "uri": uri },
                        "range": {
                            "start": { "line": line0, "character": col0 },
                            "end": { "line": line0, "character": col0 }
                        },
                        "context": { "diagnostics": conn.cached_diagnostics(&uri) }
                    }),
                )
                .await
            }
            "format" => {
                conn.request(
                    "textDocument/formatting",
                    json!({
                        "textDocument": { "uri": uri },
                        "options": { "tabSize": 4, "insertSpaces": true }
                    }),
                )
                .await
            }
            "will_rename_files" => {
                let new_path = input.get("new_path").and_then(|v| v.as_str()).unwrap_or("");
                if new_path.is_empty() {
                    return ToolOutput::err("`will_rename_files` requires `new_path`");
                }
                let new_abs = {
                    let p = PathBuf::from(new_path);
                    if p.is_absolute() { p } else { ctx.cwd.join(p) }
                };
                let new_uri = match path_to_uri(&new_abs) {
                    Ok(u) => u,
                    Err(e) => return ToolOutput::err(e.to_string()),
                };
                conn.request(
                    "workspace/willRenameFiles",
                    json!({ "files": [{ "oldUri": uri, "newUri": new_uri }] }),
                )
                .await
            }
            other => return ToolOutput::err(format!("unknown LSP action `{other}`")),
        };

        match result {
            Ok(v) => ToolOutput::ok(serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => ToolOutput::err(format!("LSP `{action}` failed: {e}")),
        }
    }
}

fn format_diagnostic(d: &Value) -> String {
    let line = d.pointer("/range/start/line").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    let sev = match d.get("severity").and_then(|v| v.as_u64()).unwrap_or(1) {
        1 => "error",
        2 => "warning",
        _ => "info",
    };
    let msg = d.get("message").and_then(|v| v.as_str()).unwrap_or("");
    format!("line {line} [{sev}]: {msg}")
}

fn apply_workspace_edit(edit: &Value) -> Result<Vec<ToolCallDiff>> {
    let Some(changes) = edit.get("changes").and_then(|v| v.as_object()) else {
        return Ok(Vec::new());
    };
    let mut diffs = Vec::new();
    for (uri_str, edits_val) in changes {
        let url = url::Url::parse(uri_str)?;
        let path = url
            .to_file_path()
            .map_err(|_| anyhow::anyhow!("invalid file URI {uri_str}"))?;
        let orig = std::fs::read_to_string(&path)?;
        let mut text = orig.clone();
        let mut text_edits: Vec<(usize, usize, String)> = Vec::new();

        if let Some(arr) = edits_val.as_array() {
            for te in arr {
                let s_line = te.pointer("/range/start/line").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let s_char = te.pointer("/range/start/character").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let e_line = te.pointer("/range/end/line").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let e_char = te.pointer("/range/end/character").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let new_text = te.get("newText").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let s_off = line_col_to_byte_offset(&orig, s_line, s_char);
                let e_off = line_col_to_byte_offset(&orig, e_line, e_char);
                text_edits.push((s_off, e_off, new_text));
            }
        }
        // Apply edits in reverse offset order
        text_edits.sort_by(|a, b| b.0.cmp(&a.0));
        for (s, e, rep) in text_edits {
            if s <= e && e <= text.len() {
                text.replace_range(s..e, &rep);
            }
        }
        std::fs::write(&path, &text)?;
        diffs.push(ToolCallDiff {
            path: path.to_string_lossy().into_owned(),
            old_text: Some(orig),
            new_text: text,
        });
    }
    Ok(diffs)
}

fn line_col_to_byte_offset(text: &str, target_line: usize, target_col: usize) -> usize {
    let mut offset = 0usize;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i == target_line {
            let mut col = 0usize;
            for (b_idx, ch) in line.char_indices() {
                if col == target_col {
                    return offset + b_idx;
                }
                col += ch.len_utf16();
            }
            return offset + line.len();
        }
        offset += line.len();
    }
    text.len()
}

fn path_to_uri(path: &Path) -> Result<String> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    url::Url::from_file_path(&abs)
        .map(|u| u.to_string())
        .map_err(|_| anyhow::anyhow!("cannot convert path to file URI: {}", abs.display()))
}

#[allow(dead_code)]
fn _ensure_bail_used() -> Result<()> {
    bail!("unused")
}
