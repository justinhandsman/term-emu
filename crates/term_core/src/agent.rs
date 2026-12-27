use crate::settings::CustomMcpServer;
use crate::terminal::now_unix_ms;
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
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

/// Parsed intent when a user types `omp ...` at a normal shell prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpShellLaunch {
    pub initial_prompt: Option<String>,
    pub resume_session_id: Option<String>,
}

/// Detects whether a typed shell command invokes interactive `omp` so TermEmu can
/// open its native ACP + MCP visual frontend when `AgentInterfaceMode::AcpFrontend` is enabled.
/// Utility invocations (`omp --help`, `omp --version`, `omp --mode ...`, `omp agents ...`,
/// pipelines, or chained commands) return `None` and run normally in the shell.
pub fn parse_omp_shell_invocation(raw_line: &str) -> Option<OmpShellLaunch> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty()
        || trimmed.contains(['|', ';', '&', '>', '<', '`', '\n', '\r'])
    {
        return None;
    }

    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    let is_omp = cmd == "omp" || cmd.ends_with("/omp");
    if !is_omp {
        return None;
    }

    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return Some(OmpShellLaunch {
            initial_prompt: None,
            resume_session_id: None,
        });
    }

    let first = rest[0];
    if matches!(
        first,
        "agents" | "auth" | "login" | "logout" | "config" | "update" | "upgrade" | "mcp"
            | "skills" | "sessions" | "help" | "-h" | "--help" | "-v" | "--version" | "-p"
            | "--print"
    ) {
        return None;
    }

    let mut resume_session_id: Option<String> = None;
    let mut prompt_tokens: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let tok = rest[i];
        if tok == "-c" || tok == "--continue" {
            i += 1;
            continue;
        }
        if tok == "-r" || tok == "--resume" || tok == "--session" {
            if let Some(val) = rest.get(i + 1)
                && !val.starts_with('-')
            {
                resume_session_id = Some((*val).to_string());
                i += 2;
                continue;
            }
            return None;
        }
        if let Some(val) = tok
            .strip_prefix("--resume=")
            .or_else(|| tok.strip_prefix("--session="))
        {
            if !val.trim().is_empty() {
                resume_session_id = Some(val.trim().to_string());
            }
            i += 1;
            continue;
        }
        if tok.starts_with('-') {
            return None;
        }
        prompt_tokens.push(tok);
        i += 1;
    }

    let initial_prompt = if prompt_tokens.is_empty() {
        None
    } else {
        let joined = prompt_tokens.join(" ");
        let unquoted = joined
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| joined.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(&joined)
            .trim()
            .to_string();
        (!unquoted.is_empty()).then_some(unquoted)
    };

    Some(OmpShellLaunch {
        initial_prompt,
        resume_session_id,
    })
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

// ── Word-Level Diff Engine ───────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordDiffSpan {
    pub text: String,
    pub changed: bool,
}

fn split_diff_tokens(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        let c = line[start..].chars().next().unwrap();
        let mut end = start + c.len_utf8();
        if c.is_alphanumeric() || c == '_' {
            while end < bytes.len() {
                let nc = line[end..].chars().next().unwrap();
                if nc.is_alphanumeric() || nc == '_' {
                    end += nc.len_utf8();
                } else {
                    break;
                }
            }
        } else if c.is_whitespace() {
            while end < bytes.len() {
                let nc = line[end..].chars().next().unwrap();
                if nc.is_whitespace() {
                    end += nc.len_utf8();
                } else {
                    break;
                }
            }
        }
        tokens.push(&line[start..end]);
        start = end;
    }
    tokens
}

/// Computes inline word-level highlight spans between a removed and an added line.
pub fn compute_word_diff(old_line: &str, new_line: &str) -> (Vec<WordDiffSpan>, Vec<WordDiffSpan>) {
    let old_toks = split_diff_tokens(old_line);
    let new_toks = split_diff_tokens(new_line);

    let mut prefix = 0;
    while prefix < old_toks.len()
        && prefix < new_toks.len()
        && old_toks[prefix] == new_toks[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0;
    while suffix + prefix < old_toks.len()
        && suffix + prefix < new_toks.len()
        && old_toks[old_toks.len() - 1 - suffix] == new_toks[new_toks.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let build = |toks: &[&str]| -> Vec<WordDiffSpan> {
        let mut spans = Vec::new();
        let pre: String = toks[..prefix].concat();
        if !pre.is_empty() {
            spans.push(WordDiffSpan {
                text: pre,
                changed: false,
            });
        }
        let mid_end = toks.len().saturating_sub(suffix);
        if prefix < mid_end {
            let mid: String = toks[prefix..mid_end].concat();
            if !mid.is_empty() {
                spans.push(WordDiffSpan {
                    text: mid,
                    changed: true,
                });
            }
        }
        if suffix > 0 {
            let suf: String = toks[mid_end..].concat();
            if !suf.is_empty() {
                spans.push(WordDiffSpan {
                    text: suf,
                    changed: false,
                });
            }
        }
        spans
    };

    (build(&old_toks), build(&new_toks))
}

// ── ACP Transcript, Subagent, Telemetry & Session State ──────────────────────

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
            Self::WaitingApproval => "Needs input",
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
pub struct AgentSlashCommand {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPlanEntry {
    pub id: String,
    pub content: String,
    pub status: String,
    pub phase: Option<String>,
    pub notes: Option<String>,
}

impl AgentPlanEntry {
    pub fn is_completed(&self) -> bool {
        matches!(
            self.status.to_ascii_lowercase().as_str(),
            "completed" | "done"
        )
    }

    pub fn is_in_progress(&self) -> bool {
        matches!(
            self.status.to_ascii_lowercase().as_str(),
            "in_progress" | "in-progress" | "running" | "active"
        )
    }

    pub fn is_skipped(&self) -> bool {
        matches!(
            self.status.to_ascii_lowercase().as_str(),
            "abandoned" | "skipped" | "cancelled" | "canceled"
        )
    }

    /// Returns `(phase, task_label)` honoring either an explicit `phase` field or
    /// a `[Phase Name] Task label` prefix in `content`.
    pub fn phase_and_label(&self) -> (Option<&str>, &str) {
        if let Some(p) = self.phase.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return (Some(p), self.content.trim());
        }
        let trimmed = self.content.trim();
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some((phase, body)) = rest.split_once(']')
        {
            let phase = phase.trim();
            let body = body.trim();
            if !phase.is_empty() && !body.is_empty() {
                return (Some(phase), body);
            }
        }
        (None, trimmed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentToolCategory {
    Read,
    Edit,
    Shell,
    Search,
    Web,
    Lsp,
    Debug,
    Todo,
    Ask,
    GitHub,
    Checkpoint,
    Memory,
    Security,
    Browser,
    Mcp,
    Subagent,
    Other,
}

impl AgentToolCategory {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Edit => "Edit",
            Self::Shell => "Shell",
            Self::Search => "Search",
            Self::Web => "Web",
            Self::Lsp => "LSP",
            Self::Debug => "Debug",
            Self::Todo => "Plan",
            Self::Ask => "Ask",
            Self::GitHub => "GitHub",
            Self::Checkpoint => "Checkpoint",
            Self::Memory => "Memory",
            Self::Security => "Security",
            Self::Browser => "Browser",
            Self::Mcp => "MCP",
            Self::Subagent => "Subagent",
            Self::Other => "Tool",
        }
    }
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

impl AgentInlineDiff {
    pub fn line_stats(&self) -> (usize, usize) {
        let old_lines: Vec<&str> = self.old_text.lines().collect();
        let new_lines: Vec<&str> = self.new_text.lines().collect();
        let mut prefix = 0;
        while prefix < old_lines.len()
            && prefix < new_lines.len()
            && old_lines[prefix] == new_lines[prefix]
        {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix + prefix < old_lines.len()
            && suffix + prefix < new_lines.len()
            && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let removed = old_lines.len().saturating_sub(prefix + suffix);
        let added = new_lines.len().saturating_sub(prefix + suffix);
        (added, removed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolCall {
    pub call_id: String,
    pub name: String,
    pub mcp_server: Option<String>,
    pub mcp_tool: Option<String>,
    pub category: AgentToolCategory,
    pub title: String,
    pub intent: Option<String>,
    pub status: AgentToolStatus,
    pub input_json: String,
    pub output_text: String,
    pub terminal_output: String,
    pub exit_code: Option<i32>,
    pub language: Option<String>,
    pub file_path: Option<String>,
    pub diff: Option<AgentInlineDiff>,
    pub extra_diffs: Vec<AgentInlineDiff>,
    pub sources: Vec<(String, String)>,
    pub match_count: Option<usize>,
    pub started_ms: u64,
    pub duration_ms: Option<u64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerRecentTool {
    pub tool: String,
    pub args: String,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentSubagentWorker {
    pub id: String,
    pub parent_call_id: String,
    pub agent_role: String,
    pub status: AgentToolStatus,
    pub description: String,
    pub task_prompt: String,
    pub resolved_model: Option<String>,
    pub resolved_thinking: Option<String>,
    pub stage: Option<String>,
    pub completion_percent: Option<u8>,
    pub last_intent: Option<String>,
    pub current_tool: Option<String>,
    pub current_tool_args: Option<String>,
    pub recent_tools: Vec<WorkerRecentTool>,
    pub recent_output: Vec<String>,
    pub final_output: Option<String>,
    pub error: Option<String>,
    pub tool_count: u32,
    pub requests: u32,
    pub tokens: u64,
    pub context_tokens: u64,
    pub context_window: u64,
    pub cost_usd: f64,
    pub duration_ms: u64,
    pub is_async: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentUsageMetrics {
    pub context_tokens: u64,
    pub context_window: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost_usd: f64,
    pub turn_started_ms: Option<u64>,
}

impl AgentUsageMetrics {
    pub fn context_ratio(&self) -> f32 {
        if self.context_window == 0 {
            0.0
        } else {
            (self.context_tokens as f64 / self.context_window as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn context_percent(&self) -> u32 {
        (self.context_ratio() * 100.0).round() as u32
    }

    pub fn context_percent_precise(&self) -> f32 {
        self.context_ratio() * 100.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCompactionStatus {
    pub active: bool,
    pub reason: String,
    pub action: String,
    pub tokens_before: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRetryStatus {
    pub active: bool,
    pub attempt: u32,
    pub max_attempts: u32,
    pub delay_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentQueuedMessage {
    pub id: String,
    pub text: String,
    pub is_steering: bool,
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
pub struct AgentElicitationField {
    pub key: String,
    pub title: String,
    pub description: Option<String>,
    pub options: Vec<String>,
    pub required: bool,
    pub is_bool: bool,
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentElicitationPrompt {
    pub id: String,
    pub rpc_id: Option<Value>,
    pub message: String,
    pub fields: Vec<AgentElicitationField>,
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
    Elicitation(AgentElicitationPrompt),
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
    pub session_title: Option<String>,
    pub cwd: PathBuf,
    pub config_options: Vec<AgentConfigOption>,
    pub slash_commands: Vec<AgentSlashCommand>,
    pub plan: Vec<AgentPlanEntry>,
    pub items: Vec<AgentTranscriptItem>,
    pub subagents: Vec<AgentSubagentWorker>,
    pub usage: AgentUsageMetrics,
    pub model_context_windows: HashMap<String, u64>,
    pub compaction: Option<AgentCompactionStatus>,
    pub retry: Option<AgentRetryStatus>,
    pub queued_messages: Vec<AgentQueuedMessage>,
    pub startup_warnings: Vec<String>,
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
            session_title: None,
            cwd,
            config_options: Vec::new(),
            slash_commands: Vec::new(),
            plan: Vec::new(),
            items: Vec::new(),
            subagents: Vec::new(),
            usage: AgentUsageMetrics::default(),
            model_context_windows: HashMap::new(),
            compaction: None,
            retry: None,
            queued_messages: Vec::new(),
            startup_warnings: Vec::new(),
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

    pub fn sync_context_window_from_model(&mut self) -> bool {
        let Some(model_val) = self.config_option("model").map(|m| m.current_value.as_str()) else {
            return false;
        };
        let lookup = self
            .model_context_windows
            .get(model_val)
            .copied()
            .or_else(|| {
                model_val
                    .rsplit('/')
                    .next()
                    .and_then(|slug| self.model_context_windows.get(slug).copied())
            });
        if let Some(cw) = lookup
            && cw > 0
            && self.usage.context_window != cw
        {
            self.usage.context_window = cw;
            return true;
        }
        false
    }

    pub fn enabled_mcp_count(&self) -> usize {
        self.active_mcp_servers.iter().filter(|s| s.enabled).count()
    }

    pub fn active_subagent_count(&self) -> usize {
        self.subagents
            .iter()
            .filter(|w| w.status == AgentToolStatus::Running)
            .count()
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
        let has_user_turn = self
            .items
            .iter()
            .any(|it| matches!(it, AgentTranscriptItem::User { .. }));
        if !has_user_turn {
            // Startup MCP connection notices from OMP should never hijack the hero empty state.
            let lower = delta.to_ascii_lowercase();
            if lower.contains("mcp server") || !self.startup_warnings.is_empty() {
                if let Some(last) = self.startup_warnings.last_mut() {
                    last.push_str(delta);
                } else {
                    self.startup_warnings.push(delta.to_string());
                }
                self.bump();
                return;
            }
        }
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

    fn append_user_replay(&mut self, delta: &str) {
        if let Some(AgentTranscriptItem::User { text, .. }) = self.items.last_mut() {
            text.push_str(delta);
        } else {
            self.items.push(AgentTranscriptItem::User {
                id: Uuid::new_v4().to_string(),
                text: delta.to_string(),
                timestamp_ms: now_unix_ms(),
            });
        }
        self.bump();
    }

    fn upsert_tool(&mut self, incoming: AgentToolCall) {
        if let Some(existing) = self.items.iter_mut().rev().find_map(|item| match item {
            AgentTranscriptItem::Tool(tc) if tc.call_id == incoming.call_id => Some(tc),
            _ => None,
        }) {
            if !incoming.title.is_empty() && incoming.title != "tool" {
                existing.title = incoming.title;
            }
            if !incoming.name.is_empty()
                && incoming.name != "tool"
                && (existing.name == "tool" || existing.name.is_empty())
            {
                existing.name = incoming.name;
            }
            if incoming.category != AgentToolCategory::Other {
                existing.category = incoming.category;
            }
            if incoming.mcp_server.is_some() {
                existing.mcp_server = incoming.mcp_server;
                existing.category = AgentToolCategory::Mcp;
            }
            if incoming.mcp_tool.is_some() {
                existing.mcp_tool = incoming.mcp_tool;
            }
            if incoming.intent.is_some() {
                existing.intent = incoming.intent;
            }
            if !incoming.input_json.is_empty() {
                existing.input_json = incoming.input_json;
            }
            if !incoming.output_text.is_empty() {
                existing.output_text = incoming.output_text;
            }
            if !incoming.terminal_output.is_empty() {
                existing.terminal_output.push_str(&incoming.terminal_output);
                if existing.terminal_output.len() > 64_000 {
                    let cut = existing.terminal_output.len() - 48_000;
                    let safe_cut = existing
                        .terminal_output
                        .ceil_char_boundary(cut);
                    existing.terminal_output.drain(..safe_cut);
                }
            }
            if incoming.exit_code.is_some() {
                existing.exit_code = incoming.exit_code;
            }
            if incoming.language.is_some() {
                existing.language = incoming.language;
            }
            if incoming.file_path.is_some() {
                existing.file_path = incoming.file_path;
            }
            if incoming.diff.is_some() {
                existing.diff = incoming.diff;
            }
            if !incoming.extra_diffs.is_empty() {
                existing.extra_diffs = incoming.extra_diffs;
            }
            if !incoming.sources.is_empty() {
                existing.sources = incoming.sources;
            }
            if incoming.match_count.is_some() {
                existing.match_count = incoming.match_count;
            }
            if incoming.duration_ms.is_some() {
                existing.duration_ms = incoming.duration_ms;
            } else if incoming.status != AgentToolStatus::Running && existing.duration_ms.is_none() {
                let elapsed = now_unix_ms().saturating_sub(existing.started_ms);
                if elapsed > 0 {
                    existing.duration_ms = Some(elapsed);
                }
            }
            existing.status = incoming.status;
        } else {
            self.items.push(AgentTranscriptItem::Tool(incoming));
        }
        self.bump();
    }

    fn upsert_subagents(&mut self, workers: Vec<AgentSubagentWorker>) {
        if workers.is_empty() {
            return;
        }
        for incoming in workers {
            if let Some(existing) = self
                .subagents
                .iter_mut()
                .find(|w| w.id == incoming.id && w.parent_call_id == incoming.parent_call_id)
            {
                *existing = incoming;
            } else {
                self.subagents.push(incoming);
            }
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
    pending_prompts: VecDeque<String>,
    /// Tracks in-flight `session/set_config_option` RPC ids -> config key so stale
    /// responses from rapid slider drags never overwrite a newer selection.
    pending_config_reqs: HashMap<u64, String>,
    latest_config_req_by_key: HashMap<String, u64>,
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
                    "terminal": false,
                    "elicitation": { "form": {} },
                    "_meta": { "terminal_output_delta": true }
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

    fn send_steering(&mut self, session_id: &str, text: &str, is_steering: bool) -> bool {
        let id = self.alloc_id();
        let queue = if is_steering { "steering" } else { "followUp" };
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "_session/steering",
            "params": {
                "sessionId": session_id,
                "prompt": [{ "type": "text", "text": text }],
                "_meta": {
                    "steering": { "queue": queue }
                }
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
        self.pending_config_reqs.insert(id, config_id.to_string());
        self.latest_config_req_by_key
            .insert(config_id.to_string(), id);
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

    fn send_elicitation_response(
        &mut self,
        rpc_id: Value,
        action: &str,
        content: Option<Value>,
    ) -> bool {
        let mut result = serde_json::Map::new();
        result.insert("action".to_string(), json!(action));
        if let Some(c) = content {
            result.insert("content".to_string(), c);
        }
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": Value::Object(result)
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
            pending_prompts: VecDeque::new(),
            pending_config_reqs: HashMap::new(),
            latest_config_req_by_key: HashMap::new(),
            cwd,
            mcp_servers,
            resume_session_id,
        };
        if !wire_inner.send_initialize() {
            let _ = child.kill();
            bail!("Failed to send ACP initialize handshake to omp");
        }

        let wire = Arc::new(Mutex::new(Some(wire_inner)));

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

        // Background hook #1: fetch exact model contextWindow catalog directly from `omp models --json`
        let state_models = Arc::downgrade(&state);
        let omp_bin_for_models = omp_bin.clone();
        thread::spawn(move || {
            let windows = load_omp_model_context_windows(&omp_bin_for_models);
            if !windows.is_empty()
                && let Some(st_arc) = state_models.upgrade()
            {
                let mut st = st_arc.lock();
                st.model_context_windows = windows;
                if st.sync_context_window_from_model() {
                    st.bump();
                } else {
                    st.bump();
                }
            }
        });

        // Background hook #2: tail OMP's live session JSONL file for real-time mid-turn
        // context occupancy, token breakdown, and exact USD cost directly from OMP!
        let state_usage = Arc::downgrade(&state);
        thread::spawn(move || {
            let mut cached_path: Option<(String, PathBuf)> = None;
            let mut last_sig: Option<(u64, std::time::SystemTime)> = None;
            loop {
                thread::sleep(std::time::Duration::from_millis(750));
                let Some(st_arc) = state_usage.upgrade() else {
                    break;
                };
                let sid = {
                    let st = st_arc.lock();
                    if matches!(st.status, AgentRunStatus::Error(_)) {
                        break;
                    }
                    st.session_id.clone()
                };
                let Some(sid) = sid else {
                    continue;
                };
                let path = if let Some((cached_sid, p)) = &cached_path
                    && cached_sid == &sid
                    && p.is_file()
                {
                    p.clone()
                } else if let Some(found) = find_omp_session_jsonl(&sid) {
                    cached_path = Some((sid.clone(), found.clone()));
                    last_sig = None;
                    found
                } else {
                    continue;
                };
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                let Ok(modified) = meta.modified() else {
                    continue;
                };
                let sig = (meta.len(), modified);
                if last_sig == Some(sig) {
                    continue;
                }
                last_sig = Some(sig);
                if let Some(parsed) = parse_omp_session_jsonl_usage(&path) {
                    let mut st = st_arc.lock();
                    let mut changed = false;
                    if parsed.context_tokens > 0 && st.usage.context_tokens != parsed.context_tokens
                    {
                        st.usage.context_tokens = parsed.context_tokens;
                        changed = true;
                    }
                    if parsed.input_tokens != st.usage.input_tokens {
                        st.usage.input_tokens = parsed.input_tokens;
                        changed = true;
                    }
                    if parsed.output_tokens != st.usage.output_tokens {
                        st.usage.output_tokens = parsed.output_tokens;
                        changed = true;
                    }
                    if parsed.cache_read_tokens != st.usage.cache_read_tokens {
                        st.usage.cache_read_tokens = parsed.cache_read_tokens;
                        changed = true;
                    }
                    if parsed.cache_write_tokens != st.usage.cache_write_tokens {
                        st.usage.cache_write_tokens = parsed.cache_write_tokens;
                        changed = true;
                    }
                    if parsed.reasoning_tokens != st.usage.reasoning_tokens {
                        st.usage.reasoning_tokens = parsed.reasoning_tokens;
                        changed = true;
                    }
                    if parsed.cost_usd > st.usage.cost_usd {
                        st.usage.cost_usd = parsed.cost_usd;
                        changed = true;
                    }
                    if st.sync_context_window_from_model() {
                        changed = true;
                    }
                    if changed {
                        st.bump();
                    }
                }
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
        let (session_id, is_streaming) = {
            let mut st = self.state.lock();
            let busy = matches!(st.status, AgentRunStatus::Streaming);
            if busy {
                // Mid-turn steering via OMP `_session/steering`.
                st.queued_messages.push(AgentQueuedMessage {
                    id: Uuid::new_v4().to_string(),
                    text: text.to_string(),
                    is_steering: true,
                });
                st.bump();
                (st.session_id.clone(), true)
            } else {
                st.items.push(AgentTranscriptItem::User {
                    id: Uuid::new_v4().to_string(),
                    text: text.to_string(),
                    timestamp_ms: now_unix_ms(),
                });
                st.status = AgentRunStatus::Streaming;
                st.usage.turn_started_ms = Some(now_unix_ms());
                st.compaction = None;
                st.retry = None;
                st.bump();
                (st.session_id.clone(), false)
            }
        };

        let mut wire_guard = self.wire.lock();
        if let Some(wire) = wire_guard.as_mut() {
            if is_streaming {
                if let Some(sid) = session_id {
                    let _ = wire.send_steering(&sid, text, true);
                }
            } else if let Some(sid) = session_id {
                if !wire.send_prompt(&sid, text) {
                    let mut st = self.state.lock();
                    st.status = AgentRunStatus::Error("Failed to write prompt to omp ACP".into());
                    st.bump();
                }
            } else {
                wire.pending_prompts.push_back(text.to_string());
            }
        }
    }

    /// Sends a mid-turn steering (`is_steering = true`) or post-turn follow-up (`is_steering = false`)
    /// message over OMP's `_session/steering` extension.
    pub fn send_steering(&self, raw_text: &str, is_steering: bool) {
        let text = raw_text.trim();
        if text.is_empty() {
            return;
        }
        let sid = {
            let mut st = self.state.lock();
            if !matches!(st.status, AgentRunStatus::Streaming) {
                drop(st);
                self.send_prompt(text);
                return;
            }
            st.queued_messages.push(AgentQueuedMessage {
                id: Uuid::new_v4().to_string(),
                text: text.to_string(),
                is_steering,
            });
            st.bump();
            st.session_id.clone()
        };
        if let Some(sid) = sid {
            let mut wire_guard = self.wire.lock();
            if let Some(wire) = wire_guard.as_mut() {
                let _ = wire.send_steering(&sid, text, is_steering);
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
            st.usage.turn_started_ms = None;
            st.queued_messages.clear();
            st.bump();
        }
    }

    pub fn set_config_option(&self, config_id: &str, value: &str) {
        let (sid, wire_config_id) = {
            let mut st = self.state.lock();
            if let Some(opt) = st
                .config_options
                .iter_mut()
                .find(|c| c.id == config_id || c.category == config_id)
            {
                if opt.current_value.eq_ignore_ascii_case(value) {
                    return;
                }
                let actual_id = opt.id.clone();
                opt.current_value = value.to_string();
                st.sync_context_window_from_model();
                st.bump();
                (st.session_id.clone(), actual_id)
            } else {
                (st.session_id.clone(), config_id.to_string())
            }
        };
        if let Some(sid) = sid {
            let mut wire_guard = self.wire.lock();
            if let Some(wire) = wire_guard.as_mut() {
                let _ = wire.send_set_config(&sid, &wire_config_id, value);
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

    pub fn respond_elicitation(
        &self,
        prompt_id: &str,
        action: &str,
        content: Option<Value>,
        label: &str,
    ) {
        let rpc_id = {
            let mut st = self.state.lock();
            let mut found_rpc = None;
            for item in &mut st.items {
                if let AgentTranscriptItem::Elicitation(e) = item
                    && e.id == prompt_id
                    && e.resolved.is_none()
                {
                    e.resolved = Some(label.to_string());
                    found_rpc = e.rpc_id.clone();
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
                let _ = wire.send_elicitation_response(rpc_id, action, content);
            }
        }
    }

    /// Starts a fresh ACP session on the live `omp` process with an updated MCP server set
    /// and optional new working directory (e.g. a mounted LayerFS isolated workspace).
    pub fn reset_with_workspace(&self, cwd: PathBuf, mcp_servers: Vec<McpServerEntry>) {
        {
            let mut st = self.state.lock();
            st.cwd = cwd.clone();
            st.items.clear();
            st.plan.clear();
            st.subagents.clear();
            st.queued_messages.clear();
            st.startup_warnings.clear();
            st.compaction = None;
            st.retry = None;
            st.usage = AgentUsageMetrics::default();
            st.session_id = None;
            st.session_title = None;
            st.active_mcp_servers = mcp_servers.clone();
            st.status = AgentRunStatus::Connecting;
            st.bump();
        }
        let mut wire_guard = self.wire.lock();
        if let Some(wire) = wire_guard.as_mut() {
            wire.cwd = cwd;
            wire.mcp_servers = mcp_servers;
            wire.resume_session_id = None;
            wire.active_prompt_id = None;
            let _ = wire.send_session_new();
        }
    }

    pub fn reset_with_mcp_servers(&self, mcp_servers: Vec<McpServerEntry>) {
        let cwd = self.state.lock().cwd.clone();
        self.reset_with_workspace(cwd, mcp_servers);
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

        let next_prompt = wire.pending_prompts.pop_front();
        {
            let mut st = state_lock.lock();
            if let Some(s) = sid.clone() {
                st.session_id = Some(s);
            }
            if !parsed_opts.is_empty() {
                st.config_options = parsed_opts;
                st.sync_context_window_from_model();
            }
            st.status = if next_prompt.is_none() {
                AgentRunStatus::Idle
            } else {
                st.usage.turn_started_ms = Some(now_unix_ms());
                AgentRunStatus::Streaming
            };
            st.bump();
        }
        if let (Some(sid), Some(prompt)) = (sid, next_prompt) {
            let _ = wire.send_prompt(&sid, &prompt);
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
        for w in &mut st.subagents {
            if w.status == AgentToolStatus::Running && !w.is_async {
                w.status = AgentToolStatus::Completed;
            }
        }
        if let Some(usage) = json.pointer("/result/usage") {
            // `/result/usage` is cumulative per-turn API usage (not live context occupancy),
            // so record token breakdown without overwriting OMP's true `context_tokens`!
            let turn_in = usage.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
            let turn_out = usage
                .get("outputTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let turn_cr = usage
                .get("cachedReadTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let turn_cw = usage
                .get("cachedWriteTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if st.usage.input_tokens == 0 && turn_in > 0 {
                st.usage.input_tokens = turn_in;
            }
            if st.usage.output_tokens == 0 && turn_out > 0 {
                st.usage.output_tokens = turn_out;
            }
            if st.usage.cache_read_tokens == 0 && turn_cr > 0 {
                st.usage.cache_read_tokens = turn_cr;
            }
            if st.usage.cache_write_tokens == 0 && turn_cw > 0 {
                st.usage.cache_write_tokens = turn_cw;
            }
        }
        st.queued_messages.clear();
        st.usage.turn_started_ms = None;
        st.retry = None;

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

    if let Some(cfg_key) = wire.pending_config_reqs.remove(&resp_id) {
        // Ignore stale in-flight config responses when a newer drag/click request is already active.
        let is_latest = wire
            .latest_config_req_by_key
            .get(&cfg_key)
            .copied()
            == Some(resp_id);
        if !is_latest {
            return;
        }
        wire.latest_config_req_by_key.remove(&cfg_key);
        if let Some(err) = json.get("error") {
            // Non-fatal config option error (e.g. model/effort rejected): keep session alive.
            let msg = extract_rpc_error(err);
            let mut st = state_lock.lock();
            st.items.push(AgentTranscriptItem::Notice {
                id: Uuid::new_v4().to_string(),
                text: format!("Config option `{cfg_key}`: {msg}"),
                is_error: false,
            });
            st.bump();
            return;
        }
    }

    if let Some(opts_val) = json.pointer("/result/configOptions") {
        let parsed = parse_config_options(Some(opts_val));
        if !parsed.is_empty() {
            let mut st = state_lock.lock();
            st.config_options = parsed;
            st.sync_context_window_from_model();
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
        "_omp/compaction/start" => {
            st.compaction = Some(AgentCompactionStatus {
                active: true,
                reason: params
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("threshold")
                    .to_string(),
                action: params
                    .get("action")
                    .and_then(Value::as_str)
                    .unwrap_or("compact")
                    .to_string(),
                tokens_before: None,
                error: None,
            });
            st.bump();
        }
        "_omp/compaction/end" => {
            let tokens_before = params.get("tokensBefore").and_then(Value::as_u64);
            let error = params
                .get("errorMessage")
                .and_then(Value::as_str)
                .map(str::to_string);
            let action = params
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("compact")
                .to_string();
            st.compaction = Some(AgentCompactionStatus {
                active: false,
                reason: "done".to_string(),
                action,
                tokens_before,
                error,
            });
            st.bump();
        }
        "_omp/retry/start" => {
            st.retry = Some(AgentRetryStatus {
                active: true,
                attempt: params.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                max_attempts: params
                    .get("maxAttempts")
                    .and_then(Value::as_u64)
                    .unwrap_or(3) as u32,
                delay_ms: params.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
                error: params
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
            st.bump();
        }
        "_omp/retry/end" => {
            let success = params.get("success").and_then(Value::as_bool).unwrap_or(true);
            if success {
                st.retry = None;
            } else {
                st.retry = Some(AgentRetryStatus {
                    active: false,
                    attempt: params.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                    max_attempts: params.get("attempt").and_then(Value::as_u64).unwrap_or(1) as u32,
                    delay_ms: 0,
                    error: params
                        .get("finalError")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                });
            }
            st.bump();
        }
        "elicitation/create" => {
            let prompt = parse_elicitation_prompt(params, rpc_id);
            let preview = prompt.message.clone();
            st.items.push(AgentTranscriptItem::Elicitation(prompt));
            st.status = AgentRunStatus::WaitingApproval;
            st.pending_alert = Some(AgentPendingAlert {
                title: "OMP has a question".to_string(),
                body: preview,
                needs_input: true,
            });
            st.bump();
        }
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
                "user_message_chunk" => {
                    if let Some(text) = extract_chunk_text(update) {
                        st.append_user_replay(&text);
                    }
                }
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
                "usage_update" => {
                    if let Some(size) = update.get("size").and_then(Value::as_u64) {
                        st.usage.context_window = size;
                    }
                    if let Some(used) = update.get("used").and_then(Value::as_u64) {
                        st.usage.context_tokens = used;
                    }
                    if let Some(amount) = update.pointer("/cost/amount").and_then(Value::as_f64) {
                        st.usage.cost_usd = amount;
                    }
                    st.bump();
                }
                "session_info_update" => {
                    if let Some(title) = update
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        st.session_title = Some(title.to_string());
                        st.bump();
                    }
                }
                "available_commands_update" => {
                    if let Some(cmds) = update
                        .get("availableCommands")
                        .and_then(Value::as_array)
                    {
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
                                    .pointer("/input/hint")
                                    .and_then(Value::as_str)
                                    .map(str::to_string);
                                Some(AgentSlashCommand {
                                    name,
                                    description,
                                    hint,
                                })
                            })
                            .collect();
                        st.bump();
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
                                let phase = e
                                    .get("phase")
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string);
                                let notes = e
                                    .get("notes")
                                    .or_else(|| e.get("details"))
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string);
                                Some(AgentPlanEntry {
                                    id,
                                    content,
                                    status,
                                    phase,
                                    notes,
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
                        st.sync_context_window_from_model();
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
                    let explicit_title = update
                        .get("title")
                        .or_else(|| update.get("name"))
                        .or_else(|| update.get("toolName"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let title = explicit_title
                        .or_else(|| (kind == "tool_call").then(|| kind_str.unwrap_or("tool")))
                        .unwrap_or("")
                        .to_string();
                    let raw_name = update
                        .get("toolName")
                        .or_else(|| update.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or(if title.is_empty() { "" } else { &title })
                        .to_string();

                    let raw_output = update.get("rawOutput");
                    let (mcp_server, mcp_tool) = detect_mcp_server_and_tool(
                        &raw_name,
                        &title,
                        raw_output,
                        &st.active_mcp_servers,
                    );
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

                    let intent = raw_input
                        .get("_i")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| summarize_tool_input_label(&raw_name, &raw_input));

                    let mut all_diffs = extract_inline_diffs(update, &raw_input);
                    let diff = if all_diffs.is_empty() {
                        None
                    } else {
                        Some(all_diffs.remove(0))
                    };

                    let file_path = diff
                        .as_ref()
                        .map(|d| d.path.clone())
                        .or_else(|| extract_location_path(update))
                        .or_else(|| {
                            raw_input
                                .get("path")
                                .or_else(|| raw_input.get("file_path"))
                                .or_else(|| raw_input.get("file"))
                                .or_else(|| raw_input.get("dir"))
                                .or_else(|| raw_input.get("directory"))
                                .or_else(|| raw_input.get("folder"))
                                .or_else(|| raw_input.get("root"))
                                .or_else(|| raw_input.get("cwd"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            raw_output
                                .and_then(|o| {
                                    o.pointer("/details/path")
                                        .or_else(|| o.pointer("/details/directory"))
                                        .or_else(|| o.pointer("/details/dir"))
                                        .and_then(Value::as_str)
                                })
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            let lower = raw_name.trim().to_ascii_lowercase();
                            matches!(
                                lower.as_str(),
                                "ls" | "list_dir" | "find" | "glob" | "tree" | "grep" | "search"
                            )
                            .then(|| ".".to_string())
                        });

                    let terminal_output = update
                        .pointer("/_meta/terminal_output_delta/data")
                        .or_else(|| update.pointer("/_meta/terminal_output_delta"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();

                    let exit_code = update
                        .pointer("/_meta/terminal_exit/exitCode")
                        .or_else(|| update.pointer("/rawOutput/details/exitCode"))
                        .and_then(Value::as_i64)
                        .map(|v| v as i32);

                    let language = match raw_name.to_ascii_lowercase().as_str() {
                        "python" => Some("python".to_string()),
                        "bash" | "ssh" => Some("bash".to_string()),
                        _ => None,
                    };

                    let sources = extract_web_sources(raw_output);
                    let match_count = raw_output
                        .and_then(|o| {
                            o.pointer("/details/matchCount")
                                .or_else(|| o.pointer("/details/totalFiles"))
                                .or_else(|| o.pointer("/details/totalMatches"))
                                .and_then(Value::as_u64)
                        })
                        .map(|v| v as usize);

                    let output_text = extract_tool_output(update);
                    let duration_ms = update
                        .get("durationMs")
                        .or_else(|| update.pointer("/rawOutput/details/totalDurationMs"))
                        .and_then(Value::as_u64);

                    // Extract live subagent worker progress / results for `task` tool calls!
                    if category == AgentToolCategory::Subagent {
                        let workers = extract_subagent_workers(&call_id, &raw_input, raw_output);
                        st.upsert_subagents(workers);
                    }
                    // Extract structured phases/tasks from OMP `todo` / `todo_write` tool calls!
                    if category == AgentToolCategory::Todo {
                        let extracted = extract_plan_entries_from_todo_tool(&raw_input, raw_output);
                        if !extracted.is_empty() {
                            st.plan = extracted;
                        }
                    }

                    st.upsert_tool(AgentToolCall {
                        call_id,
                        name: raw_name,
                        mcp_server,
                        mcp_tool,
                        category,
                        title,
                        intent,
                        status,
                        input_json,
                        output_text,
                        terminal_output,
                        exit_code,
                        language,
                        file_path,
                        diff,
                        extra_diffs: all_diffs,
                        sources,
                        match_count,
                        started_ms: now_unix_ms(),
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

fn parse_elicitation_prompt(params: &Value, rpc_id: Option<&Value>) -> AgentElicitationPrompt {
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("OMP needs your input")
        .to_string();

    let required_set: HashSet<String> = params
        .pointer("/requestedSchema/required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut fields = Vec::new();
    if let Some(props) = params
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object)
    {
        for (key, schema) in props {
            let title = schema
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(key)
                .to_string();
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string);
            let is_bool = schema.get("type").and_then(Value::as_str) == Some("boolean");
            let mut options: Vec<String> = Vec::new();
            if let Some(arr) = schema.get("enum").and_then(Value::as_array) {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        options.push(s.to_string());
                    }
                }
            } else if let Some(arr) = schema.get("oneOf").and_then(Value::as_array) {
                for item in arr {
                    if let Some(s) = item
                        .get("const")
                        .or_else(|| item.get("title"))
                        .and_then(Value::as_str)
                    {
                        options.push(s.to_string());
                    }
                }
            }
            let default_value = schema.get("default").and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_bool().map(|b| b.to_string()))
            });
            fields.push(AgentElicitationField {
                key: key.clone(),
                title,
                description,
                options,
                required: required_set.contains(key),
                is_bool,
                default_value,
            });
        }
    }

    AgentElicitationPrompt {
        id: Uuid::new_v4().to_string(),
        rpc_id: rpc_id.cloned(),
        message,
        fields,
        resolved: None,
    }
}

/// Extracts structured phase-grouped todo checklist entries from OMP `todo` / `todo_write`
/// tool payloads (`rawOutput.details.phases[]` or `rawInput.phases[]` / `rawInput.todos[]`).
pub fn extract_plan_entries_from_todo_tool(
    raw_input: &Value,
    raw_output: Option<&Value>,
) -> Vec<AgentPlanEntry> {
    let mut entries = Vec::new();
    let phases_arr = raw_output
        .and_then(|o| o.pointer("/details/phases").or_else(|| o.get("phases")))
        .and_then(Value::as_array)
        .or_else(|| raw_input.get("phases").and_then(Value::as_array));

    if let Some(phases) = phases_arr {
        for (pi, phase_val) in phases.iter().enumerate() {
            let phase_name = phase_val
                .get("name")
                .or_else(|| phase_val.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let tasks = phase_val
                .get("tasks")
                .or_else(|| phase_val.get("items"))
                .and_then(Value::as_array);
            if let Some(tasks) = tasks {
                for (ti, t) in tasks.iter().enumerate() {
                    let Some(content) = t
                        .get("content")
                        .or_else(|| t.get("title"))
                        .or_else(|| t.get("label"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let id = t
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("p{pi}-t{ti}"));
                    let status = t
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending")
                        .to_string();
                    let notes = t
                        .get("notes")
                        .or_else(|| t.get("details"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    entries.push(AgentPlanEntry {
                        id,
                        content: content.to_string(),
                        status,
                        phase: phase_name.clone(),
                        notes,
                    });
                }
            }
        }
        return entries;
    }

    if let Some(todos) = raw_input
        .get("todos")
        .or_else(|| raw_input.get("entries"))
        .and_then(Value::as_array)
    {
        for (i, t) in todos.iter().enumerate() {
            let Some(content) = t
                .get("content")
                .or_else(|| t.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let id = t
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("todo-{i}"));
            let status = t
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending")
                .to_string();
            let phase = t
                .get("phase")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let notes = t
                .get("notes")
                .or_else(|| t.get("details"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            entries.push(AgentPlanEntry {
                id,
                content: content.to_string(),
                status,
                phase,
                notes,
            });
        }
    }

    entries
}

pub fn extract_subagent_workers(
    parent_call_id: &str,
    raw_input: &Value,
    raw_output: Option<&Value>,
) -> Vec<AgentSubagentWorker> {
    let mut workers = Vec::new();
    let details = raw_output.and_then(|o| o.get("details"));
    let is_async = details
        .and_then(|d| d.get("async"))
        .is_some_and(|a| !a.is_null());

    // 1. Live `progress[]` array (OMP `AgentProgress[]`).
    if let Some(arr) = details
        .and_then(|d| d.get("progress"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("worker")
                .to_string();
            let agent_role = item
                .get("agent")
                .and_then(Value::as_str)
                .unwrap_or("task")
                .to_string();
            let status_str = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("running")
                .to_ascii_lowercase();
            let status = match status_str.as_str() {
                "completed" | "done" => AgentToolStatus::Completed,
                "failed" | "error" | "aborted" | "cancelled" => AgentToolStatus::Failed,
                _ => AgentToolStatus::Running,
            };
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let task_prompt = item
                .get("task")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let recent_tools = item
                .get("recentTools")
                .and_then(Value::as_array)
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|t| {
                            let tool = t.get("tool").and_then(Value::as_str)?.to_string();
                            let args = t
                                .get("args")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let end_ms = t.get("endMs").and_then(Value::as_u64).unwrap_or(0);
                            Some(WorkerRecentTool { tool, args, end_ms })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let recent_output = item
                .get("recentOutput")
                .and_then(Value::as_array)
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            workers.push(AgentSubagentWorker {
                id,
                parent_call_id: parent_call_id.to_string(),
                agent_role,
                status,
                description,
                task_prompt,
                resolved_model: item
                    .get("resolvedModel")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                resolved_thinking: item
                    .get("resolvedThinkingLevel")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                stage: item.get("stage").and_then(Value::as_str).map(str::to_string),
                completion_percent: item
                    .get("completionPercent")
                    .and_then(Value::as_u64)
                    .map(|v| v.min(100) as u8),
                last_intent: item
                    .get("lastIntent")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                current_tool: item
                    .get("currentTool")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                current_tool_args: item
                    .get("currentToolArgs")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                recent_tools,
                recent_output,
                final_output: None,
                error: None,
                tool_count: item.get("toolCount").and_then(Value::as_u64).unwrap_or(0) as u32,
                requests: item.get("requests").and_then(Value::as_u64).unwrap_or(0) as u32,
                tokens: item.get("tokens").and_then(Value::as_u64).unwrap_or(0),
                context_tokens: item
                    .get("contextTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                context_window: item
                    .get("contextWindow")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                cost_usd: item.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
                duration_ms: item.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
                is_async,
            });
        }
    }

    // 2. Final `results[]` array (OMP `SingleResult[]`) — merge or insert.
    if let Some(arr) = details
        .and_then(|d| d.get("results"))
        .and_then(Value::as_array)
    {
        for item in arr {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("worker")
                .to_string();
            let exit_code = item.get("exitCode").and_then(Value::as_i64).unwrap_or(0);
            let aborted = item
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let error = item
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let status = if exit_code != 0 || aborted || error.is_some() {
                AgentToolStatus::Failed
            } else {
                AgentToolStatus::Completed
            };
            let output = item
                .get("output")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if let Some(existing) = workers.iter_mut().find(|w| w.id == id) {
                existing.status = status;
                existing.final_output = output;
                existing.error = error;
                if let Some(d) = item.get("durationMs").and_then(Value::as_u64) {
                    existing.duration_ms = d;
                }
                if let Some(t) = item.get("tokens").and_then(Value::as_u64) {
                    existing.tokens = t;
                }
                if let Some(c) = item.get("cost").and_then(Value::as_f64) {
                    existing.cost_usd = c;
                }
                if status == AgentToolStatus::Completed {
                    existing.completion_percent = Some(100);
                }
            } else {
                workers.push(AgentSubagentWorker {
                    id: id.clone(),
                    parent_call_id: parent_call_id.to_string(),
                    agent_role: item
                        .get("agent")
                        .and_then(Value::as_str)
                        .unwrap_or("task")
                        .to_string(),
                    status,
                    description: item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string(),
                    task_prompt: item
                        .get("task")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    resolved_model: item
                        .get("resolvedModel")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    resolved_thinking: item
                        .get("resolvedThinkingLevel")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    stage: None,
                    completion_percent: (status == AgentToolStatus::Completed).then_some(100),
                    last_intent: None,
                    current_tool: None,
                    current_tool_args: None,
                    recent_tools: Vec::new(),
                    recent_output: Vec::new(),
                    final_output: output,
                    error,
                    tool_count: 0,
                    requests: 0,
                    tokens: item.get("tokens").and_then(Value::as_u64).unwrap_or(0),
                    context_tokens: 0,
                    context_window: 0,
                    cost_usd: item.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
                    duration_ms: item.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
                    is_async,
                });
            }
        }
    }

    // 3. Initial `rawInput.tasks[]` before the first progress update arrives.
    if workers.is_empty()
        && let Some(tasks) = raw_input.get("tasks").and_then(Value::as_array)
    {
        let role = raw_input
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or("task")
            .to_string();
        for (idx, t) in tasks.iter().enumerate() {
            let id = t
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("task-{}", idx + 1));
            let description = t
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let assignment = t
                .get("assignment")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            workers.push(AgentSubagentWorker {
                id,
                parent_call_id: parent_call_id.to_string(),
                agent_role: role.clone(),
                status: AgentToolStatus::Running,
                description,
                task_prompt: assignment,
                resolved_model: None,
                resolved_thinking: None,
                stage: Some("Starting".to_string()),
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
                is_async,
            });
        }
    }

    workers
}

fn summarize_tool_input_label(raw_name: &str, raw_input: &Value) -> Option<String> {
    if raw_input.is_null() {
        return None;
    }
    let tool = raw_name.trim().to_ascii_lowercase();
    let get_s = |k: &str| {
        raw_input
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(pat) = get_s("pattern").or_else(|| get_s("query")).or_else(|| get_s("glob")) {
        return if let Some(path) = get_s("path") {
            Some(format!("{pat} in {path}"))
        } else {
            Some(pat.to_string())
        };
    }
    if let Some(path) = get_s("path").or_else(|| get_s("file_path")).or_else(|| get_s("file")) {
        if path == "." {
            return Some(if tool.contains("find") || tool.contains("glob") {
                "Find files in workspace".to_string()
            } else {
                "Read workspace directory".to_string()
            });
        }
        return Some(path.to_string());
    }
    if let Some(cmd) = get_s("command").or_else(|| get_s("cmd")) {
        return Some(cmd.lines().next().unwrap_or(cmd).to_string());
    }
    None
}

fn extract_web_sources(raw_output: Option<&Value>) -> Vec<(String, String)> {
    let Some(out) = raw_output else {
        return Vec::new();
    };
    let Some(arr) = out
        .pointer("/details/sources")
        .or_else(|| out.pointer("/details/results"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|s| {
            let url = s.get("url").and_then(Value::as_str)?.to_string();
            let title = s
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&url)
                .to_string();
            Some((title, url))
        })
        .take(6)
        .collect()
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

/// Resolves exact MCP server & tool names from OMP's `rawOutput.details.serverName`
/// (most reliable) or OMP's `mcp__<server>_<tool>` / `mcp__<server>__<tool>` convention.
fn detect_mcp_server_and_tool(
    name: &str,
    title: &str,
    raw_output: Option<&Value>,
    active_servers: &[McpServerEntry],
) -> (Option<String>, Option<String>) {
    if let Some(details) = raw_output.and_then(|o| o.get("details"))
        && let Some(srv) = details.get("serverName").and_then(Value::as_str)
        && !srv.trim().is_empty()
    {
        let tool = details
            .get("mcpToolName")
            .and_then(Value::as_str)
            .map(str::to_string);
        return (Some(srv.to_string()), tool);
    }

    for candidate in [name, title] {
        let lower = candidate.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("mcp__") {
            // Check exact match against known active server names first (handles underscores/hyphens in server names).
            for s in active_servers {
                let norm = s.name.to_ascii_lowercase().replace('-', "_");
                for prefix in [s.name.to_ascii_lowercase(), norm] {
                    if let Some(tool) = rest
                        .strip_prefix(&format!("{prefix}__"))
                        .or_else(|| rest.strip_prefix(&format!("{prefix}_")))
                    {
                        return (Some(s.name.clone()), Some(tool.to_string()));
                    }
                }
            }
            // Fallback: double underscore `mcp__server__tool`, then OMP's single underscore `mcp__server_tool`.
            if let Some((srv, tool)) = rest.split_once("__")
                && !srv.is_empty()
            {
                return (Some(srv.to_string()), Some(tool.to_string()));
            }
            if let Some((srv, tool)) = rest.split_once('_')
                && !srv.is_empty()
            {
                return (Some(srv.to_string()), Some(tool.to_string()));
            }
        }
        if let Some(rest) = lower.strip_prefix("mcp:")
            && let Some((srv, tool)) = rest.split_once(['/', ':'])
            && !srv.is_empty()
        {
            return (Some(srv.to_string()), Some(tool.to_string()));
        }
    }
    (None, None)
}

/// Dispatches OMP tool categories primarily by exact OMP tool `name`, since ACP `kind`
/// collapses `task`, `ask`, `lsp`, `ast_edit`, `debug`, `github`, `checkpoint`, `memory`, etc. into `"other"`.
fn classify_tool_category(kind: Option<&str>, name: &str, title: &str) -> AgentToolCategory {
    let exact = name.trim().to_ascii_lowercase();
    match exact.as_str() {
        "read" => return AgentToolCategory::Read,
        "edit" | "write" | "notebook" | "ast_edit" => return AgentToolCategory::Edit,
        "bash" | "python" | "ssh" | "eval" | "shell" => return AgentToolCategory::Shell,
        "grep" | "find" | "glob" | "ast_grep" | "search_tool_bm25" => {
            return AgentToolCategory::Search;
        }
        "web_search" | "fetch" | "web" => return AgentToolCategory::Web,
        "lsp" => return AgentToolCategory::Lsp,
        "debug" => return AgentToolCategory::Debug,
        "todo" | "todos" | "todo_write" | "todo_read" | "exit_plan_mode" | "plan" => {
            return AgentToolCategory::Todo;
        }
        "ask" => return AgentToolCategory::Ask,
        "github" | "gitlab" => return AgentToolCategory::GitHub,
        "checkpoint" | "rewind" => return AgentToolCategory::Checkpoint,
        "retain" | "recall" | "reflect" | "memory_edit" | "learn" | "manage_skill"
        | "load_skill" => return AgentToolCategory::Memory,
        "security_scan" => return AgentToolCategory::Security,
        "browser" | "computer" | "render_mermaid" | "generate_image" | "inspect_image" => {
            return AgentToolCategory::Browser;
        }
        "task" | "wait" => return AgentToolCategory::Subagent,
        _ => {}
    }

    let k = kind.unwrap_or("").to_ascii_lowercase();
    let n = format!("{} {}", exact, title.to_ascii_lowercase());
    if k.contains("edit") || k.contains("write") || n.contains("edit ") || n.contains("write ") {
        AgentToolCategory::Edit
    } else if k.contains("read") || n.starts_with("read") {
        AgentToolCategory::Read
    } else if k.contains("execute") || k.contains("bash") || n.contains("bash") || n.contains("shell") {
        AgentToolCategory::Shell
    } else if k.contains("fetch") || n.contains("web_search") || n.contains("fetch ") {
        AgentToolCategory::Web
    } else if k.contains("search") || n.contains("grep") || n.contains("glob") || n.contains("find") {
        AgentToolCategory::Search
    } else if k.contains("subagent") || n.contains("subagent") || n.starts_with("task") {
        AgentToolCategory::Subagent
    } else {
        AgentToolCategory::Other
    }
}

fn extract_inline_diffs(update: &Value, raw_input: &Value) -> Vec<AgentInlineDiff> {
    let mut diffs = Vec::new();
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
                diffs.push(AgentInlineDiff {
                    path,
                    old_text,
                    new_text,
                });
            }
        }
    }
    if diffs.is_empty()
        && let Some(old_text) = raw_input
            .get("old_text")
            .or_else(|| raw_input.get("oldText"))
            .and_then(Value::as_str)
        && let Some(new_text) = raw_input
            .get("new_text")
            .or_else(|| raw_input.get("newText"))
            .and_then(Value::as_str)
    {
        let path = raw_input
            .get("path")
            .or_else(|| raw_input.get("file_path"))
            .and_then(Value::as_str)
            .unwrap_or("file")
            .to_string();
        diffs.push(AgentInlineDiff {
            path,
            old_text: old_text.to_string(),
            new_text: new_text.to_string(),
        });
    }
    diffs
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
    if let Some(arr) = update.get("content").and_then(Value::as_array) {
        let mut parts = Vec::new();
        for item in arr {
            if item.get("type").and_then(Value::as_str) == Some("diff") {
                continue;
            }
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
    if let Some(raw_out) = update.get("rawOutput") {
        if let Some(s) = raw_out.as_str() {
            return s.to_string();
        }
        if let Some(arr) = raw_out.get("content").and_then(Value::as_array) {
            let texts: Vec<&str> = arr
                .iter()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect();
            if !texts.is_empty() {
                return texts.join("\n");
            }
        }
        if !raw_out.is_null() {
            return serde_json::to_string_pretty(raw_out).unwrap_or_default();
        }
    }
    String::new()
}

fn load_omp_model_context_windows(omp_bin: &Path) -> HashMap<String, u64> {
    let Ok(out) = Command::new(omp_bin)
        .args(["models", "--json"])
        .output()
    else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    let Ok(raw) = String::from_utf8(out.stdout) else {
        return HashMap::new();
    };
    parse_omp_models_context_windows(&raw)
}

pub fn parse_omp_models_context_windows(raw: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return map;
    };
    let arr = val
        .as_array()
        .or_else(|| val.get("models").and_then(Value::as_array));
    let Some(items) = arr else {
        return map;
    };
    for item in items {
        let Some(cw) = item.get("contextWindow").and_then(Value::as_u64) else {
            continue;
        };
        if cw == 0 {
            continue;
        }
        if let Some(sel) = item.get("selector").and_then(Value::as_str) {
            map.insert(sel.to_string(), cw);
        }
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            map.insert(id.to_string(), cw);
        }
    }
    map
}

fn find_omp_session_jsonl(session_id: &str) -> Option<PathBuf> {
    let sessions_root = dirs::home_dir()?.join(".omp").join("agent").join("sessions");
    let suffix = format!("_{session_id}.jsonl");
    let exact = format!("{session_id}.jsonl");
    let entries = fs::read_dir(&sessions_root).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for f in files.flatten() {
            let p = f.path();
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && (name.ends_with(&suffix) || name == exact)
            {
                return Some(p);
            }
        }
    }
    None
}

fn parse_omp_session_jsonl_usage(path: &Path) -> Option<AgentUsageMetrics> {
    let raw = fs::read_to_string(path).ok()?;
    Some(parse_omp_session_jsonl_usage_str(&raw))
}

pub fn parse_omp_session_jsonl_usage_str(raw: &str) -> AgentUsageMetrics {
    let mut out = AgentUsageMetrics::default();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match obj.get("type").and_then(Value::as_str).unwrap_or("") {
            "compaction" => {
                // After compaction, context occupancy drops until the next assistant call reports it.
                out.context_tokens = 0;
            }
            "message" => {
                let Some(msg) = obj.get("message") else {
                    continue;
                };
                if msg.get("role").and_then(Value::as_str) != Some("assistant") {
                    continue;
                }
                let Some(u) = msg.get("usage") else {
                    continue;
                };
                let inp = u.get("input").and_then(Value::as_u64).unwrap_or(0);
                let o = u.get("output").and_then(Value::as_u64).unwrap_or(0);
                let cr = u.get("cacheRead").and_then(Value::as_u64).unwrap_or(0);
                let cw = u.get("cacheWrite").and_then(Value::as_u64).unwrap_or(0);
                let rt = u.get("reasoningTokens").and_then(Value::as_u64).unwrap_or(0);
                let total = u
                    .get("totalTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(inp + o + cr + cw);
                let cost = u
                    .pointer("/cost/total")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);

                out.input_tokens = out.input_tokens.saturating_add(inp);
                out.output_tokens = out.output_tokens.saturating_add(o);
                out.cache_read_tokens = out.cache_read_tokens.saturating_add(cr);
                out.cache_write_tokens = out.cache_write_tokens.saturating_add(cw);
                out.reasoning_tokens = out.reasoning_tokens.saturating_add(rt);
                out.cost_usd += cost;

                let step_ctx = (inp + cr + cw + o).max(total);
                if step_ctx > 0 {
                    out.context_tokens = step_ctx;
                }
            }
            _ => {}
        }
    }
    out
}

/// Color/semantic role for a single slice inside the stacked Context Breakdown bar
/// (modeled directly on original TermEmu's `ContextBreakdown` modal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextSliceRole {
    SystemAndCache,
    Conversation,
    Reasoning,
    Tools,
    CompactionReserve,
    FreeSpace,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextSlice {
    pub label: String,
    pub detail: Option<String>,
    pub tokens: u64,
    pub percent: f32,
    pub role: ContextSliceRole,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextBreakdown {
    pub used_tokens: u64,
    pub context_window: u64,
    pub used_percent: f32,
    pub tokens_before_auto_compact: Option<u64>,
    pub auto_compact_label: Option<String>,
    pub slices: Vec<ContextSlice>,
}

/// Computes an itemized, stacked context-window breakdown directly from live OMP telemetry,
/// transcript items, and `~/.omp/agent/config.yml` compaction thresholds.
pub fn compute_context_breakdown(
    snap: &AgentTranscriptState,
    compaction_enabled: bool,
    threshold_percent: u32,
    reserve_tokens: u32,
) -> ContextBreakdown {
    let window = snap.usage.context_window.max(1);
    let used = snap.usage.context_tokens.min(window);
    let used_pct = (used as f64 / window as f64 * 100.0).clamp(0.0, 100.0) as f32;

    let (tokens_before_auto_compact, auto_compact_label) = if compaction_enabled {
        let pct_cap = ((window as u128) * (threshold_percent.clamp(10, 98) as u128) / 100) as u64;
        let reserve_cap = window.saturating_sub(reserve_tokens as u64);
        let trigger = pct_cap.min(reserve_cap).max(1);
        let left = trigger.saturating_sub(used);
        (Some(left), Some(format!("{}%", threshold_percent.clamp(10, 98))))
    } else {
        (None, None)
    };

    // Estimate category shares from live OMP usage + transcript byte weights, then scale so
    // non-free slices sum faithfully to OMP's authoritative `used` context tokens.
    let mut raw_conv_chars = 0u64;
    let mut raw_think_chars = 0u64;
    let mut raw_tool_chars = 0u64;
    let mut tool_count = 0usize;
    let mut turn_count = 0usize;
    for item in &snap.items {
        match item {
            AgentTranscriptItem::User { text, .. } => {
                turn_count += 1;
                raw_conv_chars = raw_conv_chars.saturating_add(text.len() as u64);
            }
            AgentTranscriptItem::Assistant { text, .. } => {
                raw_conv_chars = raw_conv_chars.saturating_add(text.len() as u64);
            }
            AgentTranscriptItem::Thinking { text, .. } => {
                raw_think_chars = raw_think_chars.saturating_add(text.len() as u64);
            }
            AgentTranscriptItem::Tool(tc) => {
                tool_count += 1;
                raw_tool_chars = raw_tool_chars
                    .saturating_add(tc.input_json.len() as u64)
                    .saturating_add(tc.output_text.len() as u64)
                    .saturating_add(tc.terminal_output.len() as u64);
            }
            _ => {}
        }
    }

    let est_conv = raw_conv_chars / 4;
    let est_think = (raw_think_chars / 4).max(snap.usage.reasoning_tokens);
    let est_tools = raw_tool_chars / 4;
    let est_sys_base = if snap.usage.cache_read_tokens > 0 {
        snap.usage.cache_read_tokens.min(used)
    } else {
        // Baseline system prompt + tool schemas when OMP cacheRead isn't reported yet
        3_200u64.saturating_add((snap.active_mcp_servers.iter().filter(|m| m.enabled).count() as u64) * 350)
    };

    let (sys_tok, conv_tok, think_tok, tool_tok) = if used == 0 {
        (0, 0, 0, 0)
    } else {
        let raw_sum = est_sys_base
            .saturating_add(est_conv)
            .saturating_add(est_think)
            .saturating_add(est_tools)
            .max(1);
        let scale = |v: u64| ((v as u128 * used as u128) / raw_sum as u128) as u64;
        let conv = scale(est_conv);
        let think = scale(est_think);
        let tools = scale(est_tools);
        let sys = used.saturating_sub(conv.saturating_add(think).saturating_add(tools));
        (sys, conv, think, tools)
    };

    let remaining = window.saturating_sub(used);
    let reserve_vis = if compaction_enabled {
        (reserve_tokens as u64).min(remaining)
    } else {
        0
    };
    let free_tok = remaining.saturating_sub(reserve_vis);

    let pct_of = |t: u64| (t as f64 / window as f64 * 100.0).clamp(0.0, 100.0) as f32;
    let mut slices = Vec::with_capacity(6);
    if sys_tok > 0 || used == 0 {
        let cached_detail = if snap.usage.cache_read_tokens >= 1_000_000 {
            Some(format!(
                "{:.1}M cached",
                snap.usage.cache_read_tokens as f64 / 1_000_000.0
            ))
        } else if snap.usage.cache_read_tokens >= 1_000 {
            Some(format!(
                "{:.0}k cached",
                snap.usage.cache_read_tokens as f64 / 1_000.0
            ))
        } else if snap.usage.cache_read_tokens > 0 {
            Some(format!("{} cached", snap.usage.cache_read_tokens))
        } else {
            None
        };
        slices.push(ContextSlice {
            label: "System, instructions & cache".to_string(),
            detail: cached_detail,
            tokens: sys_tok,
            percent: pct_of(sys_tok),
            role: ContextSliceRole::SystemAndCache,
        });
    }
    slices.push(ContextSlice {
        label: "Conversation messages".to_string(),
        detail: Some(format!("{turn_count} turn{}", if turn_count == 1 { "" } else { "s" })),
        tokens: conv_tok,
        percent: pct_of(conv_tok),
        role: ContextSliceRole::Conversation,
    });
    if think_tok > 0 {
        slices.push(ContextSlice {
            label: "Reasoning & thoughts".to_string(),
            detail: None,
            tokens: think_tok,
            percent: pct_of(think_tok),
            role: ContextSliceRole::Reasoning,
        });
    }
    if tool_tok > 0 || tool_count > 0 {
        slices.push(ContextSlice {
            label: "Tool calls & output".to_string(),
            detail: Some(format!("{tool_count} call{}", if tool_count == 1 { "" } else { "s" })),
            tokens: tool_tok,
            percent: pct_of(tool_tok),
            role: ContextSliceRole::Tools,
        });
    }
    if reserve_vis > 0 {
        slices.push(ContextSlice {
            label: "Compaction output reserve".to_string(),
            detail: None,
            tokens: reserve_vis,
            percent: pct_of(reserve_vis),
            role: ContextSliceRole::CompactionReserve,
        });
    }
    slices.push(ContextSlice {
        label: "Free headroom".to_string(),
        detail: None,
        tokens: free_tok,
        percent: pct_of(free_tok),
        role: ContextSliceRole::FreeSpace,
    });

    ContextBreakdown {
        used_tokens: used,
        context_window: window,
        used_percent: used_pct,
        tokens_before_auto_compact,
        auto_compact_label,
        slices,
    }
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
    fn applies_acp_streaming_updates_and_omp_single_underscore_mcp_tools() {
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
                "toolName": "mcp__layerfs_workspace_status",
                "title": "mcp__layerfs_workspace_status",
                "status": "in_progress",
                "rawOutput": { "details": { "serverName": "layerfs", "mcpToolName": "workspace_status" } }
            }
        });
        apply_acp_method(&mut st, "session/update", &mcp_tc, None);
        assert_eq!(st.items.len(), 3);
        match &st.items[2] {
            AgentTranscriptItem::Tool(tc) => {
                assert_eq!(tc.category, AgentToolCategory::Mcp);
                assert_eq!(tc.mcp_server.as_deref(), Some("layerfs"));
                assert_eq!(tc.mcp_tool.as_deref(), Some("workspace_status"));
                assert_eq!(tc.status, AgentToolStatus::Running);
            }
            other => panic!("expected tool card, got {other:?}"),
        }
    }

    #[test]
    fn extracts_live_subagent_workers_usage_compaction_and_elicitation() {
        let mut st = AgentTranscriptState::new(PathBuf::from("/tmp"), Vec::new());

        let task_update = json!({
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-task-1",
                "toolName": "task",
                "kind": "other",
                "status": "in_progress",
                "rawOutput": {
                    "details": {
                        "progress": [{
                            "id": "audit-1",
                            "agent": "scout",
                            "status": "running",
                            "description": "Audit ACP handlers",
                            "task": "Read agent.rs",
                            "resolvedModel": "gemini-4-neon",
                            "resolvedThinkingLevel": "high",
                            "completionPercent": 65,
                            "currentTool": "grep",
                            "currentToolArgs": "session/update",
                            "toolCount": 4,
                            "tokens": 12400,
                            "cost": 0.018,
                            "durationMs": 4200
                        }]
                    }
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &task_update, None);
        assert_eq!(st.subagents.len(), 1);
        assert_eq!(st.subagents[0].agent_role, "scout");
        assert_eq!(st.subagents[0].completion_percent, Some(65));
        assert_eq!(st.subagents[0].current_tool.as_deref(), Some("grep"));

        let usage = json!({
            "update": {
                "sessionUpdate": "usage_update",
                "size": 200000,
                "used": 64000,
                "cost": { "amount": 0.042, "currency": "USD" }
            }
        });
        apply_acp_method(&mut st, "session/update", &usage, None);
        assert_eq!(st.usage.context_percent(), 32);

        apply_acp_method(
            &mut st,
            "_omp/compaction/start",
            &json!({ "reason": "threshold", "action": "compact" }),
            None,
        );
        assert!(st.compaction.as_ref().is_some_and(|c| c.active));

        let elicit = json!({
            "message": "Choose workspace isolation mode",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "title": "Mode", "enum": ["LayerFS", "Direct"] }
                },
                "required": ["mode"]
            }
        });
        apply_acp_method(&mut st, "elicitation/create", &elicit, Some(&json!(99)));
        assert_eq!(st.status, AgentRunStatus::WaitingApproval);
        assert!(matches!(st.items.last(), Some(AgentTranscriptItem::Elicitation(e)) if e.fields.len() == 1));
    }

    #[test]
    fn computes_word_level_diff_spans_accurately() {
        let (old_s, new_s) = compute_word_diff("let mode = AgentMode::Cli;", "let mode = AgentMode::Acp;");
        assert!(old_s.iter().any(|s| s.changed && s.text == "Cli"));
        assert!(new_s.iter().any(|s| s.changed && s.text == "Acp"));
        assert!(old_s.iter().any(|s| !s.changed && s.text.contains("let mode")));
    }

    #[test]
    fn builds_cli_command_with_optional_resume() {
        assert_eq!(build_omp_cli_command(None, None), "omp");
        assert_eq!(
            build_omp_cli_command(Some(Path::new("/usr/local/bin/omp")), Some("abc-123")),
            "/usr/local/bin/omp --resume abc-123"
        );
    }

    #[test]
    fn parses_omp_models_and_session_jsonl_usage_accurately() {
        let models_json = r#"[
            {"selector": "google-ai-ultra/gemini-4-neon", "id": "gemini-4-neon", "contextWindow": 1048576},
            {"selector": "anthropic/claude-opus-4-6", "id": "claude-opus-4-6", "contextWindow": 200000}
        ]"#;
        let map = parse_omp_models_context_windows(models_json);
        assert_eq!(map.get("google-ai-ultra/gemini-4-neon"), Some(&1_048_576));
        assert_eq!(map.get("claude-opus-4-6"), Some(&200_000));

        let jsonl = r#"{"type":"session","id":"s1"}
{"type":"message","message":{"role":"assistant","usage":{"input":10000,"output":200,"cacheRead":0,"cacheWrite":0,"totalTokens":10200,"reasoningTokens":80,"cost":{"total":0.03}}}}
{"type":"message","message":{"role":"assistant","usage":{"input":2000,"output":500,"cacheRead":9500,"cacheWrite":0,"totalTokens":12000,"reasoningTokens":120,"cost":{"total":0.02}}}}
{"type":"message","message":{"role":"assistant","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"total":0}}}}"#;
        let u = parse_omp_session_jsonl_usage_str(jsonl);
        assert_eq!(u.context_tokens, 12_000);
        assert_eq!(u.input_tokens, 12_000);
        assert_eq!(u.output_tokens, 700);
        assert_eq!(u.cache_read_tokens, 9_500);
        assert_eq!(u.reasoning_tokens, 200);
        assert!((u.cost_usd - 0.05).abs() < 1e-6);
    }

    #[test]
    fn parses_omp_shell_invocations_and_ignores_cli_utilities() {
        assert_eq!(
            parse_omp_shell_invocation("omp"),
            Some(OmpShellLaunch {
                initial_prompt: None,
                resume_session_id: None
            })
        );
        assert_eq!(
            parse_omp_shell_invocation("  omp --resume sess-42 "),
            Some(OmpShellLaunch {
                initial_prompt: None,
                resume_session_id: Some("sess-42".into())
            })
        );
        assert_eq!(
            parse_omp_shell_invocation("omp \"explain this repo\""),
            Some(OmpShellLaunch {
                initial_prompt: Some("explain this repo".into()),
                resume_session_id: None
            })
        );
        assert_eq!(parse_omp_shell_invocation("omp --help"), None);
        assert_eq!(parse_omp_shell_invocation("omp --mode acp"), None);
        assert_eq!(parse_omp_shell_invocation("omp agents unpack"), None);
        assert_eq!(parse_omp_shell_invocation("omp | cat"), None);
        assert_eq!(parse_omp_shell_invocation("which omp"), None);
    }

    #[test]
    fn computes_stacked_context_breakdown_with_auto_compact_headroom() {
        let mut st = AgentTranscriptState::new(PathBuf::from("/tmp/demo"), Vec::new());
        st.usage.context_window = 1_000_000;
        st.usage.context_tokens = 120_000;
        st.usage.cache_read_tokens = 40_000;
        st.usage.reasoning_tokens = 15_000;
        st.items.push(AgentTranscriptItem::User {
            id: "u1".into(),
            text: "Explain the architecture of this crate.".into(),
            timestamp_ms: 1,
        });
        st.items.push(AgentTranscriptItem::Assistant {
            id: "a1".into(),
            text: "Here is a complete overview of the crate modules.".repeat(80),
        });

        let bd = compute_context_breakdown(&st, true, 40, 16_384);
        assert_eq!(bd.used_tokens, 120_000);
        assert_eq!(bd.context_window, 1_000_000);
        assert!((bd.used_percent - 12.0).abs() < 0.01);
        assert_eq!(bd.auto_compact_label.as_deref(), Some("40%"));
        assert_eq!(bd.tokens_before_auto_compact, Some(280_000));
        let sum_all: u64 = bd.slices.iter().map(|s| s.tokens).sum();
        assert_eq!(sum_all, 1_000_000);
        assert!(bd.slices.iter().any(|s| s.role == ContextSliceRole::SystemAndCache));
        assert!(bd.slices.iter().any(|s| s.role == ContextSliceRole::CompactionReserve));
        assert!(bd.slices.iter().any(|s| s.role == ContextSliceRole::FreeSpace));
    }

    #[test]
    fn extracts_phase_grouped_plan_entries_from_omp_todo_tool() {
        let mut st = AgentTranscriptState::new(PathBuf::from("/tmp/demo"), Vec::new());
        let update = json!({
            "sessionId": "s-todo",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-todo-1",
                "toolName": "todo_write",
                "title": "Update todo list",
                "status": "completed",
                "rawOutput": {
                    "details": {
                        "phases": [
                            {
                                "name": "Investigation",
                                "tasks": [
                                    {"id": "task-1", "content": "Inspect scroll handle", "status": "completed"},
                                    {"id": "task-2", "content": "Trace OMP todo schema", "status": "in_progress", "notes": "Checking details.phases"}
                                ]
                            },
                            {
                                "name": "Verification",
                                "tasks": [
                                    {"id": "task-3", "content": "Run cargo test", "status": "pending"},
                                    {"id": "task-4", "content": "Old workaround", "status": "abandoned"}
                                ]
                            }
                        ]
                    }
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &update, None);
        assert_eq!(st.plan.len(), 4);
        assert_eq!(st.plan[0].phase_and_label(), (Some("Investigation"), "Inspect scroll handle"));
        assert!(st.plan[0].is_completed());
        assert!(st.plan[1].is_in_progress());
        assert_eq!(st.plan[1].notes.as_deref(), Some("Checking details.phases"));
        assert!(st.plan[3].is_skipped());
    }
}
