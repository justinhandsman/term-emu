use crate::agent::{
    AgentCompactionStatus, AgentConfigChoice, AgentConfigOption, AgentElicitationField,
    AgentElicitationFieldKind, AgentElicitationOption, AgentElicitationPrompt,
    AgentImageAttachment, AgentInlineDiff, AgentKind, AgentPendingAlert,
    AgentPermissionOption, AgentPermissionPrompt, AgentPlanEntry, AgentQueuedMessage,
    AgentRetryStatus, AgentRunStatus, AgentSlashCommand, AgentSubagentWorker, AgentToolCall,
    AgentToolCategory, AgentToolStatus, AgentTranscriptItem, AgentTranscriptState, McpConfigScope,
    McpServerEntry, McpTransport, classify_tool_category, detect_mcp_server_and_tool,
    extract_inline_diffs, parse_elicitation_prompt_for_agent, summarize_tool_input_label,
};
use crate::sandbox::{AgentSandboxPolicy, TERMEMU_VISUAL_CHAT_PROMPT};
use crate::settings::{AgentPermissionMode, AgentSandboxMode};
use crate::terminal::now_unix_ms;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::thread;
use uuid::Uuid;

// ── Shared Helpers ───────────────────────────────────────────────────────────

/// Best-effort default context window sizes for well-known models when a backend
/// does not report `contextWindow` before the first API turn completes.
pub fn infer_known_context_window(model_id: &str) -> Option<u64> {
    let lower = model_id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("gemini") {
        return Some(1_048_576);
    }
    if lower.contains("claude-sonnet-5")
        || lower.contains("claude-opus-5")
        || lower.contains("[1m]")
        || lower.contains("1m")
    {
        return Some(1_000_000);
    }
    if lower.contains("claude") {
        return Some(200_000);
    }
    if lower.contains("gpt-5")
        || lower.contains("gpt-6")
        || lower.contains("codex")
        || lower.contains("o3")
        || lower.contains("o4")
    {
        return Some(272_000);
    }
    if lower.contains("gpt-4") || lower.contains("o1") {
        return Some(128_000);
    }
    None
}

/// Converts a unified diff patch (from Codex `fileChange` or Pi `edit` details)
/// into `(old_text, new_text)` for TermEmu's inline word-level diff renderer.
pub fn parse_unified_diff_pair(diff: &str) -> Option<(String, String)> {
    let mut old_lines = Vec::new();
    let mut new_lines = Vec::new();
    let mut saw_change = false;
    for line in diff.lines() {
        if line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff --git ")
            || line.starts_with("index ")
            || line.starts_with("@@")
            || line.starts_with("\\ No newline")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix('-') {
            old_lines.push(rest);
            saw_change = true;
        } else if let Some(rest) = line.strip_prefix('+') {
            new_lines.push(rest);
            saw_change = true;
        } else if let Some(rest) = line.strip_prefix(' ') {
            old_lines.push(rest);
            new_lines.push(rest);
        }
    }
    saw_change.then(|| (old_lines.join("\n"), new_lines.join("\n")))
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for nc in chars.by_ref() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn send_ndjson(stdin: &mut ChildStdin, value: &Value) -> bool {
    let Ok(mut line) = serde_json::to_string(value) else {
        return false;
    };
    line.push('\n');
    stdin.write_all(line.as_bytes()).is_ok() && stdin.flush().is_ok()
}

fn last_assistant_preview(st: &AgentTranscriptState) -> String {
    st.items
        .iter()
        .rev()
        .find_map(|item| match item {
            AgentTranscriptItem::Assistant { text, .. } if !text.trim().is_empty() => {
                Some(text.trim().lines().next().unwrap_or("").chars().take(120).collect())
            }
            _ => None,
        })
        .unwrap_or_else(|| "Response ready".to_string())
}

fn write_claude_mcp_config_temp(servers: &[McpServerEntry]) -> Option<PathBuf> {
    let mut map = Map::new();
    for s in servers
        .iter()
        .filter(|s| s.enabled && s.scope == McpConfigScope::Custom)
    {
        let cfg = match &s.transport {
            McpTransport::Stdio { command, args } => json!({
                "type": "stdio",
                "command": command,
                "args": args,
            }),
            McpTransport::Http { url } => json!({
                "type": "http",
                "url": url,
            }),
            McpTransport::Sse { url } => json!({
                "type": "sse",
                "url": url,
            }),
        };
        map.insert(s.name.clone(), cfg);
    }
    if map.is_empty() {
        return None;
    }
    let path = std::env::temp_dir().join(format!("termemu-claude-mcp-{}.json", Uuid::new_v4()));
    let payload = json!({ "mcpServers": Value::Object(map) });
    if fs::write(&path, payload.to_string()).is_ok() {
        Some(path)
    } else {
        None
    }
}

pub(crate) fn spawn_version_probe(
    bin: PathBuf,
    state: std::sync::Weak<Mutex<AgentTranscriptState>>,
) {
    thread::spawn(move || {
        let Ok(out) = Command::new(&bin).arg("--version").output() else {
            return;
        };
        if !out.status.success() {
            return;
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        let Some(ver) = extract_first_semver_token(raw.trim()) else {
            return;
        };
        if let Some(st_arc) = state.upgrade() {
            let mut st = st_arc.lock();
            if st.agent_version.is_none() {
                st.agent_version = Some(ver);
                st.bump();
            }
        }
    });
}

fn extract_first_semver_token(raw: &str) -> Option<String> {
    raw.split_whitespace().find_map(|tok| {
        let cleaned = tok
            .trim_start_matches('v')
            .trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-');
        let mut parts = cleaned.split('.');
        let major = parts.next()?;
        let minor = parts.next()?;
        if !major.is_empty()
            && major.chars().all(|c| c.is_ascii_digit())
            && !minor.is_empty()
            && minor.chars().all(|c| c.is_ascii_digit())
        {
            Some(cleaned.to_string())
        } else {
            None
        }
    })
}

pub(crate) fn spawn_stderr_watcher(
    err_stream: std::process::ChildStderr,
    state: Arc<Mutex<AgentTranscriptState>>,
    agent_label: &'static str,
) {
    thread::spawn(move || {
        let reader = BufReader::new(err_stream);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if !trimmed.is_empty()
                && (lower.contains("fatal")
                    || lower.contains("error:")
                    || lower.contains("unauthorized")
                    || lower.contains("not authenticated")
                    || lower.contains("api key"))
            {
                let mut st = state.lock();
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: format!("{agent_label}: {trimmed}"),
                    is_error: true,
                });
                st.bump();
            }
        }
    });
}

fn build_claude_user_content(text: &str, images: &[AgentImageAttachment]) -> Value {
    let mut blocks = Vec::new();
    for img in images {
        blocks.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": img.mime_type,
                "data": img.data_base64
            }
        }));
    }
    if !text.is_empty() || blocks.is_empty() {
        blocks.push(json!({
            "type": "text",
            "text": text
        }));
    }
    Value::Array(blocks)
}

fn build_codex_input_items(text: &str, images: &[AgentImageAttachment]) -> Vec<Value> {
    let mut items = Vec::new();
    if !text.is_empty() {
        items.push(json!({ "type": "text", "text": text }));
    }
    for img in images {
        items.push(json!({
            "type": "image",
            "url": format!("data:{};base64,{}", img.mime_type, img.data_base64)
        }));
    }
    if items.is_empty() {
        items.push(json!({ "type": "text", "text": "" }));
    }
    items
}

fn build_pi_images(images: &[AgentImageAttachment]) -> Vec<Value> {
    images
        .iter()
        .map(|img| {
            json!({
                "type": "image",
                "data": img.data_base64,
                "mimeType": img.mime_type
            })
        })
        .collect()
}

// ══════════════════════════════════════════════════════════════════════════════
// 1. CLAUDE CODE BACKEND (`claude -p --input-format stream-json --output-format stream-json`)
// ══════════════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone)]
pub struct ClaudePendingControl {
    pub request_id: String,
    pub original_input: Value,
    pub permission_suggestions: Option<Value>,
    pub is_ask_user_question: bool,
}

pub(crate) struct ClaudeWire {
    stdin: ChildStdin,
    next_id: u64,
    pub init_req_id: Option<String>,
    pub session_id: String,
    pub pending_controls: HashMap<String, ClaudePendingControl>,
    pub streamed_text_this_msg: bool,
    pub streamed_thinking_this_msg: bool,
    pub current_stream_msg_id: Option<String>,
    pub model_efforts: HashMap<String, Vec<String>>,
}

impl ClaudeWire {
    fn alloc_req_id(&mut self) -> String {
        let id = format!("termemu-claude-{}", self.next_id);
        self.next_id += 1;
        id
    }

    pub fn send_initialize(&mut self) -> bool {
        let req_id = self.alloc_req_id();
        self.init_req_id = Some(req_id.clone());
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "control_request",
                "request_id": req_id,
                "request": { "subtype": "initialize" }
            }),
        )
    }

    pub fn send_user_message(&mut self, text: &str, images: &[AgentImageAttachment]) -> bool {
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "user",
                "session_id": self.session_id,
                "parent_tool_use_id": Value::Null,
                "uuid": Uuid::new_v4().to_string(),
                "message": {
                    "role": "user",
                    "content": build_claude_user_content(text, images)
                }
            }),
        )
    }

    pub fn send_interrupt(&mut self) -> bool {
        let req_id = self.alloc_req_id();
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "control_request",
                "request_id": req_id,
                "request": { "subtype": "interrupt" }
            }),
        )
    }

    pub fn send_set_config(&mut self, config_id: &str, value: &str) -> bool {
        let req_id = self.alloc_req_id();
        match config_id {
            "model" => send_ndjson(
                &mut self.stdin,
                &json!({
                    "type": "control_request",
                    "request_id": req_id,
                    "request": {
                        "subtype": "set_model",
                        "model": value
                    }
                }),
            ),
            "thought_level" | "thinking" => send_ndjson(
                &mut self.stdin,
                &json!({
                    "type": "control_request",
                    "request_id": req_id,
                    "request": {
                        "subtype": "apply_flag_settings",
                        "settings": { "effortLevel": value }
                    }
                }),
            ),
            "mode" => send_ndjson(
                &mut self.stdin,
                &json!({
                    "type": "control_request",
                    "request_id": req_id,
                    "request": {
                        "subtype": "set_permission_mode",
                        "mode": value
                    }
                }),
            ),
            _ => false,
        }
    }

    pub fn send_permission_response(&mut self, prompt_id: &str, option_id: Option<&str>) -> bool {
        let Some(pending) = self.pending_controls.remove(prompt_id) else {
            return false;
        };
        let body = match option_id {
            Some("allow") => json!({
                "behavior": "allow",
                "updatedInput": pending.original_input
            }),
            Some("allow_session") => {
                let mut obj = Map::new();
                obj.insert("behavior".into(), json!("allow"));
                obj.insert("updatedInput".into(), pending.original_input);
                if let Some(sug) = pending.permission_suggestions {
                    obj.insert("updatedPermissions".into(), sug);
                }
                Value::Object(obj)
            }
            _ => json!({
                "behavior": "deny",
                "message": "User denied permission in TermEmu."
            }),
        };
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": pending.request_id,
                    "response": body
                }
            }),
        )
    }

    pub fn send_elicitation_response(
        &mut self,
        prompt_id: &str,
        action: &str,
        content: Option<Value>,
    ) -> bool {
        let Some(pending) = self.pending_controls.remove(prompt_id) else {
            return false;
        };
        let body = if action == "accept" {
            let mut updated_input = pending.original_input.clone();
            if pending.is_ask_user_question {
                let mut answers = Map::new();
                if let Some(obj) = content.as_ref().and_then(Value::as_object) {
                    for (k, v) in obj {
                        let s = match v {
                            Value::String(s) => s.clone(),
                            Value::Array(arr) => arr
                                .iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                                .join(", "),
                            other => other.to_string(),
                        };
                        answers.insert(k.clone(), Value::String(s));
                    }
                }
                if let Some(map) = updated_input.as_object_mut() {
                    map.insert("answers".into(), Value::Object(answers));
                }
            }
            json!({
                "behavior": "allow",
                "updatedInput": updated_input
            })
        } else {
            json!({
                "behavior": "deny",
                "message": "User cancelled the question in TermEmu."
            })
        };
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": pending.request_id,
                    "response": body
                }
            }),
        )
    }

    pub fn send_control_error(&mut self, request_id: &str, error: &str) -> bool {
        send_ndjson(
            &mut self.stdin,
            &json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": request_id,
                    "error": error
                }
            }),
        )
    }
}

pub(crate) fn claude_permission_mode_from_policy(policy: &AgentSandboxPolicy) -> &'static str {
    if policy.sandbox_mode == AgentSandboxMode::ReadOnly {
        return "plan";
    }
    match policy.permission_mode {
        AgentPermissionMode::Supervised => "default",
        AgentPermissionMode::AutoAcceptEdits => "acceptEdits",
        AgentPermissionMode::Auto => "auto",
        AgentPermissionMode::FullAccess => "bypassPermissions",
    }
}

pub(crate) fn claude_default_mode_option(current: &str) -> AgentConfigOption {
    AgentConfigOption {
        id: "mode".into(),
        name: "Permission Mode".into(),
        category: "mode".into(),
        current_value: if current.is_empty() {
            "default".into()
        } else {
            current.into()
        },
        options: vec![
            AgentConfigChoice {
                value: "default".into(),
                name: "Default".into(),
                description: Some("Ask before edits and shell commands.".into()),
            },
            AgentConfigChoice {
                value: "acceptEdits".into(),
                name: "Accept edits".into(),
                description: Some("Auto-approve file edits in the workspace.".into()),
            },
            AgentConfigChoice {
                value: "auto".into(),
                name: "Auto".into(),
                description: Some("Classifier-approved edits and safe commands.".into()),
            },
            AgentConfigChoice {
                value: "plan".into(),
                name: "Plan".into(),
                description: Some("Plan carefully before executing changes.".into()),
            },
            AgentConfigChoice {
                value: "bypassPermissions".into(),
                name: "Bypass".into(),
                description: Some("Approve all tools without asking.".into()),
            },
        ],
    }
}

pub(crate) fn effort_config_option(levels: &[String], current: &str) -> AgentConfigOption {
    let list: Vec<String> = if levels.is_empty() {
        vec!["low".into(), "medium".into(), "high".into(), "max".into()]
    } else {
        levels.to_vec()
    };
    let cur = if !current.is_empty() && list.iter().any(|l| l == current) {
        current.to_string()
    } else if list.iter().any(|l| l == "high") {
        "high".to_string()
    } else {
        list.first().cloned().unwrap_or_else(|| "medium".into())
    };
    AgentConfigOption {
        id: "thought_level".into(),
        name: "Effort".into(),
        category: "thought_level".into(),
        current_value: cur,
        options: list
            .into_iter()
            .map(|v| {
                let label = match v.as_str() {
                    "none" | "off" => "Off",
                    "minimal" => "Min",
                    "low" => "Low",
                    "medium" => "Medium",
                    "high" => "High",
                    "xhigh" => "XHigh",
                    "max" => "Max",
                    other => other,
                };
                AgentConfigChoice {
                    value: v.clone(),
                    name: label.to_string(),
                    description: None,
                }
            })
            .collect(),
    }
}

pub(crate) fn spawn_claude_process(
    bin: &Path,
    cwd: &Path,
    resume_session_id: Option<&str>,
    continue_latest: bool,
    mcp_servers: &[McpServerEntry],
    env_extra: &[(String, String)],
    policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
) -> Result<(Child, ClaudeWire, Option<PathBuf>)> {
    let perm_mode = claude_permission_mode_from_policy(policy);
    let mut cmd = Command::new(bin);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        perm_mode,
    ]);
    let combined_prompt = match crate::memory::build_shared_memory_prompt_block(cwd, 2400) {
        Some(mem) => format!("{TERMEMU_VISUAL_CHAT_PROMPT}\n\n{mem}"),
        None => TERMEMU_VISUAL_CHAT_PROMPT.to_string(),
    };
    cmd.args(["--append-system-prompt", &combined_prompt]);

    let chosen_sid = if let Some(sid) = resume_session_id.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["--resume", sid]);
        sid.to_string()
    } else if continue_latest {
        cmd.arg("--continue");
        String::new()
    } else {
        let fresh = Uuid::new_v4().to_string();
        cmd.args(["--session-id", &fresh]);
        fresh
    };

    let temp_mcp = write_claude_mcp_config_temp(mcp_servers);
    if let Some(mcp_path) = &temp_mcp {
        cmd.arg("--mcp-config").arg(mcp_path);
    }

    cmd.current_dir(cwd)
        .env("PATH", crate::sandbox::enriched_agent_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in crate::secrets::collect_agent_env_vars() {
        cmd.env(k, v);
    }
    for (k, v) in env_extra {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            if let Some(p) = &temp_mcp {
                let _ = fs::remove_file(p);
            }
            return Err(err).with_context(|| format!("failed to spawn {}", bin.display()));
        }
    };
    let stdin = child.stdin.take().context("claude stdin unavailable")?;
    if let Some(stderr) = child.stderr.take() {
        spawn_stderr_watcher(stderr, Arc::clone(&state), "Claude Code");
    }

    {
        let mut st = state.lock();
        if !chosen_sid.is_empty() {
            st.session_id = Some(chosen_sid.clone());
        }
        st.upsert_config_option(claude_default_mode_option(perm_mode));
        st.upsert_config_option(effort_config_option(&[], "high"));
        st.status = AgentRunStatus::Idle;
        st.bump();
    }

    let mut wire = ClaudeWire {
        stdin,
        next_id: 1,
        init_req_id: None,
        session_id: chosen_sid,
        pending_controls: HashMap::new(),
        streamed_text_this_msg: false,
        streamed_thinking_this_msg: false,
        current_stream_msg_id: None,
        model_efforts: HashMap::new(),
    };
    let _ = wire.send_initialize();

    spawn_version_probe(bin.to_path_buf(), Arc::downgrade(&state));

    Ok((child, wire, temp_mcp))
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClaudeLineEffect {
    pub unknown_control_error: Option<(String, String)>,
    pub turn_finished: bool,
}

/// Pure, unit-testable Claude Code `stream-json` stdout line processor.
#[allow(clippy::too_many_arguments)]
pub fn apply_claude_stream_json_line(
    st: &mut AgentTranscriptState,
    raw_line: &str,
    streamed_text: &mut bool,
    streamed_thinking: &mut bool,
    current_msg_id: &mut Option<String>,
    pending_controls: &mut HashMap<String, ClaudePendingControl>,
    model_efforts: &mut HashMap<String, Vec<String>>,
    init_req_id: Option<&str>,
) -> ClaudeLineEffect {
    let mut effect = ClaudeLineEffect::default();
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || !trimmed.starts_with('{') {
        return effect;
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return effect;
    };

    if let Some(sid) = val
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        st.session_id = Some(sid.to_string());
    }

    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "control_response" => {
            let Some(resp) = val.get("response") else {
                return effect;
            };
            let req_id = resp.get("request_id").and_then(Value::as_str).unwrap_or("");
            let subtype = resp.get("subtype").and_then(Value::as_str).unwrap_or("");
            if init_req_id == Some(req_id) && subtype == "success" {
                let inner = resp.get("response").unwrap_or(&Value::Null);
                if let Some(models) = inner.get("models").and_then(Value::as_array) {
                    let mut choices = Vec::new();
                    let mut first_val = String::new();
                    for m in models {
                        let Some(v) = m
                            .get("value")
                            .or_else(|| m.get("id"))
                            .and_then(Value::as_str)
                        else {
                            continue;
                        };
                        if first_val.is_empty() {
                            first_val = v.to_string();
                        }
                        let name = m
                            .get("displayName")
                            .or_else(|| m.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or(v)
                            .to_string();
                        let desc = m
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        if let Some(effs) =
                            m.get("supportedEffortLevels").and_then(Value::as_array)
                        {
                            let list: Vec<String> = effs
                                .iter()
                                .filter_map(|e| e.as_str().map(str::to_string))
                                .collect();
                            if !list.is_empty() {
                                model_efforts.insert(v.to_string(), list);
                            }
                        }
                        if let Some(cw) = infer_known_context_window(v) {
                            st.model_context_windows.insert(v.to_string(), cw);
                        }
                        choices.push(AgentConfigChoice {
                            value: v.to_string(),
                            name,
                            description: desc,
                        });
                    }
                    if !choices.is_empty() {
                        let cur = st
                            .config_option("model")
                            .map(|c| c.current_value.clone())
                            .filter(|c| !c.is_empty())
                            .unwrap_or(first_val);
                        st.upsert_config_option(AgentConfigOption {
                            id: "model".into(),
                            name: "Model".into(),
                            category: "model".into(),
                            current_value: cur.clone(),
                            options: choices,
                        });
                        if let Some(effs) = model_efforts.get(&cur) {
                            let cur_eff = st
                                .config_option("thought_level")
                                .map(|c| c.current_value.clone())
                                .unwrap_or_default();
                            st.upsert_config_option(effort_config_option(effs, &cur_eff));
                        }
                        st.sync_context_window_from_model();
                    }
                }
                if let Some(mode) = inner
                    .get("current_permission_mode")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    st.upsert_config_option(claude_default_mode_option(mode));
                }
                if let Some(cmds) = inner.get("commands").and_then(Value::as_array) {
                    st.slash_commands = cmds
                        .iter()
                        .filter_map(|c| {
                            let name = c.get("name").and_then(Value::as_str)?.to_string();
                            let description = c
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let hint = c
                                .get("argumentHint")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string);
                            Some(AgentSlashCommand {
                                name,
                                description,
                                hint,
                            })
                        })
                        .collect();
                }
                st.bump();
            } else if subtype == "error"
                && init_req_id != Some(req_id)
                && let Some(err) = resp.get("error").and_then(Value::as_str)
            {
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: err.to_string(),
                    is_error: true,
                });
                st.bump();
            }
        }
        "control_request" | "sdk_control_request" => {
            let req = val.get("request").unwrap_or(&Value::Null);
            let req_id = val
                .get("request_id")
                .or_else(|| req.get("request_id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let subtype = req.get("subtype").and_then(Value::as_str).unwrap_or("");
            if subtype == "can_use_tool" || subtype == "permission" {
                let tool_name = req
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Tool")
                    .to_string();
                let input = req
                    .get("input")
                    .or_else(|| req.get("tool_input"))
                    .cloned()
                    .unwrap_or(json!({}));
                let prompt_id = Uuid::new_v4().to_string();

                if tool_name == "AskUserQuestion"
                    && let Some(qs) = input.get("questions").and_then(Value::as_array)
                {
                    let mut fields = Vec::new();
                    let mut first_q = None;
                    for (idx, q) in qs.iter().enumerate() {
                        let q_text = q
                            .get("question")
                            .and_then(Value::as_str)
                            .unwrap_or("Question")
                            .to_string();
                        if first_q.is_none() {
                            first_q = Some(q_text.clone());
                        }
                        let header = q
                            .get("header")
                            .and_then(Value::as_str)
                            .unwrap_or(&q_text)
                            .to_string();
                        let multi_select = q
                            .get("multiSelect")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let options: Vec<AgentElicitationOption> = q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|o| {
                                        let label = o.get("label").and_then(Value::as_str)?;
                                        let description = o
                                            .get("description")
                                            .and_then(Value::as_str)
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(str::to_string);
                                        Some(AgentElicitationOption {
                                            value: label.to_string(),
                                            label: label.to_string(),
                                            description,
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let kind = if options.is_empty() {
                            AgentElicitationFieldKind::Text
                        } else if multi_select {
                            AgentElicitationFieldKind::MultiSelect
                        } else {
                            AgentElicitationFieldKind::SingleSelect
                        };
                        fields.push(AgentElicitationField {
                            key: q_text.clone(),
                            title: if header.is_empty() {
                                format!("Question {}", idx + 1)
                            } else {
                                header
                            },
                            description: Some(q_text),
                            kind,
                            allow_other: !options.is_empty(),
                            options,
                            required: true,
                            default_values: Vec::new(),
                        });
                    }
                    let msg = first_q.unwrap_or_else(|| "Claude Code has a question".to_string());
                    pending_controls.insert(
                        prompt_id.clone(),
                        ClaudePendingControl {
                            request_id: req_id.clone(),
                            original_input: input,
                            permission_suggestions: None,
                            is_ask_user_question: true,
                        },
                    );
                    st.items
                        .push(AgentTranscriptItem::Elicitation(AgentElicitationPrompt {
                            id: prompt_id,
                            rpc_id: Some(Value::String(req_id)),
                            message: msg.clone(),
                            fields,
                            resolved: None,
                            plan_review: None,
                        }));
                    st.status = AgentRunStatus::WaitingApproval;
                    st.pending_alert = Some(AgentPendingAlert {
                        title: "Claude Code has a question".to_string(),
                        body: msg,
                        needs_input: true,
                    });
                    st.bump();
                    return effect;
                }

                let display = req
                    .get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or(&tool_name);
                let summary = req
                    .get("description")
                    .and_then(Value::as_str)
                    .map(strip_ansi)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| summarize_tool_input_label(&tool_name, &input))
                    .unwrap_or_else(|| display.to_string());
                let reason = req
                    .get("decision_reason")
                    .and_then(Value::as_str)
                    .map(strip_ansi)
                    .filter(|s| !s.trim().is_empty());
                let input_pretty = serde_json::to_string_pretty(&input).unwrap_or_default();
                let detail = match reason {
                    Some(r) if !input_pretty.is_empty() && input_pretty != "{}" => {
                        Some(format!("{r}\n{input_pretty}"))
                    }
                    Some(r) => Some(r),
                    None if !input_pretty.is_empty() && input_pretty != "{}" => Some(input_pretty),
                    None => None,
                };
                let suggestions = req
                    .get("permission_suggestions")
                    .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
                    .cloned();
                let mut options = vec![AgentPermissionOption {
                    option_id: "allow".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }];
                if suggestions.is_some() {
                    options.push(AgentPermissionOption {
                        option_id: "allow_session".into(),
                        name: "Allow for session".into(),
                        kind: "allow_always".into(),
                    });
                }
                options.push(AgentPermissionOption {
                    option_id: "deny".into(),
                    name: "Deny".into(),
                    kind: "reject_once".into(),
                });

                pending_controls.insert(
                    prompt_id.clone(),
                    ClaudePendingControl {
                        request_id: req_id.clone(),
                        original_input: input,
                        permission_suggestions: suggestions,
                        is_ask_user_question: false,
                    },
                );
                st.items
                    .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                        id: prompt_id,
                        rpc_id: Some(Value::String(req_id)),
                        tool_name,
                        summary: summary.clone(),
                        detail,
                        options,
                        resolved: None,
                    }));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Claude Code needs approval".to_string(),
                    body: summary,
                    needs_input: true,
                });
                st.bump();
            } else if !req_id.is_empty() {
                effect.unknown_control_error = Some((
                    req_id,
                    format!("Unsupported control request subtype: {subtype}"),
                ));
            }
        }
        "control_cancel_request" => {
            if let Some(cancel_id) = val.get("request_id").and_then(Value::as_str) {
                let mut removed_prompt_id = None;
                pending_controls.retain(|pid, ctrl| {
                    if ctrl.request_id == cancel_id {
                        removed_prompt_id = Some(pid.clone());
                        false
                    } else {
                        true
                    }
                });
                if let Some(pid) = removed_prompt_id {
                    for item in &mut st.items {
                        match item {
                            AgentTranscriptItem::Permission(p)
                                if p.id == pid && p.resolved.is_none() =>
                            {
                                p.resolved = Some("Cancelled".into());
                            }
                            AgentTranscriptItem::Elicitation(e)
                                if e.id == pid && e.resolved.is_none() =>
                            {
                                e.resolved = Some("Cancelled".into());
                            }
                            _ => {}
                        }
                    }
                    if matches!(st.status, AgentRunStatus::WaitingApproval) {
                        st.status = AgentRunStatus::Streaming;
                    }
                    st.bump();
                }
            }
        }
        "system" => {
            let subtype = val.get("subtype").and_then(Value::as_str).unwrap_or("");
            match subtype {
                "init" => {
                    if let Some(ver) = val
                        .get("claude_code_version")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        st.agent_version = Some(ver.to_string());
                    }
                    if let Some(model) = val
                        .get("model")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(cw) = infer_known_context_window(model) {
                            st.model_context_windows.insert(model.to_string(), cw);
                        }
                        if let Some(opt) = st.config_options.iter_mut().find(|c| c.id == "model") {
                            opt.current_value = model.to_string();
                            if !opt.options.iter().any(|o| o.value == model) {
                                opt.options.insert(
                                    0,
                                    AgentConfigChoice {
                                        value: model.to_string(),
                                        name: model.to_string(),
                                        description: None,
                                    },
                                );
                            }
                        } else {
                            st.upsert_config_option(AgentConfigOption {
                                id: "model".into(),
                                name: "Model".into(),
                                category: "model".into(),
                                current_value: model.to_string(),
                                options: vec![AgentConfigChoice {
                                    value: model.to_string(),
                                    name: model.to_string(),
                                    description: None,
                                }],
                            });
                        }
                        st.sync_context_window_from_model();
                    }
                    if let Some(pm) = val
                        .get("permissionMode")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        st.upsert_config_option(claude_default_mode_option(pm));
                    }
                    if st.slash_commands.is_empty()
                        && let Some(cmds) = val.get("slash_commands").and_then(Value::as_array)
                    {
                        st.slash_commands = cmds
                            .iter()
                            .filter_map(|v| v.as_str())
                            .map(|name| AgentSlashCommand {
                                name: name.to_string(),
                                description: String::new(),
                                hint: None,
                            })
                            .collect();
                    }
                    st.bump();
                }
                "status" => {
                    if let Some(pm) = val
                        .get("permissionMode")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        st.upsert_config_option(claude_default_mode_option(pm));
                        st.bump();
                    }
                    if val.get("status").and_then(Value::as_str) == Some("compacting") {
                        st.compaction = Some(AgentCompactionStatus {
                            active: true,
                            reason: "threshold".into(),
                            action: "compact".into(),
                            tokens_before: None,
                            tokens_after: None,
                            error: None,
                        });
                        st.bump();
                    }
                }
                "compact_boundary" => {
                    let pre = val
                        .pointer("/compact_metadata/pre_tokens")
                        .and_then(Value::as_u64);
                    st.compaction = Some(AgentCompactionStatus {
                        active: false,
                        reason: "done".into(),
                        action: "compact".into(),
                        tokens_before: pre,
                        tokens_after: None,
                        error: None,
                    });
                    st.items.push(AgentTranscriptItem::Compaction {
                        id: Uuid::new_v4().to_string(),
                        tokens_before: pre,
                        tokens_after: None,
                        error: None,
                    });
                    st.bump();
                }
                "permission_denied" => {
                    if let Some(msg) = val.get("message").and_then(Value::as_str) {
                        st.items.push(AgentTranscriptItem::Notice {
                            id: Uuid::new_v4().to_string(),
                            text: msg.to_string(),
                            is_error: true,
                        });
                        st.bump();
                    }
                }
                _ => {}
            }
        }
        "stream_event" => {
            let Some(ev) = val.get("event") else {
                return effect;
            };
            let ev_type = ev.get("type").and_then(Value::as_str).unwrap_or("");
            match ev_type {
                "message_start" => {
                    *streamed_text = false;
                    *streamed_thinking = false;
                    *current_msg_id = ev
                        .pointer("/message/id")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let Some(u) = ev.pointer("/message/usage") {
                        apply_claude_usage_block(st, u);
                    }
                    if !matches!(st.status, AgentRunStatus::WaitingApproval) {
                        st.status = AgentRunStatus::Streaming;
                    }
                    st.bump();
                }
                "content_block_start" => {
                    if let Some(cb) = ev.get("content_block")
                        && cb.get("type").and_then(Value::as_str) == Some("tool_use")
                    {
                        let call_id = cb
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = cb
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_string();
                        if !call_id.is_empty() {
                            let (mcp_server, mcp_tool) = detect_mcp_server_and_tool(
                                &name,
                                &name,
                                None,
                                &st.active_mcp_servers,
                            );
                            let category = if mcp_server.is_some() {
                                AgentToolCategory::Mcp
                            } else {
                                classify_tool_category(None, &name, &name)
                            };
                            st.upsert_tool(AgentToolCall {
                                call_id,
                                name: name.clone(),
                                mcp_server,
                                mcp_tool,
                                category,
                                title: name,
                                intent: None,
                                status: AgentToolStatus::Running,
                                input_json: String::new(),
                                output_text: String::new(),
                                terminal_output: String::new(),
                                exit_code: None,
                                language: None,
                                file_path: None,
                                diff: None,
                                extra_diffs: Vec::new(),
                                sources: Vec::new(),
                                match_count: None,
                                started_ms: now_unix_ms(),
                                duration_ms: None,
                                expanded: false,
                            });
                        }
                    }
                }
                "content_block_delta" => {
                    let Some(delta) = ev.get("delta") else {
                        return effect;
                    };
                    match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text_delta" => {
                            if let Some(t) = delta.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                *streamed_text = true;
                                st.append_assistant_text(t);
                            }
                        }
                        "thinking_delta" => {
                            if let Some(t) = delta.get("thinking").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                *streamed_thinking = true;
                                st.append_thinking(t);
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => {
                    if let Some(u) = ev.get("usage") {
                        let out_toks = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                        if out_toks > 0 {
                            st.usage.output_tokens = st.usage.output_tokens.max(out_toks);
                            st.bump();
                        }
                    }
                }
                _ => {}
            }
        }
        "assistant" => {
            if let Some(err_tok) = val.get("error").and_then(Value::as_str)
                && !err_tok.is_empty()
            {
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: format!("Claude Code error: {err_tok}"),
                    is_error: true,
                });
                st.bump();
            }
            let Some(msg) = val.get("message") else {
                return effect;
            };
            let msg_id = msg.get("id").and_then(Value::as_str);
            if msg_id.is_some() && current_msg_id.as_deref() != msg_id {
                *current_msg_id = msg_id.map(str::to_string);
                *streamed_text = false;
                *streamed_thinking = false;
            }
            if let Some(u) = msg.get("usage") {
                apply_claude_usage_block(st, u);
            }
            if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if !*streamed_text
                                && let Some(t) = block.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                st.append_assistant_text(t);
                            }
                        }
                        "thinking" => {
                            if !*streamed_thinking
                                && let Some(t) = block.get("thinking").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                st.append_thinking(t);
                            }
                        }
                        "tool_use" | "server_tool_use" => {
                            let call_id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| Uuid::new_v4().to_string());
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool")
                                .to_string();
                            let input = block.get("input").cloned().unwrap_or(Value::Null);
                            let input_json = if input.is_null() {
                                String::new()
                            } else {
                                serde_json::to_string_pretty(&input).unwrap_or_default()
                            };
                            if name == "TodoWrite"
                                && let Some(todos) = input.get("todos").and_then(Value::as_array)
                            {
                                st.plan = todos
                                    .iter()
                                    .enumerate()
                                    .filter_map(|(i, t)| {
                                        let content =
                                            t.get("content").and_then(Value::as_str)?.to_string();
                                        let status = t
                                            .get("status")
                                            .and_then(Value::as_str)
                                            .unwrap_or("pending")
                                            .to_string();
                                        let id = t
                                            .get("id")
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                            .unwrap_or_else(|| format!("todo-{i}"));
                                        Some(AgentPlanEntry {
                                            id,
                                            content,
                                            status,
                                            phase: None,
                                            notes: None,
                                        })
                                    })
                                    .collect();
                            }
                            let (mcp_server, mcp_tool) = detect_mcp_server_and_tool(
                                &name,
                                &name,
                                None,
                                &st.active_mcp_servers,
                            );
                            let category = if mcp_server.is_some() {
                                AgentToolCategory::Mcp
                            } else {
                                classify_tool_category(None, &name, &name)
                            };
                            let mut diffs = extract_inline_diffs(&Value::Null, &input);
                            let diff = if diffs.is_empty() {
                                None
                            } else {
                                Some(diffs.remove(0))
                            };
                            let file_path = diff.as_ref().map(|d| d.path.clone()).or_else(|| {
                                input
                                    .get("file_path")
                                    .or_else(|| input.get("path"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            });
                            let intent = input
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .or_else(|| summarize_tool_input_label(&name, &input));
                            let language =
                                (name.eq_ignore_ascii_case("bash")).then(|| "bash".to_string());

                            if category == AgentToolCategory::Subagent {
                                let desc = input
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or("Subagent")
                                    .to_string();
                                let prompt = input
                                    .get("prompt")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                let role = input
                                    .get("subagent_type")
                                    .and_then(Value::as_str)
                                    .unwrap_or("agent")
                                    .to_string();
                                st.upsert_subagents(vec![AgentSubagentWorker {
                                    id: call_id.clone(),
                                    parent_call_id: call_id.clone(),
                                    agent_role: role,
                                    status: AgentToolStatus::Running,
                                    description: desc,
                                    task_prompt: prompt,
                                    resolved_model: input
                                        .get("model")
                                        .and_then(Value::as_str)
                                        .map(str::to_string),
                                    resolved_thinking: None,
                                    stage: Some("Running".into()),
                                    completion_percent: None,
                                    last_intent: None,
                                    current_tool: None,
                                    current_tool_args: None,
                                    recent_tools: Vec::new(),
                                    recent_output: Vec::new(),
                                    final_output: None,
                                    error: None,
                                    tool_count: 0,
                                    requests: 0,
                                    tokens: 0,
                                    context_tokens: 0,
                                    context_window: 0,
                                    cost_usd: 0.0,
                                    duration_ms: 0,
                                    is_async: input
                                        .get("run_in_background")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false),
                                }]);
                            }

                            st.upsert_tool(AgentToolCall {
                                call_id,
                                name: name.clone(),
                                mcp_server,
                                mcp_tool,
                                category,
                                title: name,
                                intent,
                                status: AgentToolStatus::Running,
                                input_json,
                                output_text: String::new(),
                                terminal_output: String::new(),
                                exit_code: None,
                                language,
                                file_path,
                                diff,
                                extra_diffs: diffs,
                                sources: Vec::new(),
                                match_count: None,
                                started_ms: now_unix_ms(),
                                duration_ms: None,
                                expanded: false,
                            });
                        }
                        _ => {}
                    }
                }
            }
            st.bump();
        }
        "user" => {
            if val.get("isReplay").and_then(Value::as_bool) == Some(true) {
                return effect;
            }
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let Some(tool_use_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                        continue;
                    };
                    let is_err = block
                        .get("is_error")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let output_text = extract_claude_tool_result_text(block.get("content"));
                    let status = if is_err {
                        AgentToolStatus::Failed
                    } else {
                        AgentToolStatus::Completed
                    };
                    for w in &mut st.subagents {
                        if w.id == tool_use_id {
                            w.status = status;
                            w.final_output = Some(output_text.clone());
                            if is_err {
                                w.error = Some(output_text.clone());
                            } else {
                                w.completion_percent = Some(100);
                            }
                        }
                    }
                    st.upsert_tool(AgentToolCall {
                        call_id: tool_use_id.to_string(),
                        name: String::new(),
                        mcp_server: None,
                        mcp_tool: None,
                        category: AgentToolCategory::Other,
                        title: String::new(),
                        intent: None,
                        status,
                        input_json: String::new(),
                        output_text,
                        terminal_output: String::new(),
                        exit_code: is_err.then_some(1),
                        language: None,
                        file_path: None,
                        diff: None,
                        extra_diffs: Vec::new(),
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms: None,
                        expanded: false,
                    });
                }
            }
        }
        "result" => {
            *streamed_text = false;
            *streamed_thinking = false;
            *current_msg_id = None;
            effect.turn_finished = true;
            for item in &mut st.items {
                if let AgentTranscriptItem::Tool(tc) = item
                    && tc.status == AgentToolStatus::Running
                {
                    tc.status = AgentToolStatus::Completed;
                }
            }
            for w in &mut st.subagents {
                if w.status == AgentToolStatus::Running && !w.is_async {
                    w.status = AgentToolStatus::Completed;
                }
            }
            if let Some(cost) = val.get("total_cost_usd").and_then(Value::as_f64)
                && cost > 0.0
            {
                st.usage.cost_usd = cost;
            }
            if let Some(mu) = val.get("modelUsage").and_then(Value::as_object) {
                for (model_name, entry) in mu {
                    if let Some(cw) = entry.get("contextWindow").and_then(Value::as_u64)
                        && cw > 0
                    {
                        st.model_context_windows.insert(model_name.clone(), cw);
                        if st.usage.context_window == 0 {
                            st.usage.context_window = cw;
                        }
                    }
                }
                st.sync_context_window_from_model();
            }
            if let Some(u) = val.get("usage") {
                apply_claude_usage_block(st, u);
            }
            st.usage.turn_started_ms = None;
            st.retry = None;

            let is_err = val.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            if is_err {
                st.queued_messages.retain(|q| !q.is_steering);
                let err_msg = val
                    .get("result")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| val.get("subtype").and_then(Value::as_str))
                    .unwrap_or("Claude Code turn failed")
                    .to_string();
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: err_msg.clone(),
                    is_error: true,
                });
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Claude Code error".into(),
                    body: err_msg,
                    needs_input: false,
                });
                st.status = AgentRunStatus::Idle;
            } else {
                let is_stray_bg = val.pointer("/origin/kind").is_some();
                if !is_stray_bg {
                    st.pending_alert = Some(AgentPendingAlert {
                        title: "Claude Code finished".into(),
                        body: last_assistant_preview(st),
                        needs_input: false,
                    });
                }
                st.status = AgentRunStatus::Idle;
            }
            st.bump();
        }
        _ => {}
    }
    effect
}

fn apply_claude_usage_block(st: &mut AgentTranscriptState, u: &Value) {
    let inp = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    let cr = u
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cw = u
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let think = u
        .pointer("/output_tokens_details/thinking_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ctx = inp + cr + cw + out;
    if ctx > 0 {
        st.usage.context_tokens = ctx;
    }
    if inp > 0 {
        st.usage.input_tokens = st.usage.input_tokens.max(inp);
    }
    if out > 0 {
        st.usage.output_tokens = st.usage.output_tokens.max(out);
    }
    if cr > 0 {
        st.usage.cache_read_tokens = st.usage.cache_read_tokens.max(cr);
    }
    if cw > 0 {
        st.usage.cache_write_tokens = st.usage.cache_write_tokens.max(cw);
    }
    if think > 0 {
        st.usage.reasoning_tokens = st.usage.reasoning_tokens.max(think);
    }
}

fn extract_claude_tool_result_text(content: Option<&Value>) -> String {
    let Some(c) = content else {
        return String::new();
    };
    if let Some(s) = c.as_str() {
        return s.to_string();
    }
    if let Some(arr) = c.as_array() {
        return arr
            .iter()
            .filter_map(|item| {
                item.get("text")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str())
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    serde_json::to_string_pretty(c).unwrap_or_default()
}

// ══════════════════════════════════════════════════════════════════════════════
// 2. CODEX BACKEND (`codex app-server` JSON-RPC 2.0)
// ══════════════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone)]
pub enum CodexPendingKind {
    CommandApproval,
    FileChangeApproval,
    PermissionsApproval { requested_permissions: Value },
    UserInput { question_ids: Vec<String> },
    McpElicitation,
}

#[derive(Debug, Clone)]
pub struct CodexPendingRequest {
    pub rpc_id: Value,
    pub kind: CodexPendingKind,
}

pub(crate) struct CodexWire {
    stdin: ChildStdin,
    next_id: u64,
    pub init_req_id: Option<u64>,
    pub model_list_req_id: Option<u64>,
    pub thread_req_id: Option<u64>,
    pub tried_resume: bool,
    pub thread_id: Option<String>,
    pub active_turn_id: Option<String>,
    pub cwd: PathBuf,
    pub resume_session_id: Option<String>,
    pub pending_prompts: VecDeque<(String, Vec<AgentImageAttachment>)>,
    pub pending_requests: HashMap<String, CodexPendingRequest>,
    pub streamed_item_ids: HashSet<String>,
    pub model_efforts: HashMap<String, (String, Vec<AgentConfigChoice>)>,
}

impl CodexWire {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn send_initialize(&mut self) -> bool {
        let id = self.alloc_id();
        self.init_req_id = Some(id);
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "termemu",
                        "title": "TermEmu",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": {
                        "experimentalApi": true
                    }
                }
            }),
        )
    }

    pub fn send_initialized(&mut self) -> bool {
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "method": "initialized"
            }),
        )
    }

    pub fn send_model_list(&mut self) -> bool {
        let id = self.alloc_id();
        self.model_list_req_id = Some(id);
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "model/list",
                "params": {
                    "limit": 50,
                    "includeHidden": false
                }
            }),
        )
    }

    pub fn send_thread_start(&mut self, mode: &str) -> bool {
        let id = self.alloc_id();
        self.thread_req_id = Some(id);
        self.tried_resume = false;
        let (approval, sandbox_str) = match mode {
            "never" => ("never", "workspace-write"),
            "read-only" => ("on-request", "read-only"),
            "full-access" => ("never", "danger-full-access"),
            _ => ("on-request", "workspace-write"),
        };
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "thread/start",
                "params": {
                    "cwd": self.cwd.to_string_lossy(),
                    "approvalPolicy": approval,
                    "sandbox": sandbox_str,
                    "serviceName": "termemu"
                }
            }),
        )
    }

    pub fn send_thread_resume(&mut self, sid: &str) -> bool {
        let id = self.alloc_id();
        self.thread_req_id = Some(id);
        self.tried_resume = true;
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "thread/resume",
                "params": {
                    "threadId": sid
                }
            }),
        )
    }

    pub fn send_turn_start(
        &mut self,
        text: &str,
        images: &[AgentImageAttachment],
        model: Option<&str>,
        effort: Option<&str>,
        mode: Option<&str>,
    ) -> bool {
        let Some(tid) = self.thread_id.clone() else {
            self.pending_prompts
                .push_back((text.to_string(), images.to_vec()));
            return true;
        };
        let id = self.alloc_id();
        let (approval, sandbox_policy) =
            codex_mode_to_policies(mode.unwrap_or("on-request"), &self.cwd);
        let mut params = Map::new();
        params.insert("threadId".into(), json!(tid));
        params.insert("input".into(), Value::Array(build_codex_input_items(text, images)));
        params.insert("cwd".into(), json!(self.cwd.to_string_lossy()));
        params.insert("approvalPolicy".into(), json!(approval));
        params.insert("sandboxPolicy".into(), sandbox_policy);
        if let Some(m) = model.filter(|s| !s.is_empty()) {
            params.insert("model".into(), json!(m));
        }
        if let Some(e) = effort.filter(|s| !s.is_empty()) {
            params.insert("effort".into(), json!(e));
        }
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "turn/start",
                "params": Value::Object(params)
            }),
        )
    }

    pub fn send_turn_steer(&mut self, text: &str, images: &[AgentImageAttachment]) -> bool {
        let (Some(tid), Some(turn_id)) = (self.thread_id.clone(), self.active_turn_id.clone())
        else {
            self.pending_prompts
                .push_back((text.to_string(), images.to_vec()));
            return true;
        };
        let id = self.alloc_id();
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "turn/steer",
                "params": {
                    "threadId": tid,
                    "input": build_codex_input_items(text, images),
                    "expectedTurnId": turn_id
                }
            }),
        )
    }

    pub fn send_turn_interrupt(&mut self) -> bool {
        let (Some(tid), Some(turn_id)) = (self.thread_id.clone(), self.active_turn_id.clone())
        else {
            return false;
        };
        let id = self.alloc_id();
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "turn/interrupt",
                "params": {
                    "threadId": tid,
                    "turnId": turn_id
                }
            }),
        )
    }

    pub fn send_permission_response(&mut self, prompt_id: &str, option_id: Option<&str>) -> bool {
        let Some(pending) = self.pending_requests.remove(prompt_id) else {
            return false;
        };
        let result = match pending.kind {
            CodexPendingKind::CommandApproval | CodexPendingKind::FileChangeApproval => {
                let decision = option_id.unwrap_or("cancel");
                json!({ "decision": decision })
            }
            CodexPendingKind::PermissionsApproval {
                requested_permissions,
            } => match option_id {
                Some("accept") => json!({ "permissions": requested_permissions, "scope": "turn" }),
                Some("acceptForSession") => {
                    json!({ "permissions": requested_permissions, "scope": "session" })
                }
                _ => json!({ "permissions": {}, "scope": "turn" }),
            },
            _ => json!({ "decision": "cancel" }),
        };
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": pending.rpc_id,
                "result": result
            }),
        )
    }

    pub fn send_elicitation_response(
        &mut self,
        prompt_id: &str,
        action: &str,
        content: Option<Value>,
    ) -> bool {
        let Some(pending) = self.pending_requests.remove(prompt_id) else {
            return false;
        };
        let result = match pending.kind {
            CodexPendingKind::UserInput { question_ids } => {
                let mut answers = Map::new();
                if action == "accept"
                    && let Some(obj) = content.as_ref().and_then(Value::as_object)
                {
                    for qid in question_ids {
                        if let Some(v) = obj.get(&qid) {
                            let vals: Vec<String> = match v {
                                Value::Array(arr) => arr
                                    .iter()
                                    .map(|x| {
                                        x.as_str()
                                            .map(str::to_string)
                                            .unwrap_or_else(|| x.to_string())
                                    })
                                    .collect(),
                                Value::String(s) => vec![s.clone()],
                                other => vec![other.to_string()],
                            };
                            answers.insert(qid, json!({ "answers": vals }));
                        }
                    }
                }
                json!({ "answers": Value::Object(answers) })
            }
            CodexPendingKind::McpElicitation => {
                if action == "accept" {
                    json!({ "action": "accept", "content": content.unwrap_or(json!({})) })
                } else {
                    json!({ "action": action, "content": Value::Null })
                }
            }
            _ => json!({ "action": action }),
        };
        send_ndjson(
            &mut self.stdin,
            &json!({
                "jsonrpc": "2.0",
                "id": pending.rpc_id,
                "result": result
            }),
        )
    }
}

fn codex_mode_from_policy(policy: &AgentSandboxPolicy) -> &'static str {
    if policy.sandbox_mode == AgentSandboxMode::ReadOnly {
        return "read-only";
    }
    if policy.sandbox_mode == AgentSandboxMode::Off
        && policy.permission_mode == AgentPermissionMode::FullAccess
    {
        return "full-access";
    }
    match policy.permission_mode {
        AgentPermissionMode::FullAccess => "never",
        _ => "on-request",
    }
}

fn codex_mode_to_policies(mode: &str, cwd: &Path) -> (&'static str, Value) {
    let cwd_s = cwd.to_string_lossy().to_string();
    match mode {
        "never" => (
            "never",
            json!({
                "type": "workspaceWrite",
                "writableRoots": [cwd_s],
                "networkAccess": true
            }),
        ),
        "read-only" => ("on-request", json!({ "type": "readOnly" })),
        "full-access" => ("never", json!({ "type": "dangerFullAccess" })),
        _ => (
            "on-request",
            json!({
                "type": "workspaceWrite",
                "writableRoots": [cwd_s],
                "networkAccess": false
            }),
        ),
    }
}

pub(crate) fn codex_default_mode_option(current: &str) -> AgentConfigOption {
    AgentConfigOption {
        id: "mode".into(),
        name: "Approval & Sandbox".into(),
        category: "mode".into(),
        current_value: if current.is_empty() {
            "on-request".into()
        } else {
            current.into()
        },
        options: vec![
            AgentConfigChoice {
                value: "on-request".into(),
                name: "On request".into(),
                description: Some("Workspace write sandbox; ask before untrusted commands.".into()),
            },
            AgentConfigChoice {
                value: "never".into(),
                name: "Auto".into(),
                description: Some("Workspace write sandbox without approval prompts.".into()),
            },
            AgentConfigChoice {
                value: "read-only".into(),
                name: "Read only".into(),
                description: Some("Read-only sandbox for planning and analysis.".into()),
            },
            AgentConfigChoice {
                value: "full-access".into(),
                name: "Full access".into(),
                description: Some("Unrestricted access without approval prompts.".into()),
            },
        ],
    }
}

pub(crate) fn spawn_codex_process(
    bin: &Path,
    cwd: &Path,
    resume_session_id: Option<String>,
    env_extra: &[(String, String)],
    policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
) -> Result<(Child, CodexWire)> {
    let mut cmd = Command::new(bin);
    cmd.arg("app-server")
        .current_dir(cwd)
        .env("PATH", crate::sandbox::enriched_agent_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in crate::secrets::collect_agent_env_vars() {
        cmd.env(k, v);
    }
    for (k, v) in env_extra {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", bin.display()))?;
    let stdin = child
        .stdin
        .take()
        .context("codex app-server stdin unavailable")?;
    if let Some(stderr) = child.stderr.take() {
        spawn_stderr_watcher(stderr, Arc::clone(&state), "Codex");
    }

    let initial_mode = codex_mode_from_policy(policy);
    {
        let mut st = state.lock();
        st.upsert_config_option(codex_default_mode_option(initial_mode));
        st.bump();
    }

    let mut wire = CodexWire {
        stdin,
        next_id: 1,
        init_req_id: None,
        model_list_req_id: None,
        thread_req_id: None,
        tried_resume: false,
        thread_id: None,
        active_turn_id: None,
        cwd: cwd.to_path_buf(),
        resume_session_id,
        pending_prompts: VecDeque::new(),
        pending_requests: HashMap::new(),
        streamed_item_ids: HashSet::new(),
        model_efforts: HashMap::new(),
    };
    if !wire.send_initialize() {
        let _ = child.kill();
        anyhow::bail!("Failed to send initialize handshake to codex app-server");
    }

    spawn_version_probe(bin.to_path_buf(), Arc::downgrade(&state));

    Ok((child, wire))
}

/// Pure, unit-testable Codex `app-server` notification & server-request handler.
/// Returns `true` when a turn just finished (`turn/completed`).
pub fn apply_codex_notification(
    st: &mut AgentTranscriptState,
    method: &str,
    params: &Value,
    rpc_id: Option<&Value>,
    active_turn_id: &mut Option<String>,
    streamed_item_ids: &mut HashSet<String>,
    pending_requests: &mut HashMap<String, CodexPendingRequest>,
) -> bool {
    let mut turn_finished = false;
    match method {
        "thread/started" => {
            if let Some(tid) = params.pointer("/thread/id").and_then(Value::as_str) {
                st.session_id = Some(tid.to_string());
            }
            if let Some(name) = params
                .pointer("/thread/name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                st.session_title = Some(name.to_string());
            }
            st.bump();
        }
        "thread/name/updated" => {
            if let Some(name) = params
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                st.session_title = Some(name.to_string());
                st.bump();
            }
        }
        "turn/started" => {
            *active_turn_id = params
                .pointer("/turn/id")
                .and_then(Value::as_str)
                .map(str::to_string);
            streamed_item_ids.clear();
            st.status = AgentRunStatus::Streaming;
            st.usage.turn_started_ms = Some(now_unix_ms());
            st.bump();
        }
        "turn/completed" => {
            *active_turn_id = None;
            turn_finished = true;
            for item in &mut st.items {
                if let AgentTranscriptItem::Tool(tc) = item
                    && tc.status == AgentToolStatus::Running
                {
                    tc.status = AgentToolStatus::Completed;
                }
            }
            for w in &mut st.subagents {
                if w.status == AgentToolStatus::Running && !w.is_async {
                    w.status = AgentToolStatus::Completed;
                }
            }
            st.usage.turn_started_ms = None;
            st.retry = None;

            let turn_status = params
                .pointer("/turn/status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            if turn_status == "failed" {
                st.queued_messages.retain(|q| !q.is_steering);
                let msg = params
                    .pointer("/turn/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex turn failed")
                    .to_string();
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: msg.clone(),
                    is_error: true,
                });
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex error".into(),
                    body: msg,
                    needs_input: false,
                });
            } else if turn_status != "interrupted" {
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex finished".into(),
                    body: last_assistant_preview(st),
                    needs_input: false,
                });
            }
            st.status = AgentRunStatus::Idle;
            st.bump();
        }
        "turn/plan/updated" => {
            if let Some(entries) = params.get("plan").and_then(Value::as_array) {
                st.plan = entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| {
                        let content = e.get("step").and_then(Value::as_str)?.to_string();
                        let raw_status = e
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("pending");
                        let status = match raw_status {
                            "inProgress" => "in_progress",
                            other => other,
                        }
                        .to_string();
                        Some(AgentPlanEntry {
                            id: format!("codex-step-{i}"),
                            content,
                            status,
                            phase: None,
                            notes: None,
                        })
                    })
                    .collect();
                st.bump();
            }
        }
        "thread/tokenUsage/updated" => {
            if let Some(tu) = params.get("tokenUsage") {
                if let Some(cw) = tu.get("modelContextWindow").and_then(Value::as_u64)
                    && cw > 0
                {
                    st.usage.context_window = cw;
                }
                if let Some(total) = tu.get("total") {
                    st.usage.input_tokens = total
                        .get("inputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(st.usage.input_tokens);
                    st.usage.output_tokens = total
                        .get("outputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(st.usage.output_tokens);
                    st.usage.cache_read_tokens = total
                        .get("cachedInputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(st.usage.cache_read_tokens);
                    st.usage.cache_write_tokens = total
                        .get("cacheWriteInputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(st.usage.cache_write_tokens);
                    st.usage.reasoning_tokens = total
                        .get("reasoningOutputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(st.usage.reasoning_tokens);
                }
                let ctx_src = tu.get("last").or_else(|| tu.get("total"));
                if let Some(c) = ctx_src {
                    let ctx = c
                        .get("totalTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(|| {
                            c.get("inputTokens").and_then(Value::as_u64).unwrap_or(0)
                                + c.get("outputTokens").and_then(Value::as_u64).unwrap_or(0)
                        });
                    if ctx > 0 {
                        st.usage.context_tokens = ctx;
                    }
                }
                st.sync_context_window_from_model();
                st.bump();
            }
        }
        "item/agentMessage/delta" | "item/plan/delta" => {
            if let Some(id) = params.get("itemId").and_then(Value::as_str) {
                streamed_item_ids.insert(id.to_string());
            }
            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                && !delta.is_empty()
            {
                st.append_assistant_text(delta);
            }
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            if let Some(id) = params.get("itemId").and_then(Value::as_str) {
                streamed_item_ids.insert(id.to_string());
            }
            if let Some(delta) = params.get("delta").and_then(Value::as_str)
                && !delta.is_empty()
            {
                st.append_thinking(delta);
            }
        }
        "item/reasoning/summaryPartAdded" => {
            st.append_thinking("\n");
        }
        "item/commandExecution/outputDelta" => {
            if let (Some(item_id), Some(delta)) = (
                params.get("itemId").and_then(Value::as_str),
                params.get("delta").and_then(Value::as_str),
            ) && !delta.is_empty()
            {
                st.upsert_tool(AgentToolCall {
                    call_id: item_id.to_string(),
                    name: "bash".into(),
                    mcp_server: None,
                    mcp_tool: None,
                    category: AgentToolCategory::Shell,
                    title: String::new(),
                    intent: None,
                    status: AgentToolStatus::Running,
                    input_json: String::new(),
                    output_text: String::new(),
                    terminal_output: delta.to_string(),
                    exit_code: None,
                    language: Some("bash".into()),
                    file_path: None,
                    diff: None,
                    extra_diffs: Vec::new(),
                    sources: Vec::new(),
                    match_count: None,
                    started_ms: now_unix_ms(),
                    duration_ms: None,
                    expanded: false,
                });
            }
        }
        "item/started" | "item/completed" => {
            let is_completed = method == "item/completed";
            let Some(item) = params.get("item") else {
                return false;
            };
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            let item_id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| Uuid::new_v4().to_string());

            match item_type {
                "agentMessage" | "plan" => {
                    if is_completed
                        && !streamed_item_ids.contains(&item_id)
                        && let Some(text) = item.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        st.append_assistant_text(text);
                    }
                }
                "reasoning" => {
                    if is_completed && !streamed_item_ids.contains(&item_id) {
                        let text = item
                            .get("summary")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        if !text.trim().is_empty() {
                            st.append_thinking(&text);
                        }
                    }
                }
                "commandExecution" => {
                    let command = item
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or("shell command")
                        .to_string();
                    let status = map_codex_item_status(
                        item.get("status").and_then(Value::as_str),
                        is_completed,
                    );
                    let exit_code = item
                        .get("exitCode")
                        .and_then(Value::as_i64)
                        .map(|v| v as i32);
                    let output_text = item
                        .get("aggregatedOutput")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let duration_ms = item.get("durationMs").and_then(Value::as_u64);
                    st.upsert_tool(AgentToolCall {
                        call_id: item_id,
                        name: "bash".into(),
                        mcp_server: None,
                        mcp_tool: None,
                        category: AgentToolCategory::Shell,
                        title: "bash".into(),
                        intent: Some(command.lines().next().unwrap_or(&command).to_string()),
                        status,
                        input_json: json!({ "command": command }).to_string(),
                        output_text,
                        terminal_output: String::new(),
                        exit_code,
                        language: Some("bash".into()),
                        file_path: None,
                        diff: None,
                        extra_diffs: Vec::new(),
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms,
                        expanded: false,
                    });
                }
                "fileChange" => {
                    let status = map_codex_item_status(
                        item.get("status").and_then(Value::as_str),
                        is_completed,
                    );
                    let mut diffs = Vec::new();
                    let mut first_path = None;
                    if let Some(changes) = item.get("changes").and_then(Value::as_array) {
                        for ch in changes {
                            let path = ch
                                .get("path")
                                .and_then(Value::as_str)
                                .unwrap_or("file")
                                .to_string();
                            if first_path.is_none() {
                                first_path = Some(path.clone());
                            }
                            if let Some(raw_diff) = ch.get("diff").and_then(Value::as_str)
                                && let Some((old_text, new_text)) =
                                    parse_unified_diff_pair(raw_diff)
                            {
                                diffs.push(AgentInlineDiff {
                                    path,
                                    old_text,
                                    new_text,
                                });
                            }
                        }
                    }
                    let diff = if diffs.is_empty() {
                        None
                    } else {
                        Some(diffs.remove(0))
                    };
                    st.upsert_tool(AgentToolCall {
                        call_id: item_id,
                        name: "edit".into(),
                        mcp_server: None,
                        mcp_tool: None,
                        category: AgentToolCategory::Edit,
                        title: "Edit files".into(),
                        intent: first_path.clone(),
                        status,
                        input_json: String::new(),
                        output_text: String::new(),
                        terminal_output: String::new(),
                        exit_code: None,
                        language: None,
                        file_path: first_path,
                        diff,
                        extra_diffs: diffs,
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms: None,
                        expanded: false,
                    });
                }
                "mcpToolCall" => {
                    let server = item
                        .get("server")
                        .and_then(Value::as_str)
                        .unwrap_or("mcp")
                        .to_string();
                    let tool = item
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or("call")
                        .to_string();
                    let status = map_codex_item_status(
                        item.get("status").and_then(Value::as_str),
                        is_completed,
                    );
                    let input_json = item
                        .get("arguments")
                        .map(|a| serde_json::to_string_pretty(a).unwrap_or_default())
                        .unwrap_or_default();
                    let output_text = item
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            item.get("result")
                                .filter(|r| !r.is_null())
                                .map(|r| serde_json::to_string_pretty(r).unwrap_or_default())
                        })
                        .unwrap_or_default();
                    st.upsert_tool(AgentToolCall {
                        call_id: item_id,
                        name: format!("mcp__{server}__{tool}"),
                        mcp_server: Some(server),
                        mcp_tool: Some(tool.clone()),
                        category: AgentToolCategory::Mcp,
                        title: tool,
                        intent: None,
                        status,
                        input_json,
                        output_text,
                        terminal_output: String::new(),
                        exit_code: None,
                        language: None,
                        file_path: None,
                        diff: None,
                        extra_diffs: Vec::new(),
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms: item.get("durationMs").and_then(Value::as_u64),
                        expanded: false,
                    });
                }
                "webSearch" => {
                    let query = item
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("web search")
                        .to_string();
                    st.upsert_tool(AgentToolCall {
                        call_id: item_id,
                        name: "web_search".into(),
                        mcp_server: None,
                        mcp_tool: None,
                        category: AgentToolCategory::Web,
                        title: "web_search".into(),
                        intent: Some(query),
                        status: if is_completed {
                            AgentToolStatus::Completed
                        } else {
                            AgentToolStatus::Running
                        },
                        input_json: String::new(),
                        output_text: String::new(),
                        terminal_output: String::new(),
                        exit_code: None,
                        language: None,
                        file_path: None,
                        diff: None,
                        extra_diffs: Vec::new(),
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms: None,
                        expanded: false,
                    });
                }
                "collabToolCall" | "collabAgentToolCall" => {
                    let tool = item
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or("subagent")
                        .to_string();
                    let prompt = item
                        .get("prompt")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let status = map_codex_item_status(
                        item.get("status").and_then(Value::as_str),
                        is_completed,
                    );
                    st.upsert_subagents(vec![AgentSubagentWorker {
                        id: item_id.clone(),
                        parent_call_id: item_id.clone(),
                        agent_role: "codex".into(),
                        status,
                        description: if prompt.is_empty() {
                            tool.clone()
                        } else {
                            prompt.chars().take(72).collect()
                        },
                        task_prompt: prompt,
                        resolved_model: None,
                        resolved_thinking: None,
                        stage: Some(tool.clone()),
                        completion_percent: (status == AgentToolStatus::Completed).then_some(100),
                        last_intent: None,
                        current_tool: None,
                        current_tool_args: None,
                        recent_tools: Vec::new(),
                        recent_output: Vec::new(),
                        final_output: None,
                        error: None,
                        tool_count: 0,
                        requests: 0,
                        tokens: 0,
                        context_tokens: 0,
                        context_window: 0,
                        cost_usd: 0.0,
                        duration_ms: 0,
                        is_async: false,
                    }]);
                    st.upsert_tool(AgentToolCall {
                        call_id: item_id,
                        name: tool.clone(),
                        mcp_server: None,
                        mcp_tool: None,
                        category: AgentToolCategory::Subagent,
                        title: tool,
                        intent: None,
                        status,
                        input_json: String::new(),
                        output_text: String::new(),
                        terminal_output: String::new(),
                        exit_code: None,
                        language: None,
                        file_path: None,
                        diff: None,
                        extra_diffs: Vec::new(),
                        sources: Vec::new(),
                        match_count: None,
                        started_ms: now_unix_ms(),
                        duration_ms: None,
                        expanded: false,
                    });
                }
                "contextCompaction" => {
                    st.compaction = Some(AgentCompactionStatus {
                        active: !is_completed,
                        reason: if is_completed { "done" } else { "threshold" }.into(),
                        action: "compact".into(),
                        tokens_before: None,
                        tokens_after: None,
                        error: None,
                    });
                    if is_completed {
                        st.items.push(AgentTranscriptItem::Compaction {
                            id: Uuid::new_v4().to_string(),
                            tokens_before: None,
                            tokens_after: None,
                            error: None,
                        });
                    }
                    st.bump();
                }
                _ => {}
            }
        }
        "item/commandExecution/requestApproval" => {
            if let Some(id_val) = rpc_id {
                let prompt_id = Uuid::new_v4().to_string();
                let cmd_text = params
                    .get("command")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        params
                            .pointer("/networkApprovalContext/host")
                            .and_then(Value::as_str)
                    })
                    .unwrap_or("Command execution")
                    .to_string();
                let reason = params
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                pending_requests.insert(
                    prompt_id.clone(),
                    CodexPendingRequest {
                        rpc_id: id_val.clone(),
                        kind: CodexPendingKind::CommandApproval,
                    },
                );
                st.items
                    .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                        id: prompt_id,
                        rpc_id: Some(id_val.clone()),
                        tool_name: "bash".into(),
                        summary: cmd_text.clone(),
                        detail: reason,
                        options: vec![
                            AgentPermissionOption {
                                option_id: "accept".into(),
                                name: "Allow once".into(),
                                kind: "allow_once".into(),
                            },
                            AgentPermissionOption {
                                option_id: "acceptForSession".into(),
                                name: "Allow for session".into(),
                                kind: "allow_always".into(),
                            },
                            AgentPermissionOption {
                                option_id: "decline".into(),
                                name: "Decline".into(),
                                kind: "reject_once".into(),
                            },
                        ],
                        resolved: None,
                    }));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex needs approval".into(),
                    body: cmd_text,
                    needs_input: true,
                });
                st.bump();
            }
        }
        "item/fileChange/requestApproval" => {
            if let Some(id_val) = rpc_id {
                let prompt_id = Uuid::new_v4().to_string();
                let summary = params
                    .get("reason")
                    .and_then(Value::as_str)
                    .or_else(|| params.get("grantRoot").and_then(Value::as_str))
                    .unwrap_or("Approve file changes")
                    .to_string();
                pending_requests.insert(
                    prompt_id.clone(),
                    CodexPendingRequest {
                        rpc_id: id_val.clone(),
                        kind: CodexPendingKind::FileChangeApproval,
                    },
                );
                st.items
                    .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                        id: prompt_id,
                        rpc_id: Some(id_val.clone()),
                        tool_name: "edit".into(),
                        summary: summary.clone(),
                        detail: params
                            .get("grantRoot")
                            .and_then(Value::as_str)
                            .map(|r| format!("Root: {r}")),
                        options: vec![
                            AgentPermissionOption {
                                option_id: "accept".into(),
                                name: "Allow once".into(),
                                kind: "allow_once".into(),
                            },
                            AgentPermissionOption {
                                option_id: "acceptForSession".into(),
                                name: "Allow for session".into(),
                                kind: "allow_always".into(),
                            },
                            AgentPermissionOption {
                                option_id: "decline".into(),
                                name: "Decline".into(),
                                kind: "reject_once".into(),
                            },
                        ],
                        resolved: None,
                    }));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex needs approval".into(),
                    body: summary,
                    needs_input: true,
                });
                st.bump();
            }
        }
        "item/permissions/requestApproval" => {
            if let Some(id_val) = rpc_id {
                let prompt_id = Uuid::new_v4().to_string();
                let summary = params
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("Approve sandbox permissions")
                    .to_string();
                let requested = params
                    .get("permissions")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let detail = serde_json::to_string_pretty(&requested).ok();
                pending_requests.insert(
                    prompt_id.clone(),
                    CodexPendingRequest {
                        rpc_id: id_val.clone(),
                        kind: CodexPendingKind::PermissionsApproval {
                            requested_permissions: requested,
                        },
                    },
                );
                st.items
                    .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                        id: prompt_id,
                        rpc_id: Some(id_val.clone()),
                        tool_name: "permissions".into(),
                        summary: summary.clone(),
                        detail,
                        options: vec![
                            AgentPermissionOption {
                                option_id: "accept".into(),
                                name: "Grant for turn".into(),
                                kind: "allow_once".into(),
                            },
                            AgentPermissionOption {
                                option_id: "acceptForSession".into(),
                                name: "Grant for session".into(),
                                kind: "allow_always".into(),
                            },
                            AgentPermissionOption {
                                option_id: "decline".into(),
                                name: "Deny".into(),
                                kind: "reject_once".into(),
                            },
                        ],
                        resolved: None,
                    }));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex needs permissions".into(),
                    body: summary,
                    needs_input: true,
                });
                st.bump();
            }
        }
        "item/tool/requestUserInput" | "tool/requestUserInput" => {
            if let Some(id_val) = rpc_id {
                let prompt_id = Uuid::new_v4().to_string();
                let mut fields = Vec::new();
                let mut q_ids = Vec::new();
                if let Some(qs) = params.get("questions").and_then(Value::as_array) {
                    for (i, q) in qs.iter().enumerate() {
                        let qid = q
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("q-{i}"));
                        let title = q
                            .get("header")
                            .or_else(|| q.get("question"))
                            .and_then(Value::as_str)
                            .unwrap_or(&qid)
                            .to_string();
                        let desc = q
                            .get("question")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let options: Vec<AgentElicitationOption> = q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|o| {
                                        let label = o.get("label").and_then(Value::as_str)?;
                                        let description = o
                                            .get("description")
                                            .and_then(Value::as_str)
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(str::to_string);
                                        Some(AgentElicitationOption {
                                            value: label.to_string(),
                                            label: label.to_string(),
                                            description,
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let kind = if options.is_empty() {
                            AgentElicitationFieldKind::Text
                        } else {
                            AgentElicitationFieldKind::SingleSelect
                        };
                        q_ids.push(qid.clone());
                        fields.push(AgentElicitationField {
                            key: qid,
                            title,
                            description: desc,
                            kind,
                            allow_other: !options.is_empty(),
                            options,
                            required: true,
                            default_values: Vec::new(),
                        });
                    }
                }
                let msg = fields
                    .first()
                    .and_then(|f| f.description.clone())
                    .unwrap_or_else(|| "Codex needs your input".into());
                pending_requests.insert(
                    prompt_id.clone(),
                    CodexPendingRequest {
                        rpc_id: id_val.clone(),
                        kind: CodexPendingKind::UserInput {
                            question_ids: q_ids,
                        },
                    },
                );
                st.items
                    .push(AgentTranscriptItem::Elicitation(AgentElicitationPrompt {
                        id: prompt_id,
                        rpc_id: Some(id_val.clone()),
                        message: msg.clone(),
                        fields,
                        resolved: None,
                        plan_review: None,
                    }));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex has a question".into(),
                    body: msg,
                    needs_input: true,
                });
                st.bump();
            }
        }
        "mcpServer/elicitation/request" => {
            if let Some(id_val) = rpc_id {
                let prompt = parse_elicitation_prompt_for_agent(
                    params,
                    Some(id_val),
                    &st.plan_draft,
                    &st.cwd,
                    AgentKind::Codex,
                );
                let prompt_id = prompt.id.clone();
                let preview = prompt.message.clone();
                pending_requests.insert(
                    prompt_id,
                    CodexPendingRequest {
                        rpc_id: id_val.clone(),
                        kind: CodexPendingKind::McpElicitation,
                    },
                );
                st.items.push(AgentTranscriptItem::Elicitation(prompt));
                st.status = AgentRunStatus::WaitingApproval;
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Codex has a question".into(),
                    body: preview,
                    needs_input: true,
                });
                st.bump();
            }
        }
        "error" => {
            let will_retry = params
                .get("willRetry")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let msg = params
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("Codex error")
                .to_string();
            if will_retry {
                st.retry = Some(AgentRetryStatus {
                    active: true,
                    attempt: 1,
                    max_attempts: 3,
                    delay_ms: 0,
                    error: Some(msg),
                });
            } else {
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: msg,
                    is_error: true,
                });
            }
            st.bump();
        }
        _ => {}
    }
    turn_finished
}

fn map_codex_item_status(raw: Option<&str>, is_completed: bool) -> AgentToolStatus {
    match raw.unwrap_or("") {
        "completed" => AgentToolStatus::Completed,
        "failed" | "declined" | "error" => AgentToolStatus::Failed,
        "inProgress" => AgentToolStatus::Running,
        _ if is_completed => AgentToolStatus::Completed,
        _ => AgentToolStatus::Running,
    }
}

pub(crate) fn apply_codex_response(
    wire: &mut CodexWire,
    st_lock: &Arc<Mutex<AgentTranscriptState>>,
    resp_id: u64,
    json: &Value,
) {
    if wire.init_req_id == Some(resp_id) {
        wire.init_req_id = None;
        if let Some(err) = json.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Codex initialize failed");
            let mut st = st_lock.lock();
            st.status = AgentRunStatus::Error(msg.to_string());
            st.bump();
            return;
        }
        if let Some(ua) = json.pointer("/result/userAgent").and_then(Value::as_str)
            && let Some(ver) = extract_first_semver_token(ua)
        {
            let mut st = st_lock.lock();
            st.agent_version = Some(ver);
            st.bump();
        }
        let _ = wire.send_initialized();
        let _ = wire.send_model_list();
        let mode = st_lock
            .lock()
            .config_option("mode")
            .map(|c| c.current_value.clone())
            .unwrap_or_else(|| "on-request".into());
        if let Some(sid) = wire.resume_session_id.clone() {
            let _ = wire.send_thread_resume(&sid);
        } else {
            let _ = wire.send_thread_start(&mode);
        }
        return;
    }

    if wire.model_list_req_id == Some(resp_id) {
        wire.model_list_req_id = None;
        if let Some(arr) = json.pointer("/result/data").and_then(Value::as_array) {
            let mut choices = Vec::new();
            let mut default_model = String::new();
            wire.model_efforts.clear();
            let mut st = st_lock.lock();
            for item in arr {
                if item.get("hidden").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let Some(id) = item
                    .get("id")
                    .or_else(|| item.get("model"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let name = item
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string();
                let is_def = item
                    .get("isDefault")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if is_def || default_model.is_empty() {
                    default_model = id.to_string();
                }
                if let Some(cw) = infer_known_context_window(id) {
                    st.model_context_windows.insert(id.to_string(), cw);
                }
                let def_eff = item
                    .get("defaultReasoningEffort")
                    .and_then(Value::as_str)
                    .unwrap_or("medium")
                    .to_string();
                let effs: Vec<AgentConfigChoice> = item
                    .get("supportedReasoningEfforts")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(|e| {
                                let v = e
                                    .get("reasoningEffort")
                                    .and_then(Value::as_str)
                                    .or_else(|| e.as_str())?
                                    .to_string();
                                let desc = e
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .map(str::to_string);
                                let lbl = match v.as_str() {
                                    "none" | "off" => "Off",
                                    "minimal" => "Min",
                                    "low" => "Low",
                                    "medium" => "Medium",
                                    "high" => "High",
                                    "xhigh" => "XHigh",
                                    "max" => "Max",
                                    other => other,
                                }
                                .to_string();
                                Some(AgentConfigChoice {
                                    value: v,
                                    name: lbl,
                                    description: desc,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !effs.is_empty() {
                    wire.model_efforts.insert(id.to_string(), (def_eff, effs));
                }
                choices.push(AgentConfigChoice {
                    value: id.to_string(),
                    name,
                    description: None,
                });
            }
            if !choices.is_empty() {
                st.upsert_config_option(AgentConfigOption {
                    id: "model".into(),
                    name: "Model".into(),
                    category: "model".into(),
                    current_value: default_model.clone(),
                    options: choices,
                });
                if let Some((def_eff, eff_choices)) = wire.model_efforts.get(&default_model) {
                    st.upsert_config_option(AgentConfigOption {
                        id: "thought_level".into(),
                        name: "Reasoning Effort".into(),
                        category: "thought_level".into(),
                        current_value: def_eff.clone(),
                        options: eff_choices.clone(),
                    });
                }
                st.sync_context_window_from_model();
                st.bump();
            }
        }
        return;
    }

    if wire.thread_req_id == Some(resp_id) {
        wire.thread_req_id = None;
        if let Some(err) = json.get("error") {
            if wire.tried_resume {
                let mode = st_lock
                    .lock()
                    .config_option("mode")
                    .map(|c| c.current_value.clone())
                    .unwrap_or_else(|| "on-request".into());
                let _ = wire.send_thread_start(&mode);
            } else {
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex thread/start failed");
                let mut st = st_lock.lock();
                st.status = AgentRunStatus::Error(msg.to_string());
                st.bump();
            }
            return;
        }
        let thread = json.pointer("/result/thread").unwrap_or(&Value::Null);
        let tid = thread
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| wire.resume_session_id.clone());
        let title = thread
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        wire.thread_id = tid.clone();

        let next_prompt = wire.pending_prompts.pop_front();
        let (sel_model, sel_effort, sel_mode) = {
            let mut st = st_lock.lock();
            if let Some(t) = tid {
                st.session_id = Some(t);
            }
            if let Some(name) = title {
                st.session_title = Some(name);
            }
            st.status = if next_prompt.is_none() {
                AgentRunStatus::Idle
            } else {
                st.usage.turn_started_ms = Some(now_unix_ms());
                AgentRunStatus::Streaming
            };
            let m = st.config_option("model").map(|c| c.current_value.clone());
            let e = st
                .config_option("thought_level")
                .map(|c| c.current_value.clone());
            let md = st.config_option("mode").map(|c| c.current_value.clone());
            st.bump();
            (m, e, md)
        };
        if let Some((prompt, images)) = next_prompt {
            let _ = wire.send_turn_start(
                &prompt,
                &images,
                sel_model.as_deref(),
                sel_effort.as_deref(),
                sel_mode.as_deref(),
            );
        }
        return;
    }

    if let Some(turn_id) = json.pointer("/result/turn/id").and_then(Value::as_str) {
        wire.active_turn_id = Some(turn_id.to_string());
    }
}

// ══════════════════════════════════════════════════════════════════════════════
// 3. PI BACKEND (`pi --mode rpc` NDJSON)
// ══════════════════════════════════════════════════════════════════════════════

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiUiKind {
    Confirm,
    Select,
    Input,
}

#[derive(Debug, Clone)]
pub struct PiPendingUi {
    pub request_id: String,
    pub kind: PiUiKind,
}

pub(crate) struct PiWire {
    stdin: ChildStdin,
    next_id: u64,
    pub initialized: bool,
    pub pending_prompts: VecDeque<(String, Vec<AgentImageAttachment>)>,
    pub pending_ui: HashMap<String, PiPendingUi>,
}

impl PiWire {
    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}-{}", self.next_id);
        self.next_id += 1;
        id
    }

    pub fn send_startup_queries(&mut self, replay_messages: bool) -> bool {
        let ok1 = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-init-state", "type": "get_state" }),
        );
        let _ = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-init-models", "type": "get_available_models" }),
        );
        let _ = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-init-thinking", "type": "get_available_thinking_levels" }),
        );
        let _ = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-init-commands", "type": "get_commands" }),
        );
        let _ = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-init-stats", "type": "get_session_stats" }),
        );
        if replay_messages {
            let _ = send_ndjson(
                &mut self.stdin,
                &json!({ "id": "pi-init-messages", "type": "get_messages" }),
            );
        }
        ok1
    }

    pub fn send_prompt(&mut self, text: &str, images: &[AgentImageAttachment]) -> bool {
        let id = self.alloc_id("pi-prompt");
        let mut obj = Map::new();
        obj.insert("id".into(), json!(id));
        obj.insert("type".into(), json!("prompt"));
        obj.insert("message".into(), json!(text));
        if !images.is_empty() {
            obj.insert("images".into(), Value::Array(build_pi_images(images)));
        }
        send_ndjson(&mut self.stdin, &Value::Object(obj))
    }

    pub fn send_steering(
        &mut self,
        text: &str,
        images: &[AgentImageAttachment],
        is_steering: bool,
    ) -> bool {
        let id = self.alloc_id(if is_steering { "pi-steer" } else { "pi-follow" });
        let cmd = if is_steering { "steer" } else { "follow_up" };
        let mut obj = Map::new();
        obj.insert("id".into(), json!(id));
        obj.insert("type".into(), json!(cmd));
        obj.insert("message".into(), json!(text));
        if !images.is_empty() {
            obj.insert("images".into(), Value::Array(build_pi_images(images)));
        }
        send_ndjson(&mut self.stdin, &Value::Object(obj))
    }

    pub fn send_abort(&mut self) {
        let _ = send_ndjson(&mut self.stdin, &json!({ "type": "clear_queue" }));
        let _ = send_ndjson(&mut self.stdin, &json!({ "type": "abort" }));
    }

    pub fn send_new_session(&mut self) -> bool {
        let id = self.alloc_id("pi-new");
        let ok = send_ndjson(&mut self.stdin, &json!({ "id": id, "type": "new_session" }));
        let _ = self.send_startup_queries(false);
        ok
    }

    pub fn send_request_stats(&mut self) {
        let _ = send_ndjson(
            &mut self.stdin,
            &json!({ "id": "pi-stats", "type": "get_session_stats" }),
        );
    }

    pub fn send_set_config(&mut self, config_id: &str, value: &str) -> bool {
        match config_id {
            "model" => {
                let (provider, model_id) = value.split_once('/').unwrap_or(("", value));
                let id = self.alloc_id("pi-model");
                let ok = send_ndjson(
                    &mut self.stdin,
                    &json!({
                        "id": id,
                        "type": "set_model",
                        "provider": provider,
                        "modelId": model_id
                    }),
                );
                let _ = send_ndjson(
                    &mut self.stdin,
                    &json!({ "id": "pi-init-thinking", "type": "get_available_thinking_levels" }),
                );
                let _ = send_ndjson(
                    &mut self.stdin,
                    &json!({ "id": "pi-init-state", "type": "get_state" }),
                );
                ok
            }
            "thought_level" | "thinking" => {
                let id = self.alloc_id("pi-think");
                send_ndjson(
                    &mut self.stdin,
                    &json!({ "id": id, "type": "set_thinking_level", "level": value }),
                )
            }
            _ => false,
        }
    }

    pub fn send_permission_response(&mut self, prompt_id: &str, option_id: Option<&str>) -> bool {
        let Some(pending) = self.pending_ui.remove(prompt_id) else {
            return false;
        };
        let payload = match (pending.kind, option_id) {
            (PiUiKind::Confirm, Some("allow")) => {
                json!({ "type": "extension_ui_response", "id": pending.request_id, "confirmed": true })
            }
            (PiUiKind::Confirm, Some(_)) => {
                json!({ "type": "extension_ui_response", "id": pending.request_id, "confirmed": false })
            }
            (PiUiKind::Select, Some(val)) => {
                json!({ "type": "extension_ui_response", "id": pending.request_id, "value": val })
            }
            (_, None) => {
                json!({ "type": "extension_ui_response", "id": pending.request_id, "cancelled": true })
            }
            (PiUiKind::Input, Some(val)) => {
                json!({ "type": "extension_ui_response", "id": pending.request_id, "value": val })
            }
        };
        send_ndjson(&mut self.stdin, &payload)
    }

    pub fn send_elicitation_response(
        &mut self,
        prompt_id: &str,
        action: &str,
        content: Option<Value>,
    ) -> bool {
        let Some(pending) = self.pending_ui.remove(prompt_id) else {
            return false;
        };
        let payload = if action == "accept" {
            let val = content
                .as_ref()
                .and_then(Value::as_object)
                .and_then(|m| m.values().next())
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            json!({ "type": "extension_ui_response", "id": pending.request_id, "value": val })
        } else {
            json!({ "type": "extension_ui_response", "id": pending.request_id, "cancelled": true })
        };
        send_ndjson(&mut self.stdin, &payload)
    }
}

pub(crate) fn spawn_pi_process(
    bin: &Path,
    cwd: &Path,
    resume_session_id: Option<&str>,
    continue_latest: bool,
    env_extra: &[(String, String)],
    policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
) -> Result<(Child, PiWire)> {
    let mut cmd = Command::new(bin);
    let pi_prompt = match crate::memory::build_shared_memory_prompt_block(cwd, 2400) {
        Some(mem) => format!("{TERMEMU_VISUAL_CHAT_PROMPT}\n\n{mem}"),
        None => TERMEMU_VISUAL_CHAT_PROMPT.to_string(),
    };
    cmd.args(["--mode", "rpc", "--append-system-prompt", &pi_prompt]);
    if matches!(
        policy.permission_mode,
        AgentPermissionMode::FullAccess | AgentPermissionMode::Auto
    ) {
        cmd.arg("--approve");
    }
    if policy.is_sandboxed() && !policy.network_access {
        cmd.arg("--offline");
    }
    let has_replay = if let Some(sid) = resume_session_id.map(str::trim).filter(|s| !s.is_empty())
    {
        cmd.args(["--session", sid]);
        true
    } else if continue_latest {
        cmd.arg("--continue");
        true
    } else {
        false
    };

    cmd.current_dir(cwd)
        .env("PATH", crate::sandbox::enriched_agent_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in crate::secrets::collect_agent_env_vars() {
        cmd.env(k, v);
    }
    for (k, v) in env_extra {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", bin.display()))?;
    let stdin = child.stdin.take().context("pi RPC stdin unavailable")?;
    if let Some(stderr) = child.stderr.take() {
        spawn_stderr_watcher(stderr, Arc::clone(&state), "Pi");
    }

    let mut wire = PiWire {
        stdin,
        next_id: 1,
        initialized: false,
        pending_prompts: VecDeque::new(),
        pending_ui: HashMap::new(),
    };
    if !wire.send_startup_queries(has_replay) {
        let _ = child.kill();
        anyhow::bail!("Failed to send startup RPC queries to pi");
    }

    spawn_version_probe(bin.to_path_buf(), Arc::downgrade(&state));

    Ok((child, wire))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PiLineEffect {
    pub became_ready: bool,
    pub request_stats: bool,
    pub turn_settled: bool,
}

/// Pure, unit-testable Pi `--mode rpc` stdout line processor.
pub fn apply_pi_rpc_line(
    st: &mut AgentTranscriptState,
    raw_line: &str,
    pending_ui: &mut HashMap<String, PiPendingUi>,
) -> PiLineEffect {
    let mut effect = PiLineEffect::default();
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || !trimmed.starts_with('{') {
        return effect;
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return effect;
    };

    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "response" => {
            let command = val.get("command").and_then(Value::as_str).unwrap_or("");
            let success = val.get("success").and_then(Value::as_bool).unwrap_or(false);
            if !success {
                if let Some(err) = val.get("error").and_then(Value::as_str)
                    && matches!(command, "prompt" | "steer" | "follow_up" | "set_model")
                {
                    st.items.push(AgentTranscriptItem::Notice {
                        id: Uuid::new_v4().to_string(),
                        text: format!("Pi ({command}): {err}"),
                        is_error: true,
                    });
                    st.bump();
                }
                return effect;
            }
            let data = val.get("data").unwrap_or(&Value::Null);
            match command {
                "get_state" => {
                    if let Some(sid) = data
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        st.session_id = Some(sid.to_string());
                    }
                    if let Some(name) = data
                        .get("sessionName")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        st.session_title = Some(name.to_string());
                    }
                    if let Some(model) = data.get("model").filter(|m| m.is_object()) {
                        let raw_id = model.get("id").and_then(Value::as_str).unwrap_or("");
                        let raw_prov = model.get("provider").and_then(Value::as_str).unwrap_or("");
                        let is_placeholder = raw_id.is_empty()
                            || raw_id.eq_ignore_ascii_case("unknown")
                            || raw_prov.eq_ignore_ascii_case("unknown");
                        if !is_placeholder {
                            let sel = format_pi_model_selector(model);
                            let label = model
                                .get("name")
                                .or_else(|| model.get("id"))
                                .and_then(Value::as_str)
                                .unwrap_or(&sel)
                                .to_string();
                            if let Some(cw) = model.get("contextWindow").and_then(Value::as_u64)
                                && cw > 0
                            {
                                st.model_context_windows.insert(sel.clone(), cw);
                                st.usage.context_window = cw;
                            }
                            if let Some(opt) = st.config_options.iter_mut().find(|c| c.id == "model")
                            {
                                opt.current_value = sel;
                            } else {
                                st.upsert_config_option(AgentConfigOption {
                                    id: "model".into(),
                                    name: "Model".into(),
                                    category: "model".into(),
                                    current_value: sel.clone(),
                                    options: vec![AgentConfigChoice {
                                        value: sel,
                                        name: label,
                                        description: None,
                                    }],
                                });
                            }
                        }
                    }
                    if let Some(tl) = data.get("thinkingLevel").and_then(Value::as_str) {
                        if let Some(opt) = st
                            .config_options
                            .iter_mut()
                            .find(|c| c.id == "thought_level")
                        {
                            opt.current_value = tl.to_string();
                        } else {
                            st.upsert_config_option(effort_config_option(
                                &["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                                    .iter()
                                    .map(|s| (*s).to_string())
                                    .collect::<Vec<_>>(),
                                tl,
                            ));
                        }
                    }
                    let is_streaming = data
                        .get("isStreaming")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if matches!(st.status, AgentRunStatus::Connecting) {
                        st.status = if is_streaming {
                            AgentRunStatus::Streaming
                        } else {
                            AgentRunStatus::Idle
                        };
                        effect.became_ready = true;
                    }
                    st.sync_context_window_from_model();
                    st.bump();
                }
                "get_available_models" => {
                    if let Some(models) = data.get("models").and_then(Value::as_array) {
                        let mut choices = Vec::new();
                        let mut first_sel = String::new();
                        for m in models {
                            let sel = format_pi_model_selector(m);
                            if sel.is_empty() {
                                continue;
                            }
                            if first_sel.is_empty() {
                                first_sel = sel.clone();
                            }
                            let name = m
                                .get("name")
                                .or_else(|| m.get("id"))
                                .and_then(Value::as_str)
                                .unwrap_or(&sel)
                                .to_string();
                            if let Some(cw) = m.get("contextWindow").and_then(Value::as_u64)
                                && cw > 0
                            {
                                st.model_context_windows.insert(sel.clone(), cw);
                                if let Some(id) = m.get("id").and_then(Value::as_str) {
                                    st.model_context_windows.insert(id.to_string(), cw);
                                }
                            }
                            choices.push(AgentConfigChoice {
                                value: sel,
                                name,
                                description: None,
                            });
                        }
                        if !choices.is_empty() {
                            let cur = st
                                .config_option("model")
                                .map(|c| c.current_value.clone())
                                .filter(|s| !s.is_empty())
                                .unwrap_or(first_sel);
                            st.upsert_config_option(AgentConfigOption {
                                id: "model".into(),
                                name: "Model".into(),
                                category: "model".into(),
                                current_value: cur,
                                options: choices,
                            });
                            st.sync_context_window_from_model();
                            st.bump();
                        }
                    }
                }
                "get_available_thinking_levels" => {
                    if let Some(levels) = data.get("levels").and_then(Value::as_array) {
                        let list: Vec<String> = levels
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect();
                        if !list.is_empty() {
                            let cur = st
                                .config_option("thought_level")
                                .map(|c| c.current_value.clone())
                                .unwrap_or_default();
                            st.upsert_config_option(effort_config_option(&list, &cur));
                            st.bump();
                        }
                    }
                }
                "get_commands" => {
                    if let Some(cmds) = data.get("commands").and_then(Value::as_array) {
                        st.slash_commands = cmds
                            .iter()
                            .filter_map(|c| {
                                let name = c.get("name").and_then(Value::as_str)?.to_string();
                                let description = c
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                Some(AgentSlashCommand {
                                    name,
                                    description,
                                    hint: None,
                                })
                            })
                            .collect();
                        st.bump();
                    }
                }
                "get_session_stats" => {
                    if let Some(sid) = data
                        .get("sessionId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        st.session_id = Some(sid.to_string());
                    }
                    if let Some(toks) = data.get("tokens") {
                        st.usage.input_tokens = toks
                            .get("input")
                            .and_then(Value::as_u64)
                            .unwrap_or(st.usage.input_tokens);
                        st.usage.output_tokens = toks
                            .get("output")
                            .and_then(Value::as_u64)
                            .unwrap_or(st.usage.output_tokens);
                        st.usage.cache_read_tokens = toks
                            .get("cacheRead")
                            .and_then(Value::as_u64)
                            .unwrap_or(st.usage.cache_read_tokens);
                        st.usage.cache_write_tokens = toks
                            .get("cacheWrite")
                            .and_then(Value::as_u64)
                            .unwrap_or(st.usage.cache_write_tokens);
                    }
                    if let Some(cost) = data.get("cost").and_then(Value::as_f64) {
                        st.usage.cost_usd = cost;
                    }
                    if let Some(cu) = data.get("contextUsage") {
                        if let Some(cw) = cu.get("contextWindow").and_then(Value::as_u64)
                            && cw > 0
                        {
                            st.usage.context_window = cw;
                        }
                        if let Some(used) = cu.get("tokens").and_then(Value::as_u64) {
                            st.usage.context_tokens = used;
                        }
                    }
                    st.bump();
                }
                "get_messages" => {
                    if let Some(msgs) = data.get("messages").and_then(Value::as_array)
                        && st.items.is_empty()
                    {
                        for msg in msgs {
                            replay_pi_history_message(st, msg);
                        }
                        st.bump();
                    }
                }
                "prompt" => {
                    if data.get("disposition").and_then(Value::as_str) == Some("handled") {
                        st.status = AgentRunStatus::Idle;
                        st.usage.turn_started_ms = None;
                        st.bump();
                    }
                }
                _ => {}
            }
        }
        "agent_start" => {
            st.status = AgentRunStatus::Streaming;
            if st.usage.turn_started_ms.is_none() {
                st.usage.turn_started_ms = Some(now_unix_ms());
            }
            st.bump();
        }
        "message_update" => {
            if let Some(u) = val.get("usage") {
                apply_pi_usage(st, u);
            }
            let Some(ev) = val.get("assistantMessageEvent") else {
                return effect;
            };
            match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                "text_delta" => {
                    if let Some(delta) = ev.get("delta").and_then(Value::as_str)
                        && !delta.is_empty()
                    {
                        st.append_assistant_text(delta);
                    }
                }
                "thinking_delta" => {
                    if let Some(delta) = ev.get("delta").and_then(Value::as_str)
                        && !delta.is_empty()
                    {
                        st.append_thinking(delta);
                    }
                }
                "toolcall_start" => {
                    let call_id = ev
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = ev
                        .get("toolName")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_string();
                    if !call_id.is_empty() {
                        let (mcp_server, mcp_tool) = detect_mcp_server_and_tool(
                            &name,
                            &name,
                            None,
                            &st.active_mcp_servers,
                        );
                        let category = if mcp_server.is_some() {
                            AgentToolCategory::Mcp
                        } else {
                            classify_tool_category(None, &name, &name)
                        };
                        st.upsert_tool(AgentToolCall {
                            call_id,
                            name: name.clone(),
                            mcp_server,
                            mcp_tool,
                            category,
                            title: name,
                            intent: None,
                            status: AgentToolStatus::Running,
                            input_json: String::new(),
                            output_text: String::new(),
                            terminal_output: String::new(),
                            exit_code: None,
                            language: None,
                            file_path: None,
                            diff: None,
                            extra_diffs: Vec::new(),
                            sources: Vec::new(),
                            match_count: None,
                            started_ms: now_unix_ms(),
                            duration_ms: None,
                            expanded: false,
                        });
                    }
                }
                "error" => {
                    if let Some(msg) = ev
                        .pointer("/error/errorMessage")
                        .or_else(|| ev.get("reason"))
                        .and_then(Value::as_str)
                    {
                        st.items.push(AgentTranscriptItem::Notice {
                            id: Uuid::new_v4().to_string(),
                            text: format!("Pi error: {msg}"),
                            is_error: true,
                        });
                        st.bump();
                    }
                }
                _ => {}
            }
        }
        "message_end" => {
            if let Some(u) = val.pointer("/message/usage") {
                apply_pi_usage(st, u);
            }
            if let Some(err) = val
                .pointer("/message/errorMessage")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: err.to_string(),
                    is_error: true,
                });
                st.bump();
            }
        }
        "tool_execution_start" | "tool_execution_update" | "tool_execution_end" => {
            let call_id = val
                .get("toolCallId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let name = val
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let args = val.get("args").cloned().unwrap_or(Value::Null);
            let input_json = if args.is_null() {
                String::new()
            } else {
                serde_json::to_string_pretty(&args).unwrap_or_default()
            };
            let result_val = val.get("result").or_else(|| val.get("partialResult"));
            let (mcp_server, mcp_tool) =
                detect_mcp_server_and_tool(&name, &name, result_val, &st.active_mcp_servers);
            let category = if mcp_server.is_some() {
                AgentToolCategory::Mcp
            } else {
                classify_tool_category(None, &name, &name)
            };
            let is_err = val
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let status = match kind {
                "tool_execution_end" => {
                    if is_err {
                        AgentToolStatus::Failed
                    } else {
                        AgentToolStatus::Completed
                    }
                }
                _ => AgentToolStatus::Running,
            };
            let output_text = extract_pi_tool_text(result_val);
            let mut diffs = extract_inline_diffs(&Value::Null, &args);
            if diffs.is_empty()
                && let Some(raw_diff) = result_val
                    .and_then(|r| r.pointer("/details/diff"))
                    .and_then(Value::as_str)
                && let Some((old_text, new_text)) = parse_unified_diff_pair(raw_diff)
            {
                let path = args
                    .get("path")
                    .or_else(|| args.get("file_path"))
                    .and_then(Value::as_str)
                    .unwrap_or("file")
                    .to_string();
                diffs.push(AgentInlineDiff {
                    path,
                    old_text,
                    new_text,
                });
            }
            let diff = if diffs.is_empty() {
                None
            } else {
                Some(diffs.remove(0))
            };
            let file_path = diff.as_ref().map(|d| d.path.clone()).or_else(|| {
                args.get("path")
                    .or_else(|| args.get("file_path"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
            let intent = summarize_tool_input_label(&name, &args);
            let language = (name.eq_ignore_ascii_case("bash")).then(|| "bash".to_string());
            let duration_ms = val.get("durationMs").and_then(Value::as_u64);

            st.upsert_tool(AgentToolCall {
                call_id,
                name: name.clone(),
                mcp_server,
                mcp_tool,
                category,
                title: name,
                intent,
                status,
                input_json,
                output_text,
                terminal_output: String::new(),
                exit_code: if kind == "tool_execution_end" && is_err {
                    Some(1)
                } else {
                    None
                },
                language,
                file_path,
                diff,
                extra_diffs: diffs,
                sources: Vec::new(),
                match_count: None,
                started_ms: now_unix_ms(),
                duration_ms,
                expanded: false,
            });
        }
        "queue_update" => {
            let mut queued = Vec::new();
            if let Some(arr) = val.get("steering").and_then(Value::as_array) {
                for s in arr.iter().filter_map(Value::as_str) {
                    let clean = crate::agent::sanitize_user_message_for_display(s).into_owned();
                    let wire = (clean != s).then(|| s.to_string());
                    queued.push(AgentQueuedMessage {
                        id: Uuid::new_v4().to_string(),
                        text: clean,
                        wire_text: wire,
                        images: Vec::new(),
                        is_steering: true,
                    });
                }
            }
            if let Some(arr) = val.get("followUp").and_then(Value::as_array) {
                for s in arr.iter().filter_map(Value::as_str) {
                    let clean = crate::agent::sanitize_user_message_for_display(s).into_owned();
                    let wire = (clean != s).then(|| s.to_string());
                    queued.push(AgentQueuedMessage {
                        id: Uuid::new_v4().to_string(),
                        text: clean,
                        wire_text: wire,
                        images: Vec::new(),
                        is_steering: false,
                    });
                }
            }
            st.queued_messages = queued;
            st.bump();
        }
        "session_info_changed" => {
            st.session_title = val
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            st.bump();
        }
        "thinking_level_changed" => {
            if let Some(lvl) = val.get("level").and_then(Value::as_str)
                && let Some(opt) = st
                    .config_options
                    .iter_mut()
                    .find(|c| c.id == "thought_level")
            {
                opt.current_value = lvl.to_string();
                st.bump();
            }
        }
        "compaction_start" => {
            st.compaction = Some(AgentCompactionStatus {
                active: true,
                reason: val
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("threshold")
                    .to_string(),
                action: "compact".into(),
                tokens_before: None,
                tokens_after: None,
                error: None,
            });
            st.bump();
        }
        "compaction_end" => {
            let before = val
                .pointer("/result/tokensBefore")
                .and_then(Value::as_u64);
            let after = val
                .pointer("/result/estimatedTokensAfter")
                .and_then(Value::as_u64);
            let err = val
                .get("errorMessage")
                .and_then(Value::as_str)
                .map(str::to_string);
            st.compaction = Some(AgentCompactionStatus {
                active: false,
                reason: "done".into(),
                action: "compact".into(),
                tokens_before: before,
                tokens_after: after,
                error: err.clone(),
            });
            st.items.push(AgentTranscriptItem::Compaction {
                id: Uuid::new_v4().to_string(),
                tokens_before: before,
                tokens_after: after,
                error: err,
            });
            st.bump();
        }
        "auto_retry_start" => {
            st.retry = Some(AgentRetryStatus {
                active: true,
                attempt: val.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                max_attempts: val.get("maxAttempts").and_then(Value::as_u64).unwrap_or(3) as u32,
                delay_ms: val.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
                error: val
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
            st.bump();
        }
        "auto_retry_end" => {
            if val.get("success").and_then(Value::as_bool).unwrap_or(true) {
                st.retry = None;
            } else {
                st.retry = Some(AgentRetryStatus {
                    active: false,
                    attempt: val.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                    max_attempts: val.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                    delay_ms: 0,
                    error: val
                        .get("finalError")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
            st.bump();
        }
        "agent_settled" => {
            for item in &mut st.items {
                if let AgentTranscriptItem::Tool(tc) = item
                    && tc.status == AgentToolStatus::Running
                {
                    tc.status = AgentToolStatus::Completed;
                }
            }
            st.status = AgentRunStatus::Idle;
            st.usage.turn_started_ms = None;
            st.retry = None;
            let aborted = val
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !aborted {
                st.pending_alert = Some(AgentPendingAlert {
                    title: "Pi finished".into(),
                    body: last_assistant_preview(st),
                    needs_input: false,
                });
            }
            effect.request_stats = true;
            effect.turn_settled = true;
            st.bump();
        }
        "extension_ui_request" => {
            let req_id = val
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let method = val.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "confirm" => {
                    let prompt_id = Uuid::new_v4().to_string();
                    let title = val
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Confirm")
                        .to_string();
                    let message = val
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    pending_ui.insert(
                        prompt_id.clone(),
                        PiPendingUi {
                            request_id: req_id.clone(),
                            kind: PiUiKind::Confirm,
                        },
                    );
                    st.items
                        .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                            id: prompt_id,
                            rpc_id: Some(Value::String(req_id)),
                            tool_name: "Pi".into(),
                            summary: title.clone(),
                            detail: message,
                            options: vec![
                                AgentPermissionOption {
                                    option_id: "allow".into(),
                                    name: "Confirm".into(),
                                    kind: "allow_once".into(),
                                },
                                AgentPermissionOption {
                                    option_id: "deny".into(),
                                    name: "Cancel".into(),
                                    kind: "reject_once".into(),
                                },
                            ],
                            resolved: None,
                        }));
                    st.status = AgentRunStatus::WaitingApproval;
                    st.pending_alert = Some(AgentPendingAlert {
                        title: "Pi needs approval".into(),
                        body: title,
                        needs_input: true,
                    });
                    st.bump();
                }
                "select" => {
                    let prompt_id = Uuid::new_v4().to_string();
                    let title = val
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Select an option")
                        .to_string();
                    let options: Vec<AgentPermissionOption> = val
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(|o| AgentPermissionOption {
                                    option_id: o.to_string(),
                                    name: o.to_string(),
                                    kind: "allow_once".into(),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    pending_ui.insert(
                        prompt_id.clone(),
                        PiPendingUi {
                            request_id: req_id.clone(),
                            kind: PiUiKind::Select,
                        },
                    );
                    st.items
                        .push(AgentTranscriptItem::Permission(AgentPermissionPrompt {
                            id: prompt_id,
                            rpc_id: Some(Value::String(req_id)),
                            tool_name: "Pi".into(),
                            summary: title.clone(),
                            detail: None,
                            options,
                            resolved: None,
                        }));
                    st.status = AgentRunStatus::WaitingApproval;
                    st.pending_alert = Some(AgentPendingAlert {
                        title: "Pi needs your choice".into(),
                        body: title,
                        needs_input: true,
                    });
                    st.bump();
                }
                "input" | "editor" => {
                    let prompt_id = Uuid::new_v4().to_string();
                    let title = val
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("Pi needs input")
                        .to_string();
                    let default_val = val
                        .get("prefill")
                        .or_else(|| val.get("placeholder"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    pending_ui.insert(
                        prompt_id.clone(),
                        PiPendingUi {
                            request_id: req_id.clone(),
                            kind: PiUiKind::Input,
                        },
                    );
                    st.items
                        .push(AgentTranscriptItem::Elicitation(AgentElicitationPrompt {
                            id: prompt_id,
                            rpc_id: Some(Value::String(req_id)),
                            message: title.clone(),
                            fields: vec![AgentElicitationField {
                                key: "value".into(),
                                title: title.clone(),
                                description: None,
                                kind: AgentElicitationFieldKind::Text,
                                options: Vec::new(),
                                required: true,
                                default_values: default_val.into_iter().collect(),
                                allow_other: false,
                            }],
                            resolved: None,
                            plan_review: None,
                        }));
                    st.status = AgentRunStatus::WaitingApproval;
                    st.pending_alert = Some(AgentPendingAlert {
                        title: "Pi has a question".into(),
                        body: title,
                        needs_input: true,
                    });
                    st.bump();
                }
                "notify" => {
                    if let Some(msg) = val.get("message").and_then(Value::as_str) {
                        let is_err = val.get("notifyType").and_then(Value::as_str) == Some("error");
                        st.items.push(AgentTranscriptItem::Notice {
                            id: Uuid::new_v4().to_string(),
                            text: msg.to_string(),
                            is_error: is_err,
                        });
                        st.bump();
                    }
                }
                "setTitle" => {
                    if let Some(t) = val
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        st.session_title = Some(t.to_string());
                        st.bump();
                    }
                }
                _ => {}
            }
        }
        "extension_error" => {
            if let Some(err) = val.get("error").and_then(Value::as_str) {
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: format!("Pi extension error: {err}"),
                    is_error: true,
                });
                st.bump();
            }
        }
        _ => {}
    }
    effect
}

fn format_pi_model_selector(m: &Value) -> String {
    let provider = m.get("provider").and_then(Value::as_str).unwrap_or("");
    let id = m.get("id").and_then(Value::as_str).unwrap_or("");
    if provider.is_empty() {
        id.to_string()
    } else if id.is_empty() {
        String::new()
    } else {
        format!("{provider}/{id}")
    }
}

fn apply_pi_usage(st: &mut AgentTranscriptState, u: &Value) {
    let inp = u.get("input").and_then(Value::as_u64).unwrap_or(0);
    let out = u.get("output").and_then(Value::as_u64).unwrap_or(0);
    let cr = u.get("cacheRead").and_then(Value::as_u64).unwrap_or(0);
    let cw = u.get("cacheWrite").and_then(Value::as_u64).unwrap_or(0);
    let total = u
        .get("totalTokens")
        .and_then(Value::as_u64)
        .unwrap_or(inp + out + cr + cw);
    let step_ctx = (inp + cr + cw + out).max(total);
    if step_ctx > 0 {
        st.usage.context_tokens = step_ctx;
    }
    if let Some(cost) = u.pointer("/cost/total").and_then(Value::as_f64)
        && cost > 0.0
    {
        st.usage.cost_usd = st.usage.cost_usd.max(cost);
    }
}

fn extract_pi_tool_text(result: Option<&Value>) -> String {
    let Some(res) = result else {
        return String::new();
    };
    if let Some(arr) = res.get("content").and_then(Value::as_array) {
        let texts: Vec<&str> = arr
            .iter()
            .filter_map(|c| c.get("text").and_then(Value::as_str))
            .collect();
        if !texts.is_empty() {
            return texts.join("\n");
        }
    }
    if let Some(s) = res.as_str() {
        return s.to_string();
    }
    String::new()
}

fn replay_pi_history_message(st: &mut AgentTranscriptState, msg: &Value) {
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
    match role {
        "user" | "custom" => {
            if role == "custom" {
                let display = msg.get("display").and_then(Value::as_bool).unwrap_or(false);
                if !display {
                    return;
                }
            }
            let raw_text = if let Some(s) = msg.get("content").and_then(Value::as_str) {
                s.to_string()
            } else if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                arr.iter()
                    .filter_map(|c| c.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                String::new()
            };
            let text = crate::agent::sanitize_user_message_for_display(&raw_text).into_owned();
            if !text.trim().is_empty() {
                st.items.push(AgentTranscriptItem::User {
                    id: Uuid::new_v4().to_string(),
                    text,
                    images: Vec::new(),
                    timestamp_ms: msg
                        .get("timestamp")
                        .and_then(Value::as_u64)
                        .unwrap_or_else(now_unix_ms),
                });
            }
        }
        "assistant" => {
            if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                for block in arr {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "thinking" => {
                            if let Some(t) = block.get("thinking").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                st.append_thinking(t);
                            }
                        }
                        "text" => {
                            if let Some(t) = block.get("text").and_then(Value::as_str)
                                && !t.is_empty()
                            {
                                st.append_assistant_text(t);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}
