//! Bidirectional local Unix domain socket IPC + built-in MCP stdio server
//! (`termemu-workspace` / `term-emu workspace-mcp` / `term-emu ctl`) enabling AI agents
//! and CLI tools to live-manage tabs, agent threads, tab groups, and split panes inside
//! the running TermEmu window without touching `session.json`.

use crate::agent::{McpConfigScope, McpServerEntry, McpTransport};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

pub const WORKSPACE_MCP_SERVER_NAME: &str = "termemu-workspace";

/// Resolves the Unix domain socket path for live TermEmu workspace control.
pub fn default_workspace_socket_path() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("TERMEMU_WORKSPACE_SOCK") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    dirs::data_dir().map(|base| base.join("term-emu").join("workspace.sock"))
}

/// Specification for creating a single tab (used standalone or inside `CreateGroup`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CreateTabSpec {
    /// `"agent"` (default) or `"terminal"`.
    #[serde(default)]
    pub kind: Option<String>,
    /// Agent backend when `kind == "agent"`: `"omp"`, `"claude"`, `"codex"`, `"antigravity"`, `"pi"`.
    #[serde(default)]
    pub agent: Option<String>,
    /// Optional custom tab title shown in the sidebar / tab strip.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional tab group name (creates the group in the sidebar if new).
    #[serde(default)]
    pub group: Option<String>,
    /// Optional working directory (supports `~` expansion; defaults to active tab's cwd).
    #[serde(default)]
    pub cwd: Option<String>,
    /// Optional initial prompt to send immediately to a newly created agent tab.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Whether to switch focus to the newly created tab (defaults to `false` so batch calls
    /// don't yank the user away from their current thread).
    #[serde(default)]
    pub focus: Option<bool>,
    /// Optional color dot index (`0..=7`).
    #[serde(default)]
    pub color_tag: Option<u8>,
}

/// Command sent over `workspace.sock` to the live TermEmu shell window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum WorkspaceCommand {
    /// List all tabs, panes, and tab groups in the running TermEmu window.
    List,
    /// Create a new agent or terminal tab (optionally titled, grouped, in a given cwd, with an initial prompt).
    CreateTab(CreateTabSpec),
    /// Create a tab group and populate it with one or more new tabs and/or existing tab IDs.
    CreateGroup {
        name: String,
        #[serde(default)]
        tabs: Vec<CreateTabSpec>,
        #[serde(default)]
        tab_ids: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        focus_first: Option<bool>,
    },
    /// Rename an existing tab by ID (or clear its custom title when empty).
    RenameTab { tab_id: String, title: String },
    /// Assign a tab to a group (or ungroup when `group` is `None` / empty).
    SetTabGroup {
        tab_id: String,
        #[serde(default)]
        group: Option<String>,
    },
    /// Rename an entire tab group across all member tabs.
    RenameGroup { old_name: String, new_name: String },
    /// Switch active focus to a tab by ID (or title/index fallback).
    FocusTab { tab_id: String },
    /// Close a tab by ID.
    CloseTab { tab_id: String },
    /// Send a prompt message into an existing agent tab (spawning it lazily if needed).
    SendPrompt {
        tab_id: String,
        prompt: String,
        #[serde(default)]
        focus: Option<bool>,
    },
    /// Split the active (or specified) tab with a new terminal or agent pane.
    SplitPane {
        #[serde(default)]
        tab_id: Option<String>,
        #[serde(default)]
        axis: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
}

/// Structured JSON reply returned over `workspace.sock`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl WorkspaceResponse {
    pub fn ok(data: Value) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(msg.into()),
        }
    }
}

/// Request delivered from the Unix socket listener thread into the GPUI `ShellView`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum WorkspaceWireCommand {
    Legacy(WorkspaceCommand),
    Extended(emu_protocol::termemu_ipc::ExtendedAppCommand),
}

pub struct WorkspaceIpcRequest {
    pub command: WorkspaceWireCommand,
    pub reply_tx: mpsc::Sender<WorkspaceResponse>,
}

pub struct WorkspaceIpcGuard {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl WorkspaceIpcGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WorkspaceIpcGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.path);
        let _ = fs::remove_file(&self.path);
    }
}

/// Builds the built-in `termemu-workspace` stdio MCP server entry launching `term-emu workspace-mcp`.
pub fn build_builtin_workspace_mcp_server() -> Option<McpServerEntry> {
    let exe = std::env::current_exe().ok()?;
    Some(McpServerEntry {
        name: WORKSPACE_MCP_SERVER_NAME.to_string(),
        source: "TermEmu Live Workspace Control".to_string(),
        scope: McpConfigScope::Custom,
        transport: McpTransport::Stdio {
            command: exe.to_string_lossy().into_owned(),
            args: vec!["workspace-mcp".to_string()],
        },
        enabled: true,
    })
}

/// Starts the bidirectional Unix domain socket server for live TermEmu workspace control.
pub fn start_workspace_ipc_server<F>(
    socket_path: PathBuf,
    on_request: F,
) -> Result<WorkspaceIpcGuard>
where
    F: Fn(WorkspaceIpcRequest) + Send + Sync + 'static,
{
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!("failed to create workspace socket dir {}", parent.display())
        })?;
    }
    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }
    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("failed to bind workspace socket {}", socket_path.display()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let callback = Arc::new(on_request);

    thread::Builder::new()
        .name("termemu-workspace-sock".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let cb = Arc::clone(&callback);
                thread::spawn(move || {
                    handle_workspace_ipc_client(stream, cb);
                });
            }
        })
        .context("failed to spawn workspace IPC listener thread")?;

    Ok(WorkspaceIpcGuard {
        path: socket_path,
        stop,
    })
}

fn handle_workspace_ipc_client<F>(mut stream: UnixStream, on_request: Arc<F>)
where
    F: Fn(WorkspaceIpcRequest) + Send + Sync + 'static,
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return;
        }
    }

    let response = match serde_json::from_str::<WorkspaceWireCommand>(line.trim()) {
        Ok(command) => {
            let (tx, rx) = mpsc::channel();
            on_request(WorkspaceIpcRequest {
                command,
                reply_tx: tx,
            });
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(resp) => resp,
                Err(_) => WorkspaceResponse::err("Workspace command timed out after 20s"),
            }
        }
        Err(err) => WorkspaceResponse::err(format!("Invalid workspace command: {err}")),
    };

    if let Ok(encoded) = serde_json::to_string(&response) {
        let _ = stream.write_all(encoded.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

/// Sends a single `WorkspaceCommand` to a running TermEmu instance and awaits its reply.
pub fn send_workspace_command(
    socket_path: &Path,
    command: &WorkspaceCommand,
) -> Result<WorkspaceResponse> {
    send_workspace_wire_json(socket_path, &serde_json::to_string(command)?)
}

/// Sends an `ExtendedAppCommand` over `workspace.sock` to a running TermEmu instance.
pub fn send_extended_workspace_command(
    socket_path: &Path,
    command: &emu_protocol::termemu_ipc::ExtendedAppCommand,
) -> Result<WorkspaceResponse> {
    send_workspace_wire_json(socket_path, &serde_json::to_string(command)?)
}

fn send_workspace_wire_json(socket_path: &Path, encoded: &str) -> Result<WorkspaceResponse> {
    let mut stream = UnixStream::connect(socket_path).with_context(|| {
        format!(
            "TermEmu workspace socket not reachable at {} (is TermEmu running?)",
            socket_path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(25)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    stream.write_all(encoded.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut resp_line = String::new();
    let mut reader = BufReader::new(&stream);
    reader
        .read_line(&mut resp_line)
        .context("failed to read response from TermEmu workspace socket")?;
    let trimmed = resp_line.trim();
    if trimmed.is_empty() {
        return Ok(WorkspaceResponse::err(
            "Empty response from TermEmu workspace IPC",
        ));
    }
    let resp: WorkspaceResponse = serde_json::from_str(trimmed)
        .context("malformed response from TermEmu workspace socket")?;
    Ok(resp)
}

/// Returns the MCP tool manifest advertised by `termemu-workspace`.
pub fn workspace_mcp_tools_manifest() -> Value {
    json!([
        {
            "name": "workspace_list",
            "description": "List all open tabs, tab groups, working directories, and panes in the live TermEmu window.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "workspace_create_tab",
            "description": "Create a new live agent thread or terminal tab in TermEmu. Supports setting title, tab group (created automatically if new), working directory, color_tag (0-7), and an optional initial prompt. Defaults to focus=false so batch creation stays non-disruptive.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["agent", "terminal"],
                        "description": "Tab pane kind (default 'agent')."
                    },
                    "agent": {
                        "type": "string",
                        "enum": ["emu", "omp", "claude", "codex", "antigravity", "pi"],
                        "description": "Agent backend when kind='agent' (defaults to user's configured default agent)."
                    },
                    "title": {
                        "type": "string",
                        "description": "Display title for the tab in the sidebar (e.g. 'AIR-1590 · Read-only Ask Aira')."
                    },
                    "group": {
                        "type": "string",
                        "description": "Tab group name in the sidebar (created automatically if it does not exist)."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Working directory path for the new tab (supports ~ expansion)."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "Optional initial prompt to start running immediately in the new agent thread."
                    },
                    "focus": {
                        "type": "boolean",
                        "description": "Switch active tab focus to the new tab (default false)."
                    },
                    "color_tag": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 7,
                        "description": "Optional color dot index (0-7) shown beside the tab title."
                    }
                }
            }
        },
        {
            "name": "workspace_create_group",
            "description": "Create a tab group in the live TermEmu sidebar and atomically create one or more agent/terminal tabs inside it (and/or move existing tab_ids into it). Ideal for organizing multiple OKR/ticket threads in one call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Group name shown in the TermEmu sidebar."
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Default working directory inherited by tabs in this group that omit cwd."
                    },
                    "agent": {
                        "type": "string",
                        "enum": ["emu", "omp", "claude", "codex", "antigravity", "pi"],
                        "description": "Default agent backend inherited by agent tabs in this group."
                    },
                    "tabs": {
                        "type": "array",
                        "description": "List of tabs to create inside this group.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "kind": { "type": "string", "enum": ["agent", "terminal"] },
                                "agent": { "type": "string", "enum": ["emu", "omp", "claude", "codex", "antigravity", "pi"] },
                                "cwd": { "type": "string" },
                                "prompt": { "type": "string" },
                                "color_tag": { "type": "integer", "minimum": 0, "maximum": 7 }
                            }
                        }
                    },
                    "tab_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional existing tab IDs to assign into this group."
                    },
                    "focus_first": {
                        "type": "boolean",
                        "description": "Focus the first created tab in the group (default false)."
                    }
                },
                "required": ["name"]
            }
        },
        {
            "name": "workspace_rename_tab",
            "description": "Rename a TermEmu tab by its tab_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string", "description": "UUID of the tab from workspace_list or workspace_create_tab." },
                    "title": { "type": "string", "description": "New custom title for the tab." }
                },
                "required": ["tab_id", "title"]
            }
        },
        {
            "name": "workspace_set_tab_group",
            "description": "Move an existing tab into a named sidebar group, or pass null/empty group to ungroup it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string" },
                    "group": { "type": ["string", "null"], "description": "Target group name, or null to ungroup." }
                },
                "required": ["tab_id"]
            }
        },
        {
            "name": "workspace_rename_group",
            "description": "Rename an existing tab group across all tabs in that group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_name": { "type": "string" },
                    "new_name": { "type": "string" }
                },
                "required": ["old_name", "new_name"]
            }
        },
        {
            "name": "workspace_focus_tab",
            "description": "Switch the active TermEmu window to a specific tab by tab_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string" }
                },
                "required": ["tab_id"]
            }
        },
        {
            "name": "workspace_close_tab",
            "description": "Close a TermEmu tab by tab_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string" }
                },
                "required": ["tab_id"]
            }
        },
        {
            "name": "workspace_send_prompt",
            "description": "Send a prompt message to an existing agent tab (spawning its agent session if it was created lazily).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string" },
                    "prompt": { "type": "string" },
                    "focus": { "type": "boolean", "description": "Also switch focus to that tab (default false)." }
                },
                "required": ["tab_id", "prompt"]
            }
        },
        {
            "name": "workspace_split_pane",
            "description": "Split the active (or specified) tab horizontally or vertically with a new terminal or agent pane.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab_id": { "type": "string", "description": "Optional target tab ID" },
                    "axis": { "type": "string", "enum": ["horizontal", "vertical"], "description": "Split direction (default 'horizontal')" },
                    "kind": { "type": "string", "enum": ["terminal", "agent"], "description": "Pane kind (default 'terminal')" },
                    "agent": { "type": "string", "enum": ["emu", "omp", "claude", "codex", "antigravity", "pi"] },
                    "cwd": { "type": "string", "description": "Working directory for the new pane" }
                }
            }
        }
    ])
}

/// Translates an MCP `tools/call` invocation into a `WorkspaceCommand`.
pub fn parse_workspace_mcp_tool_call(name: &str, args: &Value) -> Result<WorkspaceCommand, String> {
    let opt_str = |k: &str| -> Option<String> {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let req_str = |k: &str| -> Result<String, String> {
        opt_str(k).ok_or_else(|| format!("missing required argument '{k}'"))
    };

    match name {
        "workspace_list" => Ok(WorkspaceCommand::List),
        "workspace_create_tab" => {
            let spec: CreateTabSpec = serde_json::from_value(args.clone())
                .map_err(|e| format!("invalid workspace_create_tab args: {e}"))?;
            Ok(WorkspaceCommand::CreateTab(spec))
        }
        "workspace_create_group" => {
            let group_name = req_str("name")?;
            let tabs: Vec<CreateTabSpec> = match args.get("tabs") {
                Some(v) if !v.is_null() => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid 'tabs' array: {e}"))?,
                _ => Vec::new(),
            };
            let tab_ids: Vec<String> = match args.get("tab_ids") {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            };
            Ok(WorkspaceCommand::CreateGroup {
                name: group_name,
                tabs,
                tab_ids,
                cwd: opt_str("cwd"),
                agent: opt_str("agent"),
                focus_first: args.get("focus_first").and_then(Value::as_bool),
            })
        }
        "workspace_rename_tab" => Ok(WorkspaceCommand::RenameTab {
            tab_id: req_str("tab_id")?,
            title: args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        }),
        "workspace_set_tab_group" => Ok(WorkspaceCommand::SetTabGroup {
            tab_id: req_str("tab_id")?,
            group: opt_str("group"),
        }),
        "workspace_rename_group" => Ok(WorkspaceCommand::RenameGroup {
            old_name: req_str("old_name")?,
            new_name: req_str("new_name")?,
        }),
        "workspace_focus_tab" => Ok(WorkspaceCommand::FocusTab {
            tab_id: req_str("tab_id")?,
        }),
        "workspace_close_tab" => Ok(WorkspaceCommand::CloseTab {
            tab_id: req_str("tab_id")?,
        }),
        "workspace_send_prompt" => Ok(WorkspaceCommand::SendPrompt {
            tab_id: req_str("tab_id")?,
            prompt: req_str("prompt")?,
            focus: args.get("focus").and_then(Value::as_bool),
        }),
        "workspace_split_pane" => Ok(WorkspaceCommand::SplitPane {
            tab_id: opt_str("tab_id"),
            axis: opt_str("axis"),
            kind: opt_str("kind"),
            agent: opt_str("agent"),
            cwd: opt_str("cwd"),
        }),
        other => Err(format!("unknown workspace tool '{other}'")),
    }
}

/// Runs the built-in MCP JSON-RPC 2.0 stdio server (`term-emu workspace-mcp`).
pub fn run_workspace_mcp_stdio(socket_path: PathBuf) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        let Some(req_id) = id else {
            continue;
        };

        let reply = match method {
            "initialize" => {
                let proto = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2024-11-05");
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": WORKSPACE_MCP_SERVER_NAME,
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": workspace_mcp_tools_manifest()
                }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let call_res = match parse_workspace_mcp_tool_call(tool_name, &tool_args) {
                    Ok(cmd) => match send_workspace_command(&socket_path, &cmd) {
                        Ok(resp) if resp.ok => {
                            let body = resp
                                .data
                                .map(|d| {
                                    serde_json::to_string_pretty(&d)
                                        .unwrap_or_else(|_| d.to_string())
                                })
                                .unwrap_or_else(|| "ok".to_string());
                            json!({
                                "content": [{ "type": "text", "text": body }],
                                "isError": false
                            })
                        }
                        Ok(resp) => {
                            let err = resp
                                .error
                                .unwrap_or_else(|| "workspace command failed".to_string());
                            json!({
                                "content": [{ "type": "text", "text": err }],
                                "isError": true
                            })
                        }
                        Err(e) => json!({
                            "content": [{ "type": "text", "text": e.to_string() }],
                            "isError": true
                        }),
                    },
                    Err(err) => json!({
                        "content": [{ "type": "text", "text": err }],
                        "isError": true
                    }),
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": call_res
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }),
        };

        if let Ok(serialized) = serde_json::to_string(&reply) {
            let _ = writeln!(stdout, "{serialized}");
            let _ = stdout.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_mcp_manifest_and_tool_parsing() {
        let manifest = workspace_mcp_tools_manifest();
        let tools = manifest.as_array().expect("tools array");
        assert_eq!(tools.len(), 10);

        let create_group = parse_workspace_mcp_tool_call(
            "workspace_create_group",
            &json!({
                "name": "Console V2",
                "cwd": "/tmp",
                "agent": "emu",
                "tabs": [
                    { "title": "AIR-1590 · Ask Aira" },
                    { "title": "AIR-1927 · Portal Bots", "kind": "agent", "prompt": "Start triage" }
                ]
            }),
        )
        .expect("parse create_group");

        match create_group {
            WorkspaceCommand::CreateGroup {
                name,
                tabs,
                cwd,
                agent,
                ..
            } => {
                assert_eq!(name, "Console V2");
                assert_eq!(cwd.as_deref(), Some("/tmp"));
                assert_eq!(agent.as_deref(), Some("emu"));
                assert_eq!(tabs.len(), 2);
                assert_eq!(tabs[0].title.as_deref(), Some("AIR-1590 · Ask Aira"));
                assert_eq!(tabs[1].prompt.as_deref(), Some("Start triage"));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let split = parse_workspace_mcp_tool_call(
            "workspace_split_pane",
            &json!({"axis": "vertical", "kind": "agent", "agent": "emu"}),
        )
        .expect("parse split_pane");
        assert_eq!(
            split,
            WorkspaceCommand::SplitPane {
                tab_id: None,
                axis: Some("vertical".into()),
                kind: Some("agent".into()),
                agent: Some("emu".into()),
                cwd: None,
            }
        );
    }

    #[test]
    fn workspace_ipc_unix_socket_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("workspace.sock");
        let _guard = start_workspace_ipc_server(sock.clone(), |req| match req.command {
            WorkspaceWireCommand::Legacy(WorkspaceCommand::CreateTab(spec)) => {
                let _ = req.reply_tx.send(WorkspaceResponse::ok(json!({
                    "tab_id": "tab-123",
                    "title": spec.title,
                    "group": spec.group,
                })));
            }
            WorkspaceWireCommand::Legacy(WorkspaceCommand::List) => {
                let _ = req.reply_tx.send(WorkspaceResponse::ok(json!({
                    "tabs": [],
                    "groups": []
                })));
            }
            WorkspaceWireCommand::Extended(
                emu_protocol::termemu_ipc::ExtendedAppCommand::VaultStatus,
            ) => {
                let _ = req.reply_tx.send(WorkspaceResponse::ok(json!({
                    "providers": [{"env": "ANTHROPIC_API_KEY", "configured": true}]
                })));
            }
            _ => {
                let _ = req.reply_tx.send(WorkspaceResponse::err("unsupported"));
            }
        })
        .expect("start ipc server");

        let resp = send_workspace_command(
            &sock,
            &WorkspaceCommand::CreateTab(CreateTabSpec {
                title: Some("AIR-1590".to_string()),
                group: Some("Console V2".to_string()),
                ..Default::default()
            }),
        )
        .expect("send command");
        assert!(resp.ok);
        let data = resp.data.expect("data");
        assert_eq!(data["tab_id"], "tab-123");
        assert_eq!(data["title"], "AIR-1590");
        assert_eq!(data["group"], "Console V2");

        let ext = send_extended_workspace_command(
            &sock,
            &emu_protocol::termemu_ipc::ExtendedAppCommand::VaultStatus,
        )
        .expect("send extended command");
        assert!(ext.ok);
        assert_eq!(ext.data.unwrap()["providers"][0]["configured"], true);
    }
}
