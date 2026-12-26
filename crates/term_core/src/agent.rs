use crate::settings::CustomMcpServer;
use crate::terminal::now_unix_ms;
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::thread;
use uuid::Uuid;

// ── MCP Server Discovery & Encoding ──────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpConfigScope {
    Project,
    User,
    Custom,
}

impl McpConfigScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::User => "User",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransport {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
    Sse { url: String },
}

impl McpTransport {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
            Self::Sse { .. } => "sse",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Stdio { command, args } => {
                if args.is_empty() {
                    command.clone()
                } else {
                    format!("{command} {}", args.join(" "))
                }
            }
            Self::Http { url } | Self::Sse { url } => url.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub name: String,
    pub source: String,
    pub scope: McpConfigScope,
    pub transport: McpTransport,
    pub enabled: bool,
}

/// Discovers MCP servers from project configs, OMP/Claude/Antigravity user configs,
/// and user-defined custom servers in TermEmu settings.
pub fn discover_mcp_servers(
    project_root: Option<&Path>,
    custom: &[CustomMcpServer],
    disabled: &[String],
) -> Vec<McpServerEntry> {
    let disabled_set: HashSet<String> = disabled
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let mut candidates: Vec<(PathBuf, String, McpConfigScope)> = Vec::new();

    if let Some(root) = project_root {
        candidates.push((
            root.join(".mcp.json"),
            ".mcp.json".to_string(),
            McpConfigScope::Project,
        ));
        candidates.push((
            root.join(".omp").join("mcp.json"),
            ".omp/mcp.json".to_string(),
            McpConfigScope::Project,
        ));
    }

    if let Some(home) = dirs::home_dir() {
        candidates.push((
            home.join(".omp").join("agent").join("mcp.json"),
            "~/.omp/agent/mcp.json".to_string(),
            McpConfigScope::User,
        ));
        candidates.push((
            home.join(".claude.json"),
            "~/.claude.json".to_string(),
            McpConfigScope::User,
        ));
        candidates.push((
            home.join(".config")
                .join("claude")
                .join("claude_desktop_config.json"),
            "~/.config/claude/claude_desktop_config.json".to_string(),
            McpConfigScope::User,
        ));
        candidates.push((
            home.join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
            "~/Library/Application Support/Claude/claude_desktop_config.json".to_string(),
            McpConfigScope::User,
        ));
        candidates.push((
            home.join(".gemini")
                .join("antigravity")
                .join("mcp_config.json"),
            "~/.gemini/antigravity/mcp_config.json".to_string(),
            McpConfigScope::User,
        ));
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut results = Vec::new();

    // Custom entries first so user edits take precedence over discovered entries of the same name.
    for entry in custom {
        let name = entry.name.trim();
        if name.is_empty() {
            continue;
        }
        let transport = match entry.transport.to_ascii_lowercase().as_str() {
            "http" => {
                if entry.url.trim().is_empty() {
                    continue;
                }
                McpTransport::Http {
                    url: entry.url.trim().to_string(),
                }
            }
            "sse" => {
                if entry.url.trim().is_empty() {
                    continue;
                }
                McpTransport::Sse {
                    url: entry.url.trim().to_string(),
                }
            }
            _ => {
                if entry.command.trim().is_empty() {
                    continue;
                }
                McpTransport::Stdio {
                    command: entry.command.trim().to_string(),
                    args: entry.args.clone(),
                }
            }
        };
        let key = name.to_ascii_lowercase();
        if seen.insert(key.clone()) {
            results.push(McpServerEntry {
                name: name.to_string(),
                source: "TermEmu settings".to_string(),
                scope: McpConfigScope::Custom,
                transport,
                enabled: entry.enabled && !disabled_set.contains(&key),
            });
        }
    }

    for (path, source, scope) in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for mut entry in parse_mcp_config_json(&raw, &source, scope) {
            let key = entry.name.to_ascii_lowercase();
            if seen.insert(key.clone()) {
                if disabled_set.contains(&key) {
                    entry.enabled = false;
                }
                results.push(entry);
            }
        }
    }

    results.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    results
}

pub fn parse_mcp_config_json(
    raw: &str,
    source: &str,
    scope: McpConfigScope,
) -> Vec<McpServerEntry> {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(map) = root
        .get("mcpServers")
        .or_else(|| root.get("mcp_servers"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, cfg) in map {
        let Some(obj) = cfg.as_object() else {
            continue;
        };
        let disabled = obj
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let enabled = !disabled
            && obj
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);

        let kind = obj
            .get("type")
            .or_else(|| obj.get("transport"))
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase);

        let transport = if let Some(url) = obj
            .get("url")
            .or_else(|| obj.get("serverUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if kind.as_deref() == Some("sse") {
                McpTransport::Sse {
                    url: url.to_string(),
                }
            } else {
                McpTransport::Http {
                    url: url.to_string(),
                }
            }
        } else if let Some(cmd) = obj
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let args = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            McpTransport::Stdio {
                command: cmd.to_string(),
                args,
            }
        } else {
            continue;
        };

        out.push(McpServerEntry {
            name: name.clone(),
            source: source.to_string(),
            scope,
            transport,
            enabled,
        });
    }
    out
}

/// Serializes enabled `McpServerEntry` items into the ACP 1.0 `session/new` `mcpServers` schema.
pub fn encode_acp_mcp_servers(servers: &[McpServerEntry]) -> Vec<Value> {
    servers
        .iter()
        .filter(|s| s.enabled)
        .map(|s| match &s.transport {
            McpTransport::Stdio { command, args } => json!({
                "name": s.name,
                "command": command,
                "args": args,
                "env": []
            }),
            McpTransport::Http { url } => json!({
                "type": "http",
                "name": s.name,
                "url": url,
                "headers": []
            }),
            McpTransport::Sse { url } => json!({
                "type": "sse",
                "name": s.name,
                "url": url,
                "headers": []
            }),
        })
        .collect()
}

// ── OMP Binary Resolution & CLI Command Builder ──────────────────────────────

pub fn resolve_omp_binary(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = override_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("omp");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut fallback_dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        fallback_dirs.push(
            home.join("Library")
                .join("Application Support")
                .join("Tern")
                .join("omp")
                .join("bin"),
        );
        fallback_dirs.push(home.join(".omp").join("bin"));
        fallback_dirs.push(home.join(".local").join("bin"));
        fallback_dirs.push(home.join(".bun").join("bin"));
    }
    fallback_dirs.push(PathBuf::from("/opt/homebrew/bin"));
    fallback_dirs.push(PathBuf::from("/usr/local/bin"));

    for dir in fallback_dirs {
        let candidate = dir.join("omp");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Builds a shell-safe interactive CLI command to launch `omp` in a Terminal pane,
/// optionally resuming an ACP session ID for seamless ACP ⇄ CLI handoff.
pub fn build_omp_cli_command(omp_binary: Option<&Path>, session_id: Option<&str>) -> String {
    let bin = omp_binary
        .map(|p| shell_quote(&p.to_string_lossy()))
        .unwrap_or_else(|| "omp".to_string());
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        format!("{bin} --resume {}", shell_quote(sid))
    } else {
        bin
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '@'))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

// ── ACP Transcript & Session State ───────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentRunStatus {
    Connecting,
    Idle,
    Streaming,
    WaitingApproval,
    Error(String),
}

impl AgentRunStatus {
    pub fn label(&self) -> &str {
        match self {
            Self::Connecting => "Connecting",
            Self::Idle => "Ready",
            Self::Streaming => "Thinking",
            Self::WaitingApproval => "Needs approval",
            Self::Error(_) => "Error",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Connecting | Self::Streaming)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfigChoice {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfigOption {
    pub id: String,
    pub name: String,
    pub category: String,
    pub current_value: String,
    pub options: Vec<AgentConfigChoice>,
}

impl AgentConfigOption {
    pub fn current_label(&self) -> &str {
        self.options
            .iter()
            .find(|o| o.value == self.current_value)
            .map(|o| o.name.as_str())
            .unwrap_or(self.current_value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPlanEntry {
    pub id: String,
    pub content: String,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentToolCategory {
    Read,
    Edit,
    Shell,
    Search,
    Mcp,
    Subagent,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentToolStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentInlineDiff {
    pub path: String,
    pub old_text: String,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolCall {
    pub call_id: String,
    pub name: String,
    pub mcp_server: Option<String>,
    pub category: AgentToolCategory,
    pub title: String,
    pub status: AgentToolStatus,
    pub input_json: String,
    pub output_text: String,
    pub file_path: Option<String>,
    pub diff: Option<AgentInlineDiff>,
    pub duration_ms: Option<u64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPermissionPrompt {
    pub id: String,
    pub rpc_id: Option<Value>,
    pub tool_name: String,
    pub summary: String,
    pub detail: Option<String>,
    pub options: Vec<AgentPermissionOption>,
    pub resolved: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTranscriptItem {
    User {
        id: String,
        text: String,
        timestamp_ms: u64,
    },
    Thinking {
        id: String,
        text: String,
        collapsed: bool,
    },
    Assistant {
        id: String,
        text: String,
    },
    Tool(AgentToolCall),
    Permission(AgentPermissionPrompt),
    Notice {
        id: String,
        text: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPendingAlert {
    pub title: String,
    pub body: String,
    pub needs_input: bool,
}

#[derive(Debug, Clone)]
pub struct AgentTranscriptState {
    pub status: AgentRunStatus,
    pub agent_version: Option<String>,
    pub session_id: Option<String>,
    pub cwd: PathBuf,
    pub config_options: Vec<AgentConfigOption>,
    pub plan: Vec<AgentPlanEntry>,
    pub items: Vec<AgentTranscriptItem>,
    pub active_mcp_servers: Vec<McpServerEntry>,
    pub revision: u64,
    pub pending_alert: Option<AgentPendingAlert>,
}

impl AgentTranscriptState {
    pub fn new(cwd: PathBuf, mcp_servers: Vec<McpServerEntry>) -> Self {
        Self {
            status: AgentRunStatus::Connecting,
            agent_version: None,
            session_id: None,
            cwd,
            config_options: Vec::new(),
            plan: Vec::new(),
            items: Vec::new(),
            active_mcp_servers: mcp_servers,
            revision: 0,
            pending_alert: None,
        }
    }

    pub fn config_option(&self, id: &str) -> Option<&AgentConfigOption> {
        self.config_options
            .iter()
            .find(|c| c.id == id || c.category == id)
    }

    pub fn enabled_mcp_count(&self) -> usize {
        self.active_mcp_servers.iter().filter(|s| s.enabled).count()
    }

    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn append_thinking(&mut self, delta: &str) {
        if let Some(AgentTranscriptItem::Thinking { text, .. }) = self.items.last_mut() {
            text.push_str(delta);
        } else {
            self.items.push(AgentTranscriptItem::Thinking {
                id: Uuid::new_v4().to_string(),
                text: delta.to_string(),
                collapsed: true,
            });
        }
        self.bump();
    }

    fn append_assistant_text(&mut self, delta: &str) {
        if let Some(AgentTranscriptItem::Assistant { text, .. }) = self.items.last_mut() {
            text.push_str(delta);
        } else {
            self.items.push(AgentTranscriptItem::Assistant {
                id: Uuid::new_v4().to_string(),
                text: delta.to_string(),
            });
        }
        self.bump();
    }

    fn upsert_tool(&mut self, incoming: AgentToolCall) {
        if let Some(existing) = self.items.iter_mut().rev().find_map(|item| match item {
            AgentTranscriptItem::Tool(tc) if tc.call_id == incoming.call_id => Some(tc),
            _ => None,
        }) {
            if !incoming.title.is_empty() {
                existing.title = incoming.title;
            }
            if !incoming.name.is_empty() && existing.name == "tool" {
                existing.name = incoming.name;
            }
            if incoming.mcp_server.is_some() {
                existing.mcp_server = incoming.mcp_server;
                existing.category = AgentToolCategory::Mcp;
            }
            if !incoming.input_json.is_empty() {
                existing.input_json = incoming.input_json;
            }
            if !incoming.output_text.is_empty() {
                existing.output_text = incoming.output_text;
            }
            if incoming.file_path.is_some() {
                existing.file_path = incoming.file_path;
            }
            if incoming.diff.is_some() {
                existing.diff = incoming.diff;
            }
            if incoming.duration_ms.is_some() {
                existing.duration_ms = incoming.duration_ms;
            }
            existing.status = incoming.status;
        } else {
            self.items.push(AgentTranscriptItem::Tool(incoming));
        }
        self.bump();
    }
}

// ── Live ACP Process Session ─────────────────────────────────────────────────

struct AcpWire {
    stdin: ChildStdin,
    next_id: u64,
    init_req_id: Option<u64>,
    session_req_id: Option<u64>,
    tried_load_session: bool,
    active_prompt_id: Option<u64>,
    pending_prompts: Vec<String>,
    cwd: PathBuf,
    mcp_servers: Vec<McpServerEntry>,
    resume_session_id: Option<String>,
}

impl AcpWire {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send_json(&mut self, value: &Value) -> bool {
        let Ok(mut line) = serde_json::to_string(value) else {
            return false;
        };
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).is_ok() && self.stdin.flush().is_ok()
    }

    fn send_initialize(&mut self) -> bool {
        let id = self.alloc_id();
        self.init_req_id = Some(id);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": { "readTextFile": false, "writeTextFile": false },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "TermEmu",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }))
    }

    fn send_session_new(&mut self) -> bool {
        let id = self.alloc_id();
        self.session_req_id = Some(id);
        self.tried_load_session = false;
        let mcp = encode_acp_mcp_servers(&self.mcp_servers);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/new",
            "params": {
                "cwd": self.cwd.to_string_lossy(),
                "mcpServers": mcp
            }
        }))
    }

    fn send_session_load(&mut self, sid: &str) -> bool {
        let id = self.alloc_id();
        self.session_req_id = Some(id);
        self.tried_load_session = true;
        let mcp = encode_acp_mcp_servers(&self.mcp_servers);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/load",
            "params": {
                "sessionId": sid,
                "cwd": self.cwd.to_string_lossy(),
                "mcpServers": mcp
            }
        }))
    }

    fn send_prompt(&mut self, session_id: &str, text: &str) -> bool {
        let id = self.alloc_id();
        self.active_prompt_id = Some(id);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": [{ "type": "text", "text": text }]
            }
        }))
    }

    fn send_cancel(&mut self, session_id: &str) {
        let _ = self.send_json(&json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": session_id }
        }));
    }

    fn send_set_config(&mut self, session_id: &str, config_id: &str, value: &str) -> bool {
        let id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/set_config_option",
            "params": {
                "sessionId": session_id,
                "configId": config_id,
                "value": value
            }
        }))
    }

    fn send_permission_response(&mut self, rpc_id: Value, option_id: Option<&str>) -> bool {
        let outcome = if let Some(opt) = option_id {
            json!({ "outcome": "selected", "optionId": opt })
        } else {
            json!({ "outcome": "cancelled" })
        };
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": { "outcome": outcome }
        }))
    }
}

pub struct AcpAgentSession {
    state: Arc<Mutex<AgentTranscriptState>>,
    wire: Arc<Mutex<Option<AcpWire>>>,
    child: Mutex<Option<Child>>,
}

impl AcpAgentSession {
    pub fn start(
        cwd: PathBuf,
        resume_session_id: Option<String>,
        omp_override: Option<&str>,
        mcp_servers: Vec<McpServerEntry>,
        env_extra: Vec<(String, String)>,
    ) -> Result<Self> {
        let Some(omp_bin) = resolve_omp_binary(omp_override) else {
            bail!(
                "Could not locate `omp` binary. Install OMP or configure its path in Settings → Agent."
            );
        };

        let mut cmd = Command::new(&omp_bin);
        cmd.args(["--mode", "acp", "--cwd"])
            .arg(&cwd)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env_extra {
            cmd.env(k, v);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn {}", omp_bin.display()))?;
        let stdin = child.stdin.take().context("omp ACP stdin unavailable")?;
        let stdout = child.stdout.take().context("omp ACP stdout unavailable")?;
        let stderr = child.stderr.take();

        let state = Arc::new(Mutex::new(AgentTranscriptState::new(
            cwd.clone(),
            mcp_servers.clone(),
        )));

        let mut wire_inner = AcpWire {
            stdin,
            next_id: 1,
            init_req_id: None,
            session_req_id: None,
            tried_load_session: false,
            active_prompt_id: None,
            pending_prompts: Vec::new(),
            cwd,
            mcp_servers,
            resume_session_id,
        };
        if !wire_inner.send_initialize() {
            let _ = child.kill();
            bail!("Failed to send ACP initialize handshake to omp");
        }

        let wire = Arc::new(Mutex::new(Some(wire_inner)));

        // Drain stderr so the subprocess never blocks on a full stderr pipe.
        if let Some(err_stream) = stderr {
            let state_err = Arc::clone(&state);
            thread::spawn(move || {
                let reader = BufReader::new(err_stream);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && trimmed.to_ascii_lowercase().contains("fatal") {
                        let mut st = state_err.lock();
                        st.items.push(AgentTranscriptItem::Notice {
                            id: Uuid::new_v4().to_string(),
                            text: trimmed.to_string(),
                            is_error: true,
                        });
                        st.bump();
                    }
                }
            });
        }

        // Background ACP JSON-RPC stdout reader.
        let state_bg = Arc::clone(&state);
        let wire_bg = Arc::clone(&wire);
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                process_acp_line(&line, &state_bg, &wire_bg);
            }
            let mut st = state_bg.lock();
            if !matches!(st.status, AgentRunStatus::Error(_)) {
                st.status = AgentRunStatus::Error("OMP ACP session disconnected".to_string());
                st.bump();
            }
        });

        Ok(Self {
            state,
            wire,
            child: Mutex::new(Some(child)),
        })
    }

    pub fn snapshot(&self) -> AgentTranscriptState {
        self.state.lock().clone()
    }

    pub fn revision(&self) -> u64 {
        self.state.lock().revision
    }

    pub fn session_id(&self) -> Option<String> {
        self.state.lock().session_id.clone()
    }

    pub fn take_pending_alert(&self) -> Option<AgentPendingAlert> {
        self.state.lock().pending_alert.take()
    }

    pub fn send_prompt(&self, raw_text: &str) {
        let text = raw_text.trim();
        if text.is_empty() {
            return;
        }
        let session_id = {
            let mut st = self.state.lock();
            st.items.push(AgentTranscriptItem::User {
                id: Uuid::new_v4().to_string(),
                text: text.to_string(),
                timestamp_ms: now_unix_ms(),
            });
            st.status = AgentRunStatus::Streaming;
            st.bump();
            st.session_id.clone()
        };

        let mut wire_guard = self.wire.lock();
        if let Some(wire) = wire_guard.as_mut() {
            if let Some(sid) = session_id {
                if !wire.send_prompt(&sid, text) {
                    let mut st = self.state.lock();
                    st.status = AgentRunStatus::Error("Failed to write prompt to omp ACP".into());
                    st.bump();
                }
            } else {
                wire.pending_prompts.push(text.to_string());
            }
        }
    }

    pub fn cancel_turn(&self) {
        let sid = self.state.lock().session_id.clone();
        if let Some(sid) = sid {
            let mut wire_guard = self.wire.lock();
            if let Some(wire) = wire_guard.as_mut() {
                wire.send_cancel(&sid);
            }
        }
        let mut st = self.state.lock();
        if matches!(st.status, AgentRunStatus::Streaming) {
            st.status = AgentRunStatus::Idle;
            st.bump();
        }
    }

    pub fn set_config_option(&self, config_id: &str, value: &str) {
        let sid = {
            let mut st = self.state.lock();
            if let Some(opt) = st
                .config_options
                .iter_mut()
                .find(|c| c.id == config_id || c.category == config_id)
            {
                opt.current_value = value.to_string();
                st.bump();
            }
            st.session_id.clone()
        };
        if let Some(sid) = sid {
            let mut wire_guard = self.wire.lock();
            if let Some(wire) = wire_guard.as_mut() {
                let _ = wire.send_set_config(&sid, config_id, value);
            }
        }
    }

    pub fn respond_permission(&self, prompt_id: &str, option_id: Option<&str>, label: &str) {
        let rpc_id = {
            let mut st = self.state.lock();
            let mut found_rpc = None;
            for item in &mut st.items {
                if let AgentTranscriptItem::Permission(p) = item
                    && p.id == prompt_id
                    && p.resolved.is_none()
                {
                    p.resolved = Some(label.to_string());
                    found_rpc = p.rpc_id.clone();
                    break;
                }
            }
            if matches!(st.status, AgentRunStatus::WaitingApproval) {
                st.status = AgentRunStatus::Streaming;
            }
            st.bump();
            found_rpc
        };

        if let Some(rpc_id) = rpc_id {
            let mut wire_guard = self.wire.lock();
            if let Some(wire) = wire_guard.as_mut() {
                let _ = wire.send_permission_response(rpc_id, option_id);
            }
        }
    }

    /// Starts a fresh ACP session on the live `omp` process with an updated MCP server set.
    pub fn reset_with_mcp_servers(&self, mcp_servers: Vec<McpServerEntry>) {
        {
            let mut st = self.state.lock();
            st.items.clear();
            st.plan.clear();
            st.session_id = None;
            st.active_mcp_servers = mcp_servers.clone();
            st.status = AgentRunStatus::Connecting;
            st.bump();
        }
        let mut wire_guard = self.wire.lock();
        if let Some(wire) = wire_guard.as_mut() {
            wire.mcp_servers = mcp_servers;
            wire.resume_session_id = None;
            wire.active_prompt_id = None;
            let _ = wire.send_session_new();
        }
    }

    pub fn toggle_item_expanded(&self, item_id: &str) {
        let mut st = self.state.lock();
        for item in &mut st.items {
            match item {
                AgentTranscriptItem::Thinking { id, collapsed, .. } if id == item_id => {
                    *collapsed = !*collapsed;
                    st.bump();
                    return;
                }
                AgentTranscriptItem::Tool(tc) if tc.call_id == item_id => {
                    tc.expanded = !tc.expanded;
                    st.bump();
                    return;
                }
                _ => {}
            }
        }
    }
}

impl Drop for AcpAgentSession {
    fn drop(&mut self) {
        *self.wire.lock() = None;
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ── ACP JSON-RPC Line Processor ──────────────────────────────────────────────

fn process_acp_line(
    raw_line: &str,
    state_lock: &Arc<Mutex<AgentTranscriptState>>,
    wire_lock: &Arc<Mutex<Option<AcpWire>>>,
) {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
        return;
    };

    // 1. Incoming notifications & server->client requests (`method` present).
    if let Some(method) = json.get("method").and_then(Value::as_str) {
        let params = json.get("params").unwrap_or(&Value::Null);
        let mut st = state_lock.lock();
        apply_acp_method(&mut st, method, params, json.get("id"));
        return;
    }

    // 2. Responses to client->server requests (`id` present).
    let Some(resp_id) = json.get("id").and_then(Value::as_u64) else {
        return;
    };

    let mut wire_guard = wire_lock.lock();
    let Some(wire) = wire_guard.as_mut() else {
        return;
    };

    if wire.init_req_id == Some(resp_id) {
        wire.init_req_id = None;
        if let Some(err) = json.get("error") {
            let mut st = state_lock.lock();
            st.status = AgentRunStatus::Error(extract_rpc_error(err));
            st.bump();
            return;
        }
        if let Some(ver) = json
            .pointer("/result/agentInfo/version")
            .and_then(Value::as_str)
        {
            let mut st = state_lock.lock();
            st.agent_version = Some(ver.to_string());
            st.bump();
        }
        if let Some(resume_sid) = wire.resume_session_id.clone() {
            let _ = wire.send_session_load(&resume_sid);
        } else {
            let _ = wire.send_session_new();
        }
        return;
    }

    if wire.session_req_id == Some(resp_id) {
        wire.session_req_id = None;
        if let Some(err) = json.get("error") {
            if wire.tried_load_session {
                // Fall back cleanly to a fresh session if resume ID no longer exists.
                let _ = wire.send_session_new();
            } else {
                let mut st = state_lock.lock();
                st.status = AgentRunStatus::Error(extract_rpc_error(err));
                st.bump();
            }
            return;
        }
        let result = json.get("result").unwrap_or(&Value::Null);
        let sid = result
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| wire.resume_session_id.clone());
        let parsed_opts = parse_config_options(result.get("configOptions"));

        let queued = std::mem::take(&mut wire.pending_prompts);
        {
            let mut st = state_lock.lock();
            if let Some(s) = sid.clone() {
                st.session_id = Some(s);
            }
            if !parsed_opts.is_empty() {
                st.config_options = parsed_opts;
            }
            st.status = if queued.is_empty() {
                AgentRunStatus::Idle
            } else {
                AgentRunStatus::Streaming
            };
            st.bump();
        }
        if let Some(sid) = sid {
            for prompt in queued {
                let _ = wire.send_prompt(&sid, &prompt);
            }
        }
        return;
    }

    if wire.active_prompt_id == Some(resp_id) {
        wire.active_prompt_id = None;
        let mut st = state_lock.lock();
        for item in &mut st.items {
            if let AgentTranscriptItem::Tool(tc) = item
                && tc.status == AgentToolStatus::Running
            {
                tc.status = AgentToolStatus::Completed;
            }
        }
        if let Some(err) = json.get("error") {
            let msg = extract_rpc_error(err);
            st.items.push(AgentTranscriptItem::Notice {
                id: Uuid::new_v4().to_string(),
                text: msg.clone(),
                is_error: true,
            });
            st.status = AgentRunStatus::Idle;
            st.pending_alert = Some(AgentPendingAlert {
                title: "OMP Agent error".to_string(),
                body: msg,
                needs_input: false,
            });
        } else {
            st.status = AgentRunStatus::Idle;
            let preview = st
                .items
                .iter()
                .rev()
                .find_map(|item| match item {
                    AgentTranscriptItem::Assistant { text, .. } if !text.trim().is_empty() => {
                        Some(text.trim().lines().next().unwrap_or("").chars().take(120).collect())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "Response ready".to_string());
            st.pending_alert = Some(AgentPendingAlert {
                title: "OMP finished".to_string(),
                body: preview,
                needs_input: false,
            });
        }
        st.bump();
        return;
    }

    // Response to `session/set_config_option` may include updated `configOptions`.
    if let Some(opts_val) = json.pointer("/result/configOptions") {
        let parsed = parse_config_options(Some(opts_val));
        if !parsed.is_empty() {
            let mut st = state_lock.lock();
            st.config_options = parsed;
            st.bump();
        }
    }
}

pub fn apply_acp_method(
    st: &mut AgentTranscriptState,
    method: &str,
    params: &Value,
    rpc_id: Option<&Value>,
) {
    match method {
        "session/request_permission" => {
            let tc = params
                .get("toolCall")
                .or_else(|| params.get("tool_call"))
                .unwrap_or(params);
            let tool_name = tc
                .get("toolName")
                .or_else(|| tc.get("name"))
                .or_else(|| tc.get("kind"))
                .or_else(|| tc.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let summary = tc
                .get("title")
                .or_else(|| tc.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or(&tool_name)
                .to_string();
            let detail = tc
                .get("rawInput")
                .or_else(|| tc.get("input"))
                .map(|v| {
                    if let Some(s) = v.as_str() {
                        s.to_string()
                    } else {
                        serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
                    }
                })
                .filter(|s| !s.trim().is_empty());
            let options: Vec<AgentPermissionOption> = params
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|o| {
                            let option_id = o
                                .get("optionId")
                                .or_else(|| o.get("id"))
                                .and_then(Value::as_str)?
                                .to_string();
                            let name = o
                                .get("name")
                                .or_else(|| o.get("label"))
                                .and_then(Value::as_str)
                                .unwrap_or(&option_id)
                                .to_string();
                            let kind = o
                                .get("kind")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            Some(AgentPermissionOption {
                                option_id,
                                name,
                                kind,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            let prompt = AgentPermissionPrompt {
                id: Uuid::new_v4().to_string(),
                rpc_id: rpc_id.cloned(),
                tool_name,
                summary: summary.clone(),
                detail,
                options,
                resolved: None,
            };
            st.items.push(AgentTranscriptItem::Permission(prompt));
            st.status = AgentRunStatus::WaitingApproval;
            st.pending_alert = Some(AgentPendingAlert {
                title: "OMP needs approval".to_string(),
                body: summary,
                needs_input: true,
            });
            st.bump();
        }
        "session/update" => {
            if let Some(sid) = params
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                st.session_id = Some(sid.to_string());
            }
            let Some(update) = params.get("update") else {
                return;
            };
            let kind = update
                .get("sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "agent_thought_chunk" => {
                    if let Some(text) = extract_chunk_text(update) {
                        st.append_thinking(&text);
                    }
                }
                "agent_message_chunk" => {
                    if let Some(text) = extract_chunk_text(update) {
                        st.append_assistant_text(&text);
                    }
                }
                "plan" => {
                    if let Some(entries) = update.get("entries").and_then(Value::as_array) {
                        st.plan = entries
                            .iter()
                            .enumerate()
                            .filter_map(|(i, e)| {
                                let content = e.get("content").and_then(Value::as_str)?.to_string();
                                let id = e
                                    .get("id")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("step-{i}"));
                                let status = e
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .unwrap_or("pending")
                                    .to_string();
                                Some(AgentPlanEntry {
                                    id,
                                    content,
                                    status,
                                })
                            })
                            .collect();
                        st.bump();
                    }
                }
                "config_option_update" => {
                    let parsed = parse_config_options(update.get("configOptions"));
                    if !parsed.is_empty() {
                        st.config_options = parsed;
                        st.bump();
                    }
                }
                "current_mode_update" => {
                    if let Some(mode_id) = update
                        .get("currentModeId")
                        .or_else(|| update.get("modeId"))
                        .and_then(Value::as_str)
                        && let Some(opt) = st
                            .config_options
                            .iter_mut()
                            .find(|c| c.id == "mode" || c.category == "mode")
                    {
                        opt.current_value = mode_id.to_string();
                        st.bump();
                    }
                }
                "tool_call" | "tool_call_update" => {
                    let call_id = update
                        .get("toolCallId")
                        .or_else(|| update.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    let kind_str = update.get("kind").and_then(Value::as_str);
                    let title = update
                        .get("title")
                        .or_else(|| update.get("name"))
                        .or_else(|| update.get("toolName"))
                        .and_then(Value::as_str)
                        .unwrap_or(kind_str.unwrap_or("tool"))
                        .to_string();
                    let raw_name = update
                        .get("toolName")
                        .or_else(|| update.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or(&title)
                        .to_string();

                    let mcp_server = detect_mcp_server_name(&raw_name, &title);
                    let category = if mcp_server.is_some() {
                        AgentToolCategory::Mcp
                    } else {
                        classify_tool_category(kind_str, &raw_name, &title)
                    };

                    let status_str = update
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_ascii_lowercase)
                        .unwrap_or_default();
                    let status = match status_str.as_str() {
                        "completed" | "done" | "ok" => AgentToolStatus::Completed,
                        "failed" | "error" | "cancelled" | "canceled" => AgentToolStatus::Failed,
                        _ if kind == "tool_call" => AgentToolStatus::Running,
                        _ => AgentToolStatus::Running,
                    };

                    let raw_input = update
                        .get("rawInput")
                        .or_else(|| update.get("input"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let input_json = if raw_input.is_null() {
                        String::new()
                    } else if let Some(s) = raw_input.as_str() {
                        s.to_string()
                    } else {
                        serde_json::to_string_pretty(&raw_input).unwrap_or_default()
                    };

                    let diff = extract_inline_diff(update, &raw_input);
                    let file_path = diff
                        .as_ref()
                        .map(|d| d.path.clone())
                        .or_else(|| extract_location_path(update))
                        .or_else(|| {
                            raw_input
                                .get("path")
                                .or_else(|| raw_input.get("file_path"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        });
                    let output_text = extract_tool_output(update);
                    let duration_ms = update.get("durationMs").and_then(Value::as_u64);

                    st.upsert_tool(AgentToolCall {
                        call_id,
                        name: raw_name,
                        mcp_server,
                        category,
                        title,
                        status,
                        input_json,
                        output_text,
                        file_path,
                        diff,
                        duration_ms,
                        expanded: false,
                    });
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn extract_rpc_error(err: &Value) -> String {
    let msg = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("ACP JSON-RPC error");
    if let Some(data) = err.get("data").and_then(Value::as_str)
        && !data.trim().is_empty()
    {
        format!("{msg}: {data}")
    } else {
        msg.to_string()
    }
}

fn extract_chunk_text(update: &Value) -> Option<String> {
    if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
        return (!text.is_empty()).then(|| text.to_string());
    }
    if let Some(text) = update.get("text").and_then(Value::as_str) {
        return (!text.is_empty()).then(|| text.to_string());
    }
    None
}

fn parse_config_options(val: Option<&Value>) -> Vec<AgentConfigOption> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_str)?.to_string();
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let category = item
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let current_value = item
                .get("currentValue")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let options = item
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            let value = o.get("value").and_then(Value::as_str)?.to_string();
                            let name = o
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(&value)
                                .to_string();
                            let description = o
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            Some(AgentConfigChoice {
                                value,
                                name,
                                description,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(AgentConfigOption {
                id,
                name,
                category,
                current_value,
                options,
            })
        })
        .collect()
}

fn detect_mcp_server_name(name: &str, title: &str) -> Option<String> {
    for candidate in [name, title] {
        let lower = candidate.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("mcp__") {
            let server = rest.split("__").next().unwrap_or("").trim();
            if !server.is_empty() {
                return Some(server.to_string());
            }
        }
        if let Some(rest) = lower.strip_prefix("mcp:") {
            let server = rest.split(['/', ':']).next().unwrap_or("").trim();
            if !server.is_empty() {
                return Some(server.to_string());
            }
        }
        if let Some(rest) = lower.strip_prefix("mcp_") {
            let server = rest.split('_').next().unwrap_or("").trim();
            if !server.is_empty() {
                return Some(server.to_string());
            }
        }
    }
    None
}

fn classify_tool_category(kind: Option<&str>, name: &str, title: &str) -> AgentToolCategory {
    let k = kind.unwrap_or("").to_ascii_lowercase();
    let n = format!("{} {}", name.to_ascii_lowercase(), title.to_ascii_lowercase());
    if k.contains("edit") || k.contains("write") || n.contains("edit") || n.contains("write") {
        AgentToolCategory::Edit
    } else if k.contains("read") || n.starts_with("read") {
        AgentToolCategory::Read
    } else if k.contains("execute") || k.contains("bash") || n.contains("bash") || n.contains("shell") {
        AgentToolCategory::Shell
    } else if k.contains("search") || n.contains("grep") || n.contains("glob") || n.contains("find") {
        AgentToolCategory::Search
    } else if k.contains("subagent") || n.contains("task") || n.contains("subagent") {
        AgentToolCategory::Subagent
    } else {
        AgentToolCategory::Other
    }
}

fn extract_inline_diff(update: &Value, raw_input: &Value) -> Option<AgentInlineDiff> {
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        for item in arr {
            if item.get("type").and_then(Value::as_str) == Some("diff") {
                let path = item
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("file")
                    .to_string();
                let old_text = item
                    .get("oldText")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let new_text = item
                    .get("newText")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                return Some(AgentInlineDiff {
                    path,
                    old_text,
                    new_text,
                });
            }
        }
    }
    let old_text = raw_input.get("old_text").or_else(|| raw_input.get("oldText")).and_then(Value::as_str)?;
    let new_text = raw_input.get("new_text").or_else(|| raw_input.get("newText")).and_then(Value::as_str)?;
    let path = raw_input
        .get("path")
        .or_else(|| raw_input.get("file_path"))
        .and_then(Value::as_str)
        .unwrap_or("file")
        .to_string();
    Some(AgentInlineDiff {
        path,
        old_text: old_text.to_string(),
        new_text: new_text.to_string(),
    })
}

fn extract_location_path(update: &Value) -> Option<String> {
    update
        .get("locations")
        .and_then(Value::as_array)?
        .first()?
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn extract_tool_output(update: &Value) -> String {
    if let Some(raw_out) = update.get("rawOutput") {
        if let Some(s) = raw_out.as_str() {
            return s.to_string();
        }
        if !raw_out.is_null() {
            return serde_json::to_string_pretty(raw_out).unwrap_or_default();
        }
    }
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(text) = item
                .pointer("/content/text")
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
            {
                parts.push(text.to_string());
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_encodes_mcp_servers_for_acp() {
        let json = r#"{
            "mcpServers": {
                "filesystem": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "."] },
                "linear": { "type": "http", "url": "https://mcp.linear.app/mcp" },
                "legacy_sse": { "type": "sse", "url": "http://localhost:8787/sse" },
                "muted": { "command": "echo", "disabled": true }
            }
        }"#;
        let entries = parse_mcp_config_json(json, ".mcp.json", McpConfigScope::Project);
        assert_eq!(entries.len(), 4);
        let encoded = encode_acp_mcp_servers(&entries);
        assert_eq!(encoded.len(), 3);
        assert!(encoded.iter().any(|v| v["name"] == "filesystem" && v["command"] == "npx"));
        assert!(encoded.iter().any(|v| v["name"] == "linear" && v["type"] == "http"));
        assert!(encoded.iter().any(|v| v["name"] == "legacy_sse" && v["type"] == "sse"));
    }

    #[test]
    fn applies_acp_streaming_updates_and_mcp_tool_cards() {
        let mut st = AgentTranscriptState::new(PathBuf::from("/tmp"), Vec::new());
        let thought = json!({
            "update": { "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "Inspecting MCP..." } }
        });
        apply_acp_method(&mut st, "session/update", &thought, None);

        let msg = json!({
            "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "Found 2 issues." } }
        });
        apply_acp_method(&mut st, "session/update", &msg, None);

        let mcp_tc = json!({
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-1",
                "toolName": "mcp__github__list_issues",
                "title": "mcp__github__list_issues",
                "status": "in_progress",
                "rawInput": { "repo": "justinhandsman/term-emu" }
            }
        });
        apply_acp_method(&mut st, "session/update", &mcp_tc, None);
        assert_eq!(st.items.len(), 3);
        match &st.items[2] {
            AgentTranscriptItem::Tool(tc) => {
                assert_eq!(tc.category, AgentToolCategory::Mcp);
                assert_eq!(tc.mcp_server.as_deref(), Some("github"));
                assert_eq!(tc.status, AgentToolStatus::Running);
            }
            other => panic!("expected tool card, got {other:?}"),
        }
    }

    #[test]
    fn builds_cli_command_with_optional_resume() {
        assert_eq!(build_omp_cli_command(None, None), "omp");
        assert_eq!(
            build_omp_cli_command(Some(Path::new("/usr/local/bin/omp")), Some("abc-123")),
            "/usr/local/bin/omp --resume abc-123"
        );
    }
}
