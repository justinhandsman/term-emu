use crate::agent_backends::{
    ClaudeWire, CodexWire, PiWire, apply_claude_stream_json_line, apply_codex_notification,
    apply_codex_response, apply_pi_rpc_line, infer_known_context_window, spawn_claude_process,
    spawn_codex_process, spawn_pi_process, spawn_stderr_watcher,
};
use crate::omp_usage::{parse_iso8601_unix_secs, resolve_omp_sessions_dir};
use crate::sandbox::{
    AgentSandboxPolicy, build_emu_launch_command, build_omp_config_overlay_yaml,
    build_omp_launch_command,
};
use crate::settings::{AgentPermissionMode, AgentSandboxMode, CustomMcpServer};
use crate::terminal::now_unix_ms;
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use uuid::Uuid;

// ── Supported Coding Agent Backends ──────────────────────────────────────────

/// Coding agent backends supported inside TermEmu's unified visual agent surface.
/// First-party `Emu` plus secondary backends all share the exact same
/// `AgentTranscriptState` and GPUI rendering pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    #[default]
    Emu,
    Omp,
    ClaudeCode,
    Antigravity,
    Codex,
    Pi,
}

impl AgentKind {
    pub const ALL: &[Self] = &[
        Self::Emu,
        Self::Omp,
        Self::ClaudeCode,
        Self::Antigravity,
        Self::Codex,
        Self::Pi,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Emu => "Emu",
            Self::Omp => "OMP",
            Self::ClaudeCode => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Codex => "Codex",
            Self::Pi => "Pi",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::Emu => "emu",
            Self::Omp => "omp",
            Self::ClaudeCode => "claude",
            Self::Antigravity => "agy",
            Self::Codex => "codex",
            Self::Pi => "pi",
        }
    }

    pub fn pane_title(self) -> &'static str {
        match self {
            Self::Emu => "Emu Agent",
            Self::Omp => "OMP Agent",
            Self::ClaudeCode => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Codex => "Codex",
            Self::Pi => "Pi",
        }
    }

    pub fn cli_binary_name(self) -> &'static str {
        match self {
            Self::Emu => "emu",
            Self::Omp => "omp",
            Self::ClaudeCode => "claude",
            Self::Antigravity => "agy",
            Self::Codex => "codex",
            Self::Pi => "pi",
        }
    }

    pub fn protocol_label(self) -> &'static str {
        match self {
            Self::Emu => "ACP",
            Self::Omp => "ACP",
            Self::ClaudeCode => "Stream",
            Self::Antigravity => "ACP",
            Self::Codex => "App Server",
            Self::Pi => "RPC",
        }
    }

    /// Key matched by `term_app::provider_assets::provider_icon_path`.
    pub fn brand_icon_key(self) -> &'static str {
        match self {
            Self::Emu => "emu",
            Self::Omp => "omp",
            Self::ClaudeCode => "anthropic",
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::Pi => "pi",
        }
    }

    pub fn accent_hex(self) -> u32 {
        match self {
            Self::Emu => 0x38BDF8,
            Self::Omp => 0x8AC5BD,
            Self::ClaudeCode => 0xE89B6C,
            Self::Antigravity => 0x60A5FA,
            Self::Codex => 0x34D399,
            Self::Pi => 0xC084FC,
        }
    }

    /// Fallback `(model_id, display_label)` shown only while the backend is still
    /// completing its startup handshake before reporting its active model.
    pub fn default_model_placeholder(self) -> (&'static str, &'static str) {
        match self {
            Self::Emu => ("anthropic/claude-sonnet-4-5", "Emu Default"),
            Self::Omp => ("google-ai-ultra/gemini-4-neon", "OMP Default"),
            Self::ClaudeCode => ("anthropic/claude", "Claude"),
            Self::Antigravity => ("google/gemini", "Antigravity"),
            Self::Codex => ("openai-codex/gpt", "Codex"),
            Self::Pi => ("pi/default", "Pi Model"),
        }
    }

    pub fn install_hint(self) -> &'static str {
        match self {
            Self::Emu => "Emu is bundled inside TermEmu.app or built via `cargo build -p emu_cli`; configure its path in Settings → Agent.",
            Self::Omp => "Install OMP or configure its path in Settings → Agent.",
            Self::ClaudeCode => "Install Claude Code (`claude`) or configure its path in Settings → Agent.",
            Self::Antigravity => "Install Antigravity CLI (`agy`) or configure its path in Settings → Agent.",
            Self::Codex => "Install OpenAI Codex CLI (`codex`) or configure its path in Settings → Agent.",
            Self::Pi => "Install Pi (`pi`) or configure its path in Settings → Agent.",
        }
    }

    /// Interactive terminal command that performs browser/OAuth sign-in for this agent.
    pub fn login_command(self) -> &'static str {
        match self {
            Self::Emu => "emu login",
            Self::ClaudeCode => "claude auth login",
            Self::Codex => "codex login",
            Self::Omp => "omp login",
            Self::Antigravity => "agy login",
            Self::Pi => "pi auth login anthropic",
        }
    }

    /// Primary API key environment variable for this agent.
    pub fn primary_api_key_env(self) -> &'static str {
        match self {
            Self::Emu => "ANTHROPIC_API_KEY",
            Self::ClaudeCode => "ANTHROPIC_API_KEY",
            Self::Codex => "OPENAI_API_KEY",
            Self::Omp => "ANTHROPIC_API_KEY",
            Self::Antigravity => "GEMINI_API_KEY",
            Self::Pi => "ANTHROPIC_API_KEY",
        }
    }

    /// Selectable `(ENV_VAR, display_label)` options shown in the agent's Auth & API Key popover.
    pub fn supported_api_key_envs(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Emu => &[
                ("ANTHROPIC_API_KEY", "Anthropic"),
                ("OPENAI_API_KEY", "OpenAI"),
                ("GEMINI_API_KEY", "Gemini"),
                ("OPENROUTER_API_KEY", "OpenRouter"),
                ("XAI_API_KEY", "xAI"),
                ("DEEPSEEK_API_KEY", "DeepSeek"),
                ("GROQ_API_KEY", "Groq"),
                ("MISTRAL_API_KEY", "Mistral"),
            ],
            Self::ClaudeCode => &[("ANTHROPIC_API_KEY", "Anthropic")],
            Self::Codex => &[("OPENAI_API_KEY", "OpenAI")],
            Self::Antigravity => &[("GEMINI_API_KEY", "Gemini")],
            Self::Omp | Self::Pi => &[
                ("ANTHROPIC_API_KEY", "Anthropic"),
                ("OPENAI_API_KEY", "OpenAI"),
                ("GEMINI_API_KEY", "Gemini"),
                ("OPENROUTER_API_KEY", "OpenRouter"),
            ],
        }
    }

    /// Placeholder text for an API key environment variable input.
    pub fn api_key_placeholder(env_var: &str) -> &'static str {
        match env_var {
            "ANTHROPIC_API_KEY" | "ANTHROPIC_AUTH_TOKEN" | "ANTHROPIC_OAUTH_TOKEN" => {
                "sk-ant-api03-…"
            }
            "OPENAI_API_KEY" => "sk-proj-…",
            "GEMINI_API_KEY" | "GOOGLE_API_KEY" => "AIza…",
            "OPENROUTER_API_KEY" => "sk-or-v1-…",
            _ => "Paste API key…",
        }
    }

    /// Maps an OSC/process-detected agent label (from `osc::detect_agent_name`) to `AgentKind`.
    pub fn from_detected_name(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "emu" => Some(Self::Emu),
            "omp" | "oh-my-pi" => Some(Self::Omp),
            "claude" | "claude code" | "claude-code" => Some(Self::ClaudeCode),
            "agy" | "antigravity" | "antigravity-cli" => Some(Self::Antigravity),
            "codex" | "openai codex" => Some(Self::Codex),
            "pi" | "pi-coding-agent" => Some(Self::Pi),
            _ => None,
        }
    }
}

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

/// Discovers MCP servers from project configs, OMP user config, imported third-party
/// configs (Claude/Antigravity — opt-in so desktop-app MCPs like FigCraft don't auto-launch),
/// and user-defined custom servers in TermEmu settings.
pub fn discover_mcp_servers(
    project_root: Option<&Path>,
    custom: &[CustomMcpServer],
    disabled: &[String],
) -> Vec<McpServerEntry> {
    discover_mcp_servers_with_enabled(project_root, custom, disabled, &[])
}

pub fn discover_mcp_servers_with_enabled(
    project_root: Option<&Path>,
    custom: &[CustomMcpServer],
    disabled: &[String],
    enabled_external: &[String],
) -> Vec<McpServerEntry> {
    let disabled_set: HashSet<String> = disabled
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let enabled_ext_set: HashSet<String> = enabled_external
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    // (path, source label, scope, opt_in_external)
    let mut candidates: Vec<(PathBuf, String, McpConfigScope, bool)> = Vec::new();

    if let Some(root) = project_root {
        candidates.push((
            root.join(".mcp.json"),
            ".mcp.json".to_string(),
            McpConfigScope::Project,
            false,
        ));
        candidates.push((
            root.join(".omp").join("mcp.json"),
            ".omp/mcp.json".to_string(),
            McpConfigScope::Project,
            false,
        ));
    }

    if let Some(home) = dirs::home_dir() {
        candidates.push((
            home.join(".omp").join("agent").join("mcp.json"),
            "~/.omp/agent/mcp.json".to_string(),
            McpConfigScope::User,
            false,
        ));
        // Third-party app configs are discovered for convenience in the MCP drawer,
        // but stay disabled until explicitly enabled in TermEmu so servers like
        // figcraft-mcp never auto-launch external desktop apps on OMP startup.
        candidates.push((
            home.join(".claude.json"),
            "~/.claude.json".to_string(),
            McpConfigScope::User,
            true,
        ));
        candidates.push((
            home.join(".config")
                .join("claude")
                .join("claude_desktop_config.json"),
            "~/.config/claude/claude_desktop_config.json".to_string(),
            McpConfigScope::User,
            true,
        ));
        candidates.push((
            home.join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
            "~/Library/Application Support/Claude/claude_desktop_config.json".to_string(),
            McpConfigScope::User,
            true,
        ));
        candidates.push((
            home.join(".gemini")
                .join("antigravity")
                .join("mcp_config.json"),
            "~/.gemini/antigravity/mcp_config.json".to_string(),
            McpConfigScope::User,
            true,
        ));
        candidates.push((
            home.join(".pi").join("agent").join("mcp.json"),
            "~/.pi/agent/mcp.json".to_string(),
            McpConfigScope::User,
            true,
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

    for (path, source, scope, opt_in_external) in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for mut entry in parse_mcp_config_json(&raw, &source, scope) {
            let key = entry.name.to_ascii_lowercase();
            if seen.insert(key.clone()) {
                if disabled_set.contains(&key) {
                    entry.enabled = false;
                } else if opt_in_external {
                    entry.enabled = entry.enabled && enabled_ext_set.contains(&key);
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
    encode_acp_mcp_servers_filtered(servers, true, true)
}

/// Serializes enabled `McpServerEntry` items for ACP, filtering HTTP/SSE transports
/// according to the target ACP server's advertised `mcpCapabilities`.
pub fn encode_acp_mcp_servers_filtered(
    servers: &[McpServerEntry],
    allow_http: bool,
    allow_sse: bool,
) -> Vec<Value> {
    servers
        .iter()
        .filter(|s| s.enabled)
        .filter_map(|s| match &s.transport {
            McpTransport::Stdio { command, args } => Some(json!({
                "name": s.name,
                "command": command,
                "args": args,
                "env": []
            })),
            McpTransport::Http { url } if allow_http => Some(json!({
                "type": "http",
                "name": s.name,
                "url": url,
                "headers": []
            })),
            McpTransport::Sse { url } if allow_sse => Some(json!({
                "type": "sse",
                "name": s.name,
                "url": url,
                "headers": []
            })),
            _ => None,
        })
        .collect()
}

// ── Multi-Agent Binary Resolution, Shell Interception & CLI Command Builder ──

pub fn resolve_omp_binary(override_path: Option<&str>) -> Option<PathBuf> {
    resolve_agent_binary(AgentKind::Omp, override_path)
}

/// Locates the executable binary for any of the 5 supported coding agents
/// (`omp`, `claude`, `agy`/`antigravity`, `codex`, `pi`), honoring an explicit
/// override, `$PATH`, standard package manager directories, and Node/NVM installs.
pub fn resolve_agent_binary(kind: AgentKind, override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = override_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return Some(p);
        }
    }

    // First-party `emu` prefers the sibling binary bundled beside `term-emu`
    // (inside `TermEmu.app/Contents/MacOS/emu` or Cargo `target/{debug,release}/emu`).
    if kind == AgentKind::Emu {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let sibling = dir.join("emu");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
        let app_bundle = PathBuf::from("/Applications/TermEmu.app/Contents/MacOS/emu");
        if app_bundle.is_file() {
            return Some(app_bundle);
        }
    }

    let names: &[&str] = match kind {
        AgentKind::Emu => &["emu"],
        AgentKind::Omp => &["omp"],
        AgentKind::ClaudeCode => &["claude"],
        AgentKind::Antigravity => &["agy", "antigravity"],
        AgentKind::Codex => &["codex"],
        AgentKind::Pi => &["pi"],
    };

    if let Some(path_var) = std::env::var_os("PATH") {
        for name in names {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let mut fallback_dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        match kind {
            AgentKind::Emu => {
                fallback_dirs.push(home.join(".cargo").join("bin"));
            }
            AgentKind::Omp => {
                fallback_dirs.push(
                    home.join("Library")
                        .join("Application Support")
                        .join("Tern")
                        .join("omp")
                        .join("bin"),
                );
                fallback_dirs.push(home.join(".omp").join("bin"));
            }
            AgentKind::ClaudeCode => {
                fallback_dirs.push(home.join(".claude").join("local"));
            }
            AgentKind::Antigravity => {
                fallback_dirs.push(home.join(".gemini").join("antigravity-cli").join("bin"));
            }
            AgentKind::Codex => {
                fallback_dirs.push(home.join(".cargo").join("bin"));
                fallback_dirs.push(PathBuf::from("/Applications/Codex.app/Contents/Resources"));
            }
            AgentKind::Pi => {}
        }
        fallback_dirs.push(home.join(".local").join("bin"));
        fallback_dirs.push(home.join(".npm-global").join("bin"));
        fallback_dirs.push(home.join(".bun").join("bin"));
        fallback_dirs.push(home.join(".volta").join("bin"));
        fallback_dirs.push(home.join(".asdf").join("shims"));
        fallback_dirs.push(home.join(".fnm").join("current").join("bin"));

        // Scan versioned local Node/NVM installs so macOS GUI launches find npm-installed CLIs.
        for parent in [home.join(".local"), home.join(".nvm").join("versions").join("node")] {
            if let Ok(entries) = fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let bin_dir = entry.path().join("bin");
                    if bin_dir.is_dir() {
                        fallback_dirs.push(bin_dir);
                    }
                }
            }
        }
    }
    fallback_dirs.push(PathBuf::from("/opt/homebrew/bin"));
    fallback_dirs.push(PathBuf::from("/usr/local/bin"));

    for name in names {
        for dir in &fallback_dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Parsed intent when a user types `omp`, `claude`, `agy`/`antigravity`, `codex`,
/// or `pi` at a normal shell prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentShellLaunch {
    pub agent: AgentKind,
    pub initial_prompt: Option<String>,
    pub resume_session_id: Option<String>,
    pub continue_latest: bool,
}

/// Detects whether a typed shell command invokes an interactive coding agent
/// (`omp`, `claude`, `agy`/`antigravity`, `codex`, `pi`) so TermEmu can open its
/// unified visual agent surface when `AgentInterfaceMode::AcpFrontend` is enabled.
/// Utility invocations (`--help`, `--version`, `--print`, subcommands like `mcp`/`auth`/
/// `config`/`exec`/`acp`, pipelines, or chained commands) return `None` and run normally
/// inside the terminal shell.
pub fn parse_agent_shell_invocation(raw_line: &str) -> Option<AgentShellLaunch> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty()
        || trimmed.contains(['|', ';', '&', '>', '<', '`', '\n', '\r'])
    {
        return None;
    }

    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?;
    let basename = cmd.rsplit('/').next().unwrap_or(cmd);
    let agent = match basename {
        "emu" => AgentKind::Emu,
        "omp" => AgentKind::Omp,
        "claude" => AgentKind::ClaudeCode,
        "agy" | "antigravity" => AgentKind::Antigravity,
        "codex" => AgentKind::Codex,
        "pi" => AgentKind::Pi,
        _ => return None,
    };

    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return Some(AgentShellLaunch {
            agent,
            initial_prompt: None,
            resume_session_id: None,
            continue_latest: false,
        });
    }

    let first = rest[0];
    let is_utility_subcmd = match agent {
        AgentKind::Emu => matches!(
            first,
            "ask" | "acp" | "login" | "logout" | "auth" | "models" | "session" | "sessions"
                | "config" | "mcp" | "skills" | "doctor" | "usage" | "help" | "-h" | "--help"
                | "-v" | "-V" | "--version" | "--tui" | "-p" | "--print"
        ),
        AgentKind::Omp => matches!(
            first,
            "agents" | "auth" | "login" | "logout" | "config" | "update" | "upgrade" | "mcp"
                | "skills" | "sessions" | "models" | "help" | "-h" | "--help" | "-v"
                | "--version" | "-p" | "--print"
        ),
        AgentKind::ClaudeCode => matches!(
            first,
            "mcp" | "config" | "update" | "upgrade" | "doctor" | "install" | "setup-token"
                | "login" | "logout" | "auth" | "plugin" | "plugins" | "migrate-installer"
                | "help" | "-h" | "--help" | "-v" | "--version" | "-p" | "--print"
        ),
        AgentKind::Antigravity => matches!(
            first,
            "acp" | "agent" | "agents" | "agentview" | "changelog" | "conversations" | "help"
                | "install" | "login" | "logout" | "mcp" | "mic-serve" | "models" | "plugin"
                | "plugins" | "remote-control" | "server" | "update" | "usage" | "-h" | "--help"
                | "-v" | "--version" | "-p" | "--print" | "--prompt" | "--hub"
        ),
        AgentKind::Codex => matches!(
            first,
            "exec" | "e" | "app-server" | "mcp" | "mcp-server" | "login" | "logout" | "auth"
                | "completion" | "sandbox" | "debug" | "apply" | "a" | "cloud" | "features"
                | "fork" | "help" | "-h" | "--help" | "-V" | "-v" | "--version"
        ),
        AgentKind::Pi => matches!(
            first,
            "install" | "remove" | "uninstall" | "update" | "list" | "config" | "auth" | "mcp"
                | "help" | "-h" | "--help" | "-v" | "--version" | "-p" | "--print" | "--export"
                | "--list-models"
        ),
    };
    if is_utility_subcmd {
        return None;
    }

    let mut resume_session_id: Option<String> = None;
    let mut continue_latest = false;
    let mut prompt_tokens: Vec<&str> = Vec::new();
    let mut i = 0;

    // Codex uses `codex resume <session-id> [prompt...]` as a subcommand.
    if agent == AgentKind::Codex && first == "resume" {
        if let Some(val) = rest.get(1)
            && !val.starts_with('-')
        {
            resume_session_id = Some((*val).to_string());
            i = 2;
        } else {
            return None;
        }
    }

    while i < rest.len() {
        let tok = rest[i];
        if (tok == "-c" || tok == "--continue") && agent != AgentKind::Codex {
            continue_latest = true;
            i += 1;
            continue;
        }
        if matches!(
            tok,
            "-r" | "--resume" | "--session" | "--session-id" | "--conversation"
        ) {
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
            .or_else(|| tok.strip_prefix("--session-id="))
            .or_else(|| tok.strip_prefix("--conversation="))
        {
            if !val.trim().is_empty() {
                resume_session_id = Some(val.trim().to_string());
            }
            i += 1;
            continue;
        }
        if agent == AgentKind::Antigravity && (tok == "-i" || tok == "--prompt-interactive") {
            if let Some(val) = rest.get(i + 1) {
                prompt_tokens.push(val);
                i += 2;
                continue;
            }
            return None;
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

    Some(AgentShellLaunch {
        agent,
        initial_prompt,
        resume_session_id,
        continue_latest,
    })
}

/// Builds a shell-safe interactive CLI command for any of the 5 supported coding agents,
/// optionally resuming a session ID for seamless Visual ⇄ CLI handoff.
pub fn build_agent_cli_command(
    kind: AgentKind,
    binary: Option<&Path>,
    session_id: Option<&str>,
) -> String {
    build_agent_cli_command_with_mcp(kind, binary, session_id, None)
}

pub fn build_agent_cli_command_with_mcp(
    kind: AgentKind,
    binary: Option<&Path>,
    session_id: Option<&str>,
    enabled_mcp_names: Option<&[String]>,
) -> String {
    let mut cmd = binary
        .map(|p| shell_quote(&p.to_string_lossy()))
        .unwrap_or_else(|| kind.cli_binary_name().to_string());
    if kind == AgentKind::Omp
        && let Some(names) = enabled_mcp_names
    {
        let only = if names.is_empty() {
            "__none__".to_string()
        } else {
            names.join(",")
        };
        cmd.push_str(&format!(" --only-mcp {}", shell_quote(&only)));
    }
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        let q = shell_quote(sid);
        match kind {
            AgentKind::Emu => {
                cmd.push_str(&format!(" --session {q}"));
            }
            AgentKind::Omp | AgentKind::ClaudeCode | AgentKind::Antigravity => {
                cmd.push_str(&format!(" --resume {q}"));
            }
            AgentKind::Codex => {
                cmd.push_str(&format!(" resume {q}"));
            }
            AgentKind::Pi => {
                cmd.push_str(&format!(" --session {q}"));
            }
        }
    }
    cmd
}

/// Builds a shell-safe interactive CLI command to launch `omp` in a Terminal pane,
/// optionally resuming an ACP session ID for seamless ACP ⇄ CLI handoff.
pub fn build_omp_cli_command(omp_binary: Option<&Path>, session_id: Option<&str>) -> String {
    build_agent_cli_command_with_mcp(AgentKind::Omp, omp_binary, session_id, None)
}

pub fn build_omp_cli_command_with_mcp(
    omp_binary: Option<&Path>,
    session_id: Option<&str>,
    enabled_mcp_names: Option<&[String]>,
) -> String {
    build_agent_cli_command_with_mcp(AgentKind::Omp, omp_binary, session_id, enabled_mcp_names)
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

/// Maximum line byte length eligible for word-level diff emphasis (Tern-inspired bound).
pub const EMPHASIS_MAX_BYTES: usize = 1000;

fn unemphasized_word_diff(old_line: &str, new_line: &str) -> (Vec<WordDiffSpan>, Vec<WordDiffSpan>) {
    let old_spans = if old_line.is_empty() {
        Vec::new()
    } else {
        vec![WordDiffSpan {
            text: old_line.to_string(),
            changed: false,
        }]
    };
    let new_spans = if new_line.is_empty() {
        Vec::new()
    } else {
        vec![WordDiffSpan {
            text: new_line.to_string(),
            changed: false,
        }]
    };
    (old_spans, new_spans)
}

#[inline]
fn is_whitespace_token(tok: &str) -> bool {
    tok.bytes().all(|b| b.is_ascii_whitespace()) && !tok.is_empty()
        || tok.chars().all(char::is_whitespace)
}

/// Computes bounded inline word-level highlight spans between a removed and an added line.
///
/// Bounded optimizations (inspired by Tern's `lib/diff/src/lib.rs`):
/// - Bails immediately with unemphasized spans if either line exceeds `EMPHASIS_MAX_BYTES` (1000 B)
///   or is blank.
/// - Trims exact common token prefix and suffix before running LCS/DP so tiny inline edits on
///   long lines run in O(edit) instead of O(N×M).
/// - Suppresses noisy word-level emphasis when `< 1/3` of total non-whitespace word bytes are
///   preserved (`3 * kept_bytes < total_bytes`).
pub fn compute_word_diff(old_line: &str, new_line: &str) -> (Vec<WordDiffSpan>, Vec<WordDiffSpan>) {
    if old_line.len() > EMPHASIS_MAX_BYTES
        || new_line.len() > EMPHASIS_MAX_BYTES
        || old_line.trim().is_empty()
        || new_line.trim().is_empty()
        || old_line == new_line
    {
        return unemphasized_word_diff(old_line, new_line);
    }

    let old_toks = split_diff_tokens(old_line);
    let new_toks = split_diff_tokens(new_line);

    // 1. Trim exact common token prefix and suffix before LCS/DP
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

    let old_mid_end = old_toks.len() - suffix;
    let new_mid_end = new_toks.len() - suffix;
    let old_mid = &old_toks[prefix..old_mid_end];
    let new_mid = &new_toks[prefix..new_mid_end];

    let mut old_kept = vec![false; old_mid.len()];
    let mut new_kept = vec![false; new_mid.len()];

    // 2. Run token-level LCS/DP ONLY on the trimmed middle slice when both sides have >= 2 tokens
    let m = old_mid.len();
    let n = new_mid.len();
    if m > 1 && n > 1 {
        const MAX_DP_CELLS: usize = 65_536;
        if m.saturating_mul(n) > MAX_DP_CELLS {
            return unemphasized_word_diff(old_line, new_line);
        }
        let cols = n + 1;
        let mut dp = vec![0u16; (m + 1) * cols];
        for i in (0..m).rev() {
            let row = i * cols;
            let next_row = (i + 1) * cols;
            for j in (0..n).rev() {
                dp[row + j] = if old_mid[i] == new_mid[j] {
                    dp[next_row + j + 1].saturating_add(1)
                } else {
                    dp[next_row + j].max(dp[row + j + 1])
                };
            }
        }
        let mut i = 0;
        let mut j = 0;
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                old_kept[i] = true;
                new_kept[j] = true;
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }

    // 3. Suppress noisy emphasis when < 1/3 of total word bytes are preserved
    let word_bytes = |tok: &str| -> usize {
        if is_whitespace_token(tok) {
            0
        } else {
            tok.len()
        }
    };
    let mut kept_bytes = 0usize;
    let mut total_bytes = 0usize;
    for (idx, tok) in old_toks.iter().enumerate() {
        let w = word_bytes(tok);
        total_bytes += w;
        if idx < prefix || idx >= old_mid_end || old_kept[idx - prefix] {
            kept_bytes += w;
        }
    }
    for (idx, tok) in new_toks.iter().enumerate() {
        let w = word_bytes(tok);
        total_bytes += w;
        if idx < prefix || idx >= new_mid_end || new_kept[idx - prefix] {
            kept_bytes += w;
        }
    }

    if total_bytes == 0 || 3 * kept_bytes < total_bytes {
        return unemphasized_word_diff(old_line, new_line);
    }

    // 4. Coalesce consecutive tokens sharing the same `changed` flag into compact spans
    let build = |toks: &[&str], mid_end: usize, mid_kept: &[bool]| -> Vec<WordDiffSpan> {
        let mut spans: Vec<WordDiffSpan> = Vec::new();
        for (idx, tok) in toks.iter().enumerate() {
            let changed = idx >= prefix && idx < mid_end && !mid_kept[idx - prefix];
            if let Some(last) = spans.last_mut()
                && last.changed == changed
            {
                last.text.push_str(tok);
            } else {
                spans.push(WordDiffSpan {
                    text: (*tok).to_string(),
                    changed,
                });
            }
        }
        spans
    };

    (
        build(&old_toks, old_mid_end, &old_kept),
        build(&new_toks, new_mid_end, &new_kept),
    )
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
        let old_count = self.old_text.lines().count();
        let new_count = self.new_text.lines().count();
        let prefix = self
            .old_text
            .lines()
            .zip(self.new_text.lines())
            .take_while(|(a, b)| a == b)
            .count();
        let max_suffix = old_count.min(new_count).saturating_sub(prefix);
        let suffix = self
            .old_text
            .lines()
            .rev()
            .zip(self.new_text.lines().rev())
            .take(max_suffix)
            .take_while(|(a, b)| a == b)
            .count();
        let removed = old_count.saturating_sub(prefix + suffix);
        let added = new_count.saturating_sub(prefix + suffix);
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
    pub tokens_after: Option<u64>,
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

/// Maximum encoded file size accepted for a single image attachment (20 MiB).
pub const MAX_IMAGE_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentImageAttachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    /// Raw image bytes (PNG/JPEG/WebP/GIF) kept for UI thumbnail decoding.
    pub bytes: Vec<u8>,
    /// RFC 4648 base64 payload sent to ACP (`type: "image"`).
    pub data_base64: String,
}

impl AgentImageAttachment {
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
}

/// Encodes raw bytes as standard RFC 4648 base64 (no line breaks).
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Decodes standard RFC 4648 base64 (ignoring ASCII whitespace) into raw bytes.
pub fn decode_base64_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let v = val(b)?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Detects an image MIME type from magic bytes first, falling back to file extension.
pub fn detect_image_mime_type(bytes: &[u8], path: Option<&Path>) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 2 && &bytes[..2] == b"BM" {
        return Some("image/bmp");
    }
    if bytes.len() >= 4
        && ((&bytes[..4] == b"II*\0") || (&bytes[..4] == b"MM\0*"))
    {
        return Some("image/tiff");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if matches!(brand, b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1") {
            return Some("image/heic");
        }
    }
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        "tif" | "tiff" => Some("image/tiff"),
        "heic" | "heif" => Some("image/heic"),
        _ => None,
    }
}

fn is_vision_native_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif")
}

#[cfg(target_os = "macos")]
fn convert_image_to_png_macos(bytes: &[u8], ext_hint: &str) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("termemu-img-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).ok()?;
    let in_path = dir.join(format!("in.{ext_hint}"));
    let out_path = dir.join("out.png");
    let res = (|| {
        fs::write(&in_path, bytes).ok()?;
        let status = Command::new("/usr/bin/sips")
            .args(["-s", "format", "png"])
            .arg(&in_path)
            .arg("--out")
            .arg(&out_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        if !status.success() {
            return None;
        }
        fs::read(&out_path).ok()
    })();
    let _ = fs::remove_dir_all(&dir);
    res
}

fn normalize_image_for_vision(
    mime: &str,
    bytes: Vec<u8>,
    ext_hint: &str,
) -> Result<(String, Vec<u8>)> {
    if is_vision_native_mime(mime) {
        return Ok((mime.to_string(), bytes));
    }
    #[cfg(target_os = "macos")]
    {
        if matches!(mime, "image/tiff" | "image/bmp" | "image/heic" | "image/heif")
            && let Some(png_bytes) = convert_image_to_png_macos(&bytes, ext_hint)
            && !png_bytes.is_empty()
        {
            if png_bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                bail!("Converted PNG exceeds 20 MB limit");
            }
            return Ok(("image/png".to_string(), png_bytes));
        }
    }
    let _ = ext_hint;
    bail!("Unsupported image format ({mime}). Use PNG, JPEG, WebP, or GIF.")
}

/// Builds an `AgentImageAttachment` from raw in-memory bytes (e.g. clipboard image).
pub fn image_attachment_from_bytes(
    name: String,
    mime_hint: Option<&str>,
    bytes: Vec<u8>,
) -> Result<AgentImageAttachment> {
    if bytes.is_empty() {
        bail!("Image is empty");
    }
    if bytes.len() > MAX_IMAGE_ATTACHMENT_BYTES {
        bail!(
            "Image is too large ({:.1} MB, max 20 MB)",
            bytes.len() as f64 / (1024.0 * 1024.0)
        );
    }
    let detected = detect_image_mime_type(&bytes, None).or(mime_hint);
    let Some(mime) = detected else {
        bail!("Unsupported image format. Use PNG, JPEG, WebP, or GIF.");
    };
    let ext_hint = match mime {
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        "image/heic" | "image/heif" => "heic",
        _ => "png",
    };
    let (final_mime, final_bytes) = normalize_image_for_vision(mime, bytes, ext_hint)?;
    let data_base64 = encode_base64(&final_bytes);
    Ok(AgentImageAttachment {
        id: Uuid::new_v4().to_string(),
        name,
        mime_type: final_mime,
        bytes: final_bytes,
        data_base64,
    })
}

/// Loads an image file from disk as an `AgentImageAttachment`.
pub fn load_image_attachment_from_path(path: &Path) -> Result<AgentImageAttachment> {
    let meta = fs::metadata(path)
        .with_context(|| format!("Cannot read {}", path.display()))?;
    if !meta.is_file() {
        bail!("{} is not a file", path.display());
    }
    if meta.len() as usize > MAX_IMAGE_ATTACHMENT_BYTES {
        bail!(
            "{} is too large ({:.1} MB, max 20 MB)",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Image"),
            meta.len() as f64 / (1024.0 * 1024.0)
        );
    }
    let bytes = fs::read(path)
        .with_context(|| format!("Failed reading {}", path.display()))?;
    if bytes.is_empty() {
        bail!("Image file is empty");
    }
    let Some(mime) = detect_image_mime_type(&bytes, Some(path)) else {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("File");
        bail!("{name} is not a supported image (use PNG, JPEG, WebP, or GIF)");
    };
    let ext_hint = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png");
    let (final_mime, final_bytes) = normalize_image_for_vision(mime, bytes, ext_hint)?;
    let data_base64 = encode_base64(&final_bytes);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image.png")
        .to_string();
    Ok(AgentImageAttachment {
        id: Uuid::new_v4().to_string(),
        name,
        mime_type: final_mime,
        bytes: final_bytes,
        data_base64,
    })
}

/// Builds ACP `prompt` content blocks for `session/prompt` and `_session/steering`.
pub fn build_acp_prompt_blocks(text: &str, images: &[AgentImageAttachment]) -> Vec<Value> {
    let mut blocks = Vec::with_capacity(images.len() + usize::from(!text.trim().is_empty()));
    if !text.trim().is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    for img in images {
        blocks.push(json!({
            "type": "image",
            "data": img.data_base64,
            "mimeType": img.mime_type,
        }));
    }
    blocks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentQueuedMessage {
    pub id: String,
    /// Concise user-facing display text shown in queue strips and user transcript bubbles.
    pub text: String,
    /// Optional wire payload sent to the backend when distinct from `text`
    /// (e.g. expanded `<skill>` instructions or `@mention` context).
    pub wire_text: Option<String>,
    pub images: Vec<AgentImageAttachment>,
    pub is_steering: bool,
}

impl AgentQueuedMessage {
    /// Returns the wire payload to transmit to the agent backend.
    pub fn wire_payload(&self) -> &str {
        self.wire_text.as_deref().unwrap_or(&self.text)
    }
}

/// Structured representation of a user skill invocation, whether typed concisely
/// (`/skill:<name> [prompt]`) or expanded by OMP / Claude / Codex / Pi / TermEmu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSkillInvocation {
    /// Canonical skill name (e.g. `ponytail`, `code-review`).
    pub name: String,
    /// Optional path to the skill directory or `SKILL.md` file.
    pub path: Option<String>,
    /// Optional leading context before the skill block (e.g. `@mentions` or quoted excerpts).
    pub prefix_context: String,
    /// User's prompt or arguments accompanying the skill invocation (empty for bare invoke).
    pub user_prompt: String,
    /// `true` when the raw message carried an expanded `SKILL.md` body.
    pub was_expanded: bool,
    /// `false` only while a streamed expanded skill prompt is still missing its closing delimiter.
    pub is_complete: bool,
}

impl ParsedSkillInvocation {
    /// Compact user-facing representation (`/skill:<name>` or `/skill:<name> <prompt>`,
    /// preserving any leading `@mention` / quote prefix).
    pub fn compact_display(&self) -> String {
        let cmd = if self.user_prompt.trim().is_empty() {
            format!("/skill:{}", self.name)
        } else {
            format!("/skill:{} {}", self.name, self.user_prompt.trim())
        };
        let prefix = self.prefix_context.trim();
        if prefix.is_empty() {
            cmd
        } else {
            format!("{prefix}\n{cmd}")
        }
    }
}

fn is_valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("..")
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':')
        })
}

fn extract_xml_attr(tag_body: &str, attr: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = tag_body.find(&needle) {
            let after = &tag_body[pos + needle.len()..];
            if let Some(end) = after.find(quote) {
                let val = after[..end].trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn derive_skill_name_from_path(raw_path: &str) -> Option<String> {
    let trimmed = raw_path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let p = Path::new(trimmed);
    let file_name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let candidate = if file_name.eq_ignore_ascii_case("skill.md") {
        p.parent()
            .and_then(|par| par.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("")
    } else {
        p.file_stem().and_then(|s| s.to_str()).unwrap_or(file_name)
    };
    let clean = candidate.trim();
    is_valid_skill_name(clean).then(|| clean.to_string())
}

fn strip_synthetic_skill_tail<'a>(tail: &'a str, skill_name: &str) -> &'a str {
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        return "";
    }
    let expected = format!("Apply the `{skill_name}` skill.");
    if trimmed.eq_ignore_ascii_case(&expected) {
        return "";
    }
    trimmed
}

fn split_leading_context_and_slash_skill(s: &str) -> Option<(String, String, String)> {
    // Handles both direct `/skill:<name> [args]` and mentions/quotes prepended before `/skill:<name>`.
    let mut prefix_end = 0usize;
    let mut offset = 0usize;
    let bytes = s.as_bytes();
    while offset < s.len() {
        let line_end = s[offset..]
            .find('\n')
            .map(|rel| offset + rel)
            .unwrap_or(s.len());
        let line = s[offset..line_end].trim();
        let is_prefix_line = line.is_empty()
            || line.starts_with('>')
            || (line.starts_with('[') && line.ends_with(']') && !line.starts_with("[IMPORTANT:"));
        if !is_prefix_line {
            prefix_end = offset;
            break;
        }
        offset = if line_end < bytes.len() {
            line_end + 1
        } else {
            bytes.len()
        };
        prefix_end = offset;
    }

    let prefix = s[..prefix_end].trim().to_string();
    let rest = s[prefix_end..].trim();
    if let Some(after_colon) = rest
        .strip_prefix("/skill:")
        .or_else(|| rest.strip_prefix("/SKILL:"))
    {
        let mut parts = after_colon.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("").trim();
        if !is_valid_skill_name(name) {
            return None;
        }
        let prompt = parts.next().unwrap_or("").trim().to_string();
        return Some((prefix, name.to_string(), prompt));
    }
    if let Some(after_space) = rest
        .strip_prefix("/skill ")
        .or_else(|| rest.strip_prefix("/SKILL "))
    {
        let mut parts = after_space.trim_start().splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("").trim();
        if !is_valid_skill_name(name) {
            return None;
        }
        let prompt = parts.next().unwrap_or("").trim().to_string();
        return Some((prefix, name.to_string(), prompt));
    }
    None
}

/// Parses a user message that represents a skill invocation — either concise (`/skill:<name>`)
/// or expanded by OMP, TermEmu, Pi, Codex, or Claude Code — so UI surfaces can render a compact
/// skill badge and user prompt instead of dumping the entire `SKILL.md` into the chat transcript.
pub fn parse_skill_invocation_message(raw: &str) -> Option<ParsedSkillInvocation> {
    let without_reminders = strip_system_reminder_blocks(raw);
    let cleaned = strip_leading_pua_prefix(&without_reminders).trim();
    if cleaned.is_empty() {
        return None;
    }

    // 1. OMP user-invocation template:
    //    `[IMPORTANT: User invoked the "<name>" skill; follow its instructions. Full skill below.]`
    //    followed by `{{body}}`, `---`, `[Skill directory: <baseDir>]`, resolver note, and optional `User: <args>`.
    const OMP_HEADER_PREFIX: &str = "[IMPORTANT: User invoked the \"";
    if let Some(hdr_pos) = cleaned.find(OMP_HEADER_PREFIX) {
        let prefix_context = cleaned[..hdr_pos].trim().to_string();
        let after_prefix = &cleaned[hdr_pos + OMP_HEADER_PREFIX.len()..];
        if let Some(name_end) = after_prefix.find("\" skill;") {
            let name = after_prefix[..name_end].trim();
            if is_valid_skill_name(name) {
                let after_header = &after_prefix[name_end..];
                let body_start = after_header
                    .find(']')
                    .map(|idx| idx + 1)
                    .unwrap_or(after_header.len());
                let tail = &after_header[body_start..];
                if let Some(dir_pos) = tail.rfind("[Skill directory:") {
                    let dir_section = &tail[dir_pos + "[Skill directory:".len()..];
                    if let Some(close_bracket) = dir_section.find(']') {
                        let path = dir_section[..close_bracket].trim();
                        let after_dir = &dir_section[close_bracket + 1..];
                        let mut user_prompt = String::new();
                        let mut found_user_line = false;
                        for line in after_dir.lines() {
                            if found_user_line {
                                user_prompt.push('\n');
                                user_prompt.push_str(line);
                            } else if let Some(u) = line.strip_prefix("User:") {
                                found_user_line = true;
                                user_prompt.push_str(u.trim_start());
                            }
                        }
                        return Some(ParsedSkillInvocation {
                            name: name.to_string(),
                            path: (!path.is_empty()).then(|| path.to_string()),
                            prefix_context,
                            user_prompt: user_prompt.trim().to_string(),
                            was_expanded: true,
                            is_complete: true,
                        });
                    }
                }
                // Partial/in-progress stream or header-only variant: hide the body immediately.
                return Some(ParsedSkillInvocation {
                    name: name.to_string(),
                    path: None,
                    prefix_context,
                    user_prompt: String::new(),
                    was_expanded: true,
                    is_complete: false,
                });
            }
        }
    }

    // 2. XML `<skill name="..." path|location="...">\n...\n</skill>[\n\n<args>]`
    //    (used by TermEmu non-OMP wire expansion and legacy OMP / Pi formats).
    let xml_start = if cleaned.starts_with("<skill ") {
        Some(0)
    } else {
        cleaned.find("\n<skill ").map(|idx| idx + 1)
    };
    if let Some(start) = xml_start {
        let tag_slice = &cleaned[start..];
        if let Some(open_end) = tag_slice.find('>') {
            let open_tag = &tag_slice[..open_end];
            if let Some(name) = extract_xml_attr(open_tag, "name")
                && is_valid_skill_name(&name)
            {
                let path = extract_xml_attr(open_tag, "path")
                    .or_else(|| extract_xml_attr(open_tag, "location"));
                let prefix_context = cleaned[..start].trim().to_string();
                let after_open = &tag_slice[open_end + 1..];
                let close_pos = after_open
                    .rfind("\n</skill>")
                    .map(|p| (p + 1, p + "\n</skill>".len()))
                    .or_else(|| {
                        after_open
                            .rfind("</skill>")
                            .map(|p| (p, p + "</skill>".len()))
                    });
                if let Some((_, after_close_idx)) = close_pos {
                    let user_prompt =
                        strip_synthetic_skill_tail(&after_open[after_close_idx..], &name)
                            .to_string();
                    return Some(ParsedSkillInvocation {
                        name,
                        path,
                        prefix_context,
                        user_prompt,
                        was_expanded: true,
                        is_complete: true,
                    });
                }
                return Some(ParsedSkillInvocation {
                    name,
                    path,
                    prefix_context,
                    user_prompt: String::new(),
                    was_expanded: true,
                    is_complete: false,
                });
            }
        }
    }

    // 3. OMP autoload template: `{{body}}\n\n---\n\nSkill: <filePath>[\nUser: <args>]`
    if let Some(sep_pos) = cleaned
        .rfind("\n---\n\nSkill: ")
        .or_else(|| cleaned.rfind("\n---\nSkill: "))
    {
        let after_sep = &cleaned[sep_pos..];
        if let Some(skill_pos) = after_sep.find("Skill: ") {
            let after_label = &after_sep[skill_pos + "Skill: ".len()..];
            let mut lines = after_label.lines();
            let path_line = lines.next().unwrap_or("").trim();
            let looks_like_skill_path = path_line.ends_with("SKILL.md")
                || path_line.ends_with("skill.md")
                || path_line.contains("/skills/")
                || path_line.contains("\\skills\\");
            if looks_like_skill_path
                && let Some(name) = derive_skill_name_from_path(path_line)
            {
                let mut user_prompt = String::new();
                let mut found_user = false;
                for line in lines {
                    if found_user {
                        user_prompt.push('\n');
                        user_prompt.push_str(line);
                    } else if let Some(u) = line.strip_prefix("User:") {
                        found_user = true;
                        user_prompt.push_str(u.trim_start());
                    }
                }
                return Some(ParsedSkillInvocation {
                    name,
                    path: Some(path_line.to_string()),
                    prefix_context: String::new(),
                    user_prompt: user_prompt.trim().to_string(),
                    was_expanded: true,
                    is_complete: true,
                });
            }
        }
    }

    // 4. Claude Code native skill expansion: `Base directory for this skill: <dir>\n...`
    const CLAUDE_SKILL_PREFIX: &str = "Base directory for this skill:";
    if let Some(rest) = cleaned.strip_prefix(CLAUDE_SKILL_PREFIX) {
        let dir_line = rest.lines().next().unwrap_or("").trim();
        if let Some(name) = derive_skill_name_from_path(dir_line) {
            return Some(ParsedSkillInvocation {
                name,
                path: Some(dir_line.to_string()),
                prefix_context: String::new(),
                user_prompt: String::new(),
                was_expanded: true,
                is_complete: true,
            });
        }
    }

    // 5. Concise slash invocation (`/skill:<name> [prompt]` or `/skill <name> [prompt]`).
    if let Some((prefix_context, name, user_prompt)) =
        split_leading_context_and_slash_skill(cleaned)
    {
        return Some(ParsedSkillInvocation {
            name,
            path: None,
            prefix_context,
            user_prompt,
            was_expanded: false,
            is_complete: true,
        });
    }

    None
}

/// Collapses any expanded skill prompt to its concise `/skill:<name> [prompt]` form,
/// returning ordinary messages untouched without allocating.
pub fn sanitize_user_message_for_display<'a>(raw: &'a str) -> std::borrow::Cow<'a, str> {
    if let Some(inv) = parse_skill_invocation_message(raw)
        && inv.was_expanded
    {
        return std::borrow::Cow::Owned(inv.compact_display());
    }
    std::borrow::Cow::Borrowed(raw)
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
pub struct AgentElicitationOption {
    pub value: String,
    pub label: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentElicitationFieldKind {
    SingleSelect,
    MultiSelect,
    Boolean,
    Text,
    Number,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentElicitationField {
    pub key: String,
    pub title: String,
    pub description: Option<String>,
    pub kind: AgentElicitationFieldKind,
    pub options: Vec<AgentElicitationOption>,
    pub required: bool,
    pub default_values: Vec<String>,
    pub allow_other: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentPlanDraft {
    /// Raw path reported by tool calls or plan results (e.g. `local://PLAN.md` or disk path).
    pub plan_path: Option<String>,
    /// Latest drafted markdown content captured from `write`/`edit` tool calls.
    pub content: Option<String>,
    /// Title parsed from the first markdown `# Heading` or plan result metadata.
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPlanReviewMeta {
    pub title: String,
    pub content: String,
    pub plan_path: Option<String>,
    pub field_key: String,
    pub approve_option: String,
    pub refine_option: String,
    pub is_truncated_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentElicitationPrompt {
    pub id: String,
    pub rpc_id: Option<Value>,
    pub message: String,
    pub fields: Vec<AgentElicitationField>,
    pub resolved: Option<String>,
    pub plan_review: Option<AgentPlanReviewMeta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentIrcDirection {
    PushbackToAgent,
    PushForwardToMain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIrcBlock {
    pub from: String,
    pub to: String,
    pub agent_role: Option<String>,
    pub body: String,
    pub status: Option<String>,
    pub is_task_result: bool,
    pub model: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubagentLiveActivity {
    pub tool_count: u32,
    pub recent_tools: Vec<WorkerRecentTool>,
    pub current_tool: Option<String>,
    pub current_tool_args: Option<String>,
    pub last_intent: Option<String>,
    pub latest_text: Option<String>,
    pub duration_ms: u64,
    pub started_ms: Option<u64>,
    pub has_error: bool,
    pub last_error: Option<String>,
    pub irc_messages: Vec<ParsedIrcBlock>,
    pub finished_status: Option<AgentToolStatus>,
    pub final_output: Option<String>,
    pub finish_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTranscriptItem {
    User {
        id: String,
        text: String,
        images: Vec<AgentImageAttachment>,
        timestamp_ms: u64,
    },
    Thinking {
        id: String,
        text: String,
        collapsed: bool,
        started_ms: Option<u64>,
        duration_ms: Option<u64>,
    },
    Assistant {
        id: String,
        text: String,
        started_ms: Option<u64>,
    },
    Tool(AgentToolCall),
    Permission(AgentPermissionPrompt),
    Elicitation(AgentElicitationPrompt),
    Compaction {
        id: String,
        tokens_before: Option<u64>,
        tokens_after: Option<u64>,
        error: Option<String>,
    },
    Notice {
        id: String,
        text: String,
        is_error: bool,
    },
    Irc {
        id: String,
        direction: AgentIrcDirection,
        from: String,
        to: String,
        body: String,
        status: Option<String>,
        timestamp_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPendingAlert {
    pub title: String,
    pub body: String,
    pub needs_input: bool,
}

#[derive(Default)]
struct WakeupHook(Option<Arc<dyn Fn() + Send + Sync>>);

impl WakeupHook {
    #[inline]
    fn notify(&self) {
        if let Some(cb) = &self.0 {
            cb();
        }
    }
}

impl std::fmt::Debug for WakeupHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "WakeupHook(Some)"
        } else {
            "WakeupHook(None)"
        })
    }
}

impl Clone for WakeupHook {
    fn clone(&self) -> Self {
        Self(None)
    }
}

#[derive(Debug, Clone)]
pub struct AgentTranscriptState {
    pub agent_kind: AgentKind,
    pub status: AgentRunStatus,
    pub agent_version: Option<String>,
    pub session_id: Option<String>,
    pub session_title: Option<String>,
    pub cwd: PathBuf,
    pub config_options: Vec<AgentConfigOption>,
    pub slash_commands: Vec<AgentSlashCommand>,
    pub plan: Vec<AgentPlanEntry>,
    pub plan_draft: AgentPlanDraft,
    pub items: Vec<AgentTranscriptItem>,
    pub subagents: Vec<AgentSubagentWorker>,
    pub usage: AgentUsageMetrics,
    pub model_context_windows: HashMap<String, u64>,
    pub compaction: Option<AgentCompactionStatus>,
    pub retry: Option<AgentRetryStatus>,
    pub queued_messages: Vec<AgentQueuedMessage>,
    /// True while an ACP `session/cancel` is unwinding on the backend so newly submitted
    /// prompts queue cleanly in chat and drain automatically once cancellation completes.
    pub cancelling_turn: bool,
    /// True while replaying historical messages during `session/load` so replayed
    /// `Thinking` items stay collapsed without synthetic timestamps.
    pub replaying_history: bool,
    pub startup_warnings: Vec<String>,
    pub active_mcp_servers: Vec<McpServerEntry>,
    /// Output captured from user-initiated `!cmd` bash commands waiting to be
    /// prepended as context on the next outbound agent prompt.
    pub pending_bash_context: Vec<String>,
    pub checkpoints: crate::checkpoints::SessionCheckpointStore,
    pending_pre_edit_files: HashMap<PathBuf, Option<String>>,
    /// Tracks the ID of a locally pushed `User` bubble so an immediate ACP `user_message_chunk`
    /// echo (such as OMP's expanded `skill-prompt` replay) is suppressed instead of duplicated.
    last_local_user_msg_id: Option<String>,
    /// Tracks an in-flight echoed ACP `messageId` being suppressed across multi-chunk streams.
    echo_suppress_msg_id: Option<String>,
    pub revision: u64,
    pub pending_alert: Option<AgentPendingAlert>,
    wakeup: WakeupHook,
}

impl AgentTranscriptState {
    pub fn new(agent_kind: AgentKind, cwd: PathBuf, mcp_servers: Vec<McpServerEntry>) -> Self {
        let checkpoints = crate::checkpoints::SessionCheckpointStore::new("", cwd.clone());
        Self {
            agent_kind,
            status: AgentRunStatus::Connecting,
            agent_version: None,
            session_id: None,
            session_title: None,
            cwd,
            config_options: Vec::new(),
            slash_commands: Vec::new(),
            plan: Vec::new(),
            plan_draft: AgentPlanDraft::default(),
            items: Vec::new(),
            subagents: Vec::new(),
            usage: AgentUsageMetrics::default(),
            model_context_windows: HashMap::new(),
            compaction: None,
            retry: None,
            queued_messages: Vec::new(),
            cancelling_turn: false,
            replaying_history: false,
            startup_warnings: Vec::new(),
            active_mcp_servers: mcp_servers,
            pending_bash_context: Vec::new(),
            checkpoints,
            pending_pre_edit_files: HashMap::new(),
            last_local_user_msg_id: None,
            echo_suppress_msg_id: None,
            revision: 0,
            pending_alert: None,
            wakeup: WakeupHook::default(),
        }
    }

    fn resolve_edit_paths(&self, raw_path: &str) -> Option<(PathBuf, PathBuf)> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == "file"
            || trimmed.contains("://")
        {
            return None;
        }
        let p = PathBuf::from(trimmed);
        let full = if p.is_absolute() {
            p
        } else {
            self.cwd.join(&p)
        };
        let rel = full
            .strip_prefix(&self.cwd)
            .map(PathBuf::from)
            .unwrap_or_else(|_| full.clone());
        Some((full, rel))
    }

    fn read_checkpoint_text(path: &Path) -> Option<String> {
        const MAX_TEXT_BYTES: u64 = 512 * 1024;
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_TEXT_BYTES {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        if bytes.contains(&0) {
            return None;
        }
        String::from_utf8(bytes).ok()
    }

    fn current_turn_meta(&self) -> (usize, String) {
        let mut turn_idx = 0usize;
        let mut label = String::new();
        for item in &self.items {
            if let AgentTranscriptItem::User { text, .. } = item {
                turn_idx += 1;
                label = text.trim().lines().next().unwrap_or("").trim().to_string();
                if label.chars().count() > 64 {
                    label = format!("{}…", label.chars().take(63).collect::<String>());
                }
            }
        }
        (turn_idx, if label.is_empty() { format!("Turn {turn_idx}") } else { label })
    }

    fn ensure_checkpoints_session_id(&mut self) {
        if let Some(sid) = self.session_id.as_deref()
            && !sid.is_empty()
            && self.checkpoints.session_id != sid
        {
            if self.checkpoints.session_id.is_empty()
                && self.checkpoints.checkpoints.is_empty()
                && self.checkpoints.reviews.is_empty()
            {
                self.checkpoints = crate::checkpoints::SessionCheckpointStore::load_or_new(
                    sid,
                    self.cwd.clone(),
                );
            } else {
                self.checkpoints.session_id = sid.to_string();
                self.checkpoints.cwd = self.cwd.clone();
            }
        }
    }

    fn capture_pre_edit_snapshot(&mut self, raw_path: &str) {
        let Some((full, rel)) = self.resolve_edit_paths(raw_path) else {
            return;
        };
        self.pending_pre_edit_files
            .entry(rel)
            .or_insert_with(|| Self::read_checkpoint_text(&full));
    }

    fn record_completed_edit_tool(&mut self, raw_path: &str, inline_diff: Option<&AgentInlineDiff>) {
        let Some((full, rel)) = self.resolve_edit_paths(raw_path) else {
            return;
        };
        self.ensure_checkpoints_session_id();
        let after = Self::read_checkpoint_text(&full);
        let before = self
            .pending_pre_edit_files
            .remove(&rel)
            .unwrap_or_else(|| {
                inline_diff
                    .and_then(|d| {
                        let a = after.as_deref()?;
                        if d.old_text.is_empty() && !d.new_text.is_empty() && a == d.new_text {
                            None
                        } else if !d.new_text.is_empty() && a.contains(&d.new_text) {
                            Some(a.replacen(&d.new_text, &d.old_text, 1))
                        } else {
                            None
                        }
                    })
            });
        if before == after {
            return;
        }
        let (turn_idx, turn_label) = self.current_turn_meta();
        self.checkpoints
            .record_file_edit(turn_idx, &turn_label, rel, before, after);
        if !self.checkpoints.session_id.is_empty() {
            let _ = self.checkpoints.save();
        }
    }

    pub fn config_option(&self, id: &str) -> Option<&AgentConfigOption> {
        self.config_options
            .iter()
            .find(|c| c.id == id || c.category == id)
    }

    pub(crate) fn upsert_config_option(&mut self, incoming: AgentConfigOption) {
        if let Some(existing) = self
            .config_options
            .iter_mut()
            .find(|c| c.id == incoming.id || c.category == incoming.category)
        {
            *existing = incoming;
        } else {
            self.config_options.push(incoming);
        }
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

    pub fn pending_queued_count(&self) -> usize {
        self.queued_messages.iter().filter(|q| !q.is_steering).count()
    }

    pub fn enqueue_pending_message(&mut self, text: &str) -> String {
        self.enqueue_pending_message_with_images(text, Vec::new())
    }

    pub fn enqueue_pending_message_with_images(
        &mut self,
        text: &str,
        images: Vec<AgentImageAttachment>,
    ) -> String {
        let display = sanitize_user_message_for_display(text);
        let wire = (display.as_ref() != text).then(|| text.to_string());
        self.enqueue_pending_message_with_display(&display, wire, images)
    }

    pub fn enqueue_pending_message_with_display(
        &mut self,
        display_text: &str,
        wire_text: Option<String>,
        images: Vec<AgentImageAttachment>,
    ) -> String {
        let id = Uuid::new_v4().to_string();
        let clean_display = sanitize_user_message_for_display(display_text).into_owned();
        let distinct_wire = wire_text.filter(|w| w != &clean_display);
        self.queued_messages.push(AgentQueuedMessage {
            id: id.clone(),
            text: clean_display,
            wire_text: distinct_wire,
            images,
            is_steering: false,
        });
        self.bump();
        id
    }

    /// Promotes a locally queued (`!is_steering`) message to immediate steering.
    /// If `target_id` is `Some` and still pending, promotes that exact entry;
    /// otherwise promotes the oldest pending entry (FIFO).
    pub fn promote_pending_message(&mut self, target_id: Option<&str>) -> Option<(String, String)> {
        self.promote_pending_message_with_images(target_id)
            .map(|(id, text, _)| (id, text))
    }

    pub fn promote_pending_message_with_images(
        &mut self,
        target_id: Option<&str>,
    ) -> Option<(String, String, Vec<AgentImageAttachment>)> {
        let idx = target_id
            .and_then(|tid| {
                self.queued_messages
                    .iter()
                    .position(|q| !q.is_steering && q.id == tid)
            })
            .or_else(|| self.queued_messages.iter().position(|q| !q.is_steering))?;
        let item = &mut self.queued_messages[idx];
        item.is_steering = true;
        let promoted = (
            item.id.clone(),
            item.wire_payload().to_string(),
            item.images.clone(),
        );
        self.bump();
        Some(promoted)
    }

    pub fn remove_pending_message(&mut self, target_id: &str) -> Option<String> {
        let idx = self
            .queued_messages
            .iter()
            .position(|q| q.id == target_id)?;
        let removed = self.queued_messages.remove(idx);
        self.bump();
        Some(removed.text)
    }

    /// Pops either a specific queued/steering message by ID, or the oldest steering message
    /// (falling back to oldest pending queued message) so it can be moved immediately into
    /// the live session as a user turn.
    pub fn take_message_for_session(
        &mut self,
        target_id: Option<&str>,
    ) -> Option<AgentQueuedMessage> {
        let idx = target_id
            .and_then(|tid| self.queued_messages.iter().position(|q| q.id == tid))
            .or_else(|| self.queued_messages.iter().position(|q| q.is_steering))
            .or_else(|| self.queued_messages.first().map(|_| 0))?;
        let msg = self.queued_messages.remove(idx);
        self.bump();
        Some(msg)
    }

    /// Clears steering entries consumed by the completed turn and pops the next
    /// locally queued follow-up message (FIFO), if any.
    pub fn take_next_queued_after_turn(&mut self) -> Option<AgentQueuedMessage> {
        self.queued_messages.retain(|q| !q.is_steering);
        let idx = self.queued_messages.iter().position(|q| !q.is_steering)?;
        Some(self.queued_messages.remove(idx))
    }

    pub(crate) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.wakeup.notify();
    }

    /// Compacts the trailing `User` item if it holds a completed expanded skill prompt
    /// (e.g. replayed from OMP `skill-prompt` or `<skill>` wire payloads) and drops any
    /// immediately duplicated consecutive `User` bubble for the exact same prompt/skill.
    pub(crate) fn compact_trailing_expanded_skill_user(&mut self) {
        if let Some(AgentTranscriptItem::User { text, .. }) = self.items.last_mut()
            && let Some(inv) = parse_skill_invocation_message(text)
            && inv.was_expanded
            && inv.is_complete
        {
            *text = inv.compact_display();
        }
        if self.items.len() >= 2 {
            let is_dup_trailing_user = matches!(
                (
                    &self.items[self.items.len() - 2],
                    &self.items[self.items.len() - 1]
                ),
                (
                    AgentTranscriptItem::User { text: prev, .. },
                    AgentTranscriptItem::User { text: cur, .. },
                ) if user_messages_represent_same_prompt(prev, cur)
            );
            if is_dup_trailing_user {
                self.items.pop();
            }
        }
    }

    /// Compacts any completed expanded skill prompts across all `User` items in the transcript
    /// (called after `session/load` finishes replaying history).
    pub(crate) fn compact_all_expanded_skill_users(&mut self) {
        for item in &mut self.items {
            if let AgentTranscriptItem::User { text, .. } = item
                && let Some(inv) = parse_skill_invocation_message(text)
                && inv.was_expanded
                && inv.is_complete
            {
                *text = inv.compact_display();
            }
        }
    }

    /// Freezes elapsed thinking duration and auto-collapses an open live trailing
    /// `Thinking` block when the turn moves on to assistant output, a tool call, a notice,
    /// approval, or idle completion.
    pub(crate) fn finalize_trailing_thinking(&mut self) {
        if let Some(AgentTranscriptItem::Thinking {
            started_ms: Some(started),
            duration_ms: duration @ None,
            collapsed,
            ..
        }) = self.items.last_mut()
        {
            *duration = Some(now_unix_ms().saturating_sub(*started));
            *collapsed = true;
        }
    }

    pub(crate) fn append_notice(&mut self, text: impl Into<String>, is_error: bool) {
        self.finalize_trailing_thinking();
        self.items.push(AgentTranscriptItem::Notice {
            id: Uuid::new_v4().to_string(),
            text: text.into(),
            is_error,
        });
        self.bump();
    }

    pub(crate) fn append_thinking(&mut self, delta: &str) {
        self.last_local_user_msg_id = None;
        self.echo_suppress_msg_id = None;
        self.compact_trailing_expanded_skill_user();
        if let Some(AgentTranscriptItem::Thinking { text, .. }) = self.items.last_mut() {
            text.push_str(delta);
        } else if self.replaying_history {
            self.items.push(AgentTranscriptItem::Thinking {
                id: Uuid::new_v4().to_string(),
                text: delta.to_string(),
                collapsed: true,
                started_ms: None,
                duration_ms: None,
            });
        } else {
            self.items.push(AgentTranscriptItem::Thinking {
                id: Uuid::new_v4().to_string(),
                text: delta.to_string(),
                collapsed: false,
                started_ms: Some(now_unix_ms()),
                duration_ms: None,
            });
        }
        self.bump();
    }

    pub(crate) fn append_assistant_text(&mut self, delta: &str) {
        self.finalize_trailing_thinking();
        self.last_local_user_msg_id = None;
        self.echo_suppress_msg_id = None;
        self.compact_trailing_expanded_skill_user();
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
                started_ms: (!self.replaying_history).then(now_unix_ms),
            });
        }
        self.bump();
    }

    pub(crate) fn append_user_replay_with_id(&mut self, delta: &str, message_id: Option<&str>) {
        let mid = message_id.map(str::trim).filter(|s| !s.is_empty());
        // Suppress live ACP `user_message_chunk` echoes of the prompt TermEmu just pushed locally
        // (e.g. OMP echoing an expanded `[IMPORTANT: User invoked the "<skill>" skill...]` payload
        // under its own messageId right after `session/prompt`).
        if self.status == AgentRunStatus::Streaming {
            if mid.is_some() && self.echo_suppress_msg_id.as_deref() == mid {
                return;
            }
            if let Some(local_id) = self.last_local_user_msg_id.as_deref()
                && let Some(AgentTranscriptItem::User { id, text, .. }) = self.items.last()
                && id == local_id
                && is_live_user_echo(text, delta)
            {
                self.echo_suppress_msg_id = mid.map(str::to_string);
                return;
            }
        }
        let append_to_last = match (mid, self.items.last()) {
            (Some(target_id), Some(AgentTranscriptItem::User { id, .. })) => id == target_id,
            (None, Some(AgentTranscriptItem::User { .. })) => true,
            _ => false,
        };
        if append_to_last {
            if let Some(AgentTranscriptItem::User { text, .. }) = self.items.last_mut() {
                text.push_str(delta);
            }
        } else {
            self.compact_trailing_expanded_skill_user();
            self.items.push(AgentTranscriptItem::User {
                id: mid
                    .map(str::to_string)
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                text: delta.to_string(),
                images: Vec::new(),
                timestamp_ms: now_unix_ms(),
            });
        }
        if self
            .session_title
            .as_deref()
            .is_none_or(|t| t.trim().is_empty() || is_generic_agent_title(t))
            && let Some(first_text) = self.items.iter().find_map(|it| match it {
                AgentTranscriptItem::User { text, .. } if !text.trim().is_empty() => {
                    Some(text.clone())
                }
                _ => None,
            })
        {
            self.ensure_session_title_from_prompt(&first_text);
        }
        self.bump();
    }

    fn ensure_session_title_from_prompt(&mut self, raw: &str) {
        if self
            .session_title
            .as_deref()
            .is_none_or(|t| t.trim().is_empty() || is_generic_agent_title(t))
        {
            let derived = derive_session_title_from_prompt(raw);
            if !derived.is_empty() && !is_generic_agent_title(&derived) {
                self.session_title = Some(derived);
            }
        }
    }

    fn append_user_image_replay(&mut self, img: AgentImageAttachment, message_id: Option<&str>) {
        let mid = message_id.map(str::trim).filter(|s| !s.is_empty());
        let append_to_last = match (mid, self.items.last()) {
            (Some(target_id), Some(AgentTranscriptItem::User { id, .. })) => id == target_id,
            (None, Some(AgentTranscriptItem::User { .. })) => true,
            _ => false,
        };
        if append_to_last {
            if let Some(AgentTranscriptItem::User { images, .. }) = self.items.last_mut() {
                images.push(img);
            }
        } else {
            self.items.push(AgentTranscriptItem::User {
                id: mid
                    .map(str::to_string)
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                text: String::new(),
                images: vec![img],
                timestamp_ms: now_unix_ms(),
            });
        }
        self.bump();
    }

    pub(crate) fn upsert_tool(&mut self, mut incoming: AgentToolCall) {
        self.finalize_trailing_thinking();
        const MAX_TOOL_OUTPUT_BYTES: usize = 256 * 1024;
        if incoming.output_text.len() > MAX_TOOL_OUTPUT_BYTES {
            let head_end = incoming.output_text.floor_char_boundary(160 * 1024);
            let tail_start = incoming
                .output_text
                .ceil_char_boundary(incoming.output_text.len() - 80 * 1024);
            let omitted = tail_start.saturating_sub(head_end);
            let mut capped = String::with_capacity(MAX_TOOL_OUTPUT_BYTES + 64);
            capped.push_str(&incoming.output_text[..head_end]);
            capped.push_str(&format!(
                "\n… [{omitted} bytes truncated for memory efficiency] …\n"
            ));
            capped.push_str(&incoming.output_text[tail_start..]);
            incoming.output_text = capped;
        }
        self.last_local_user_msg_id = None;
        self.echo_suppress_msg_id = None;
        self.compact_trailing_expanded_skill_user();
        let mut edit_capture: Option<(bool, Vec<(String, Option<AgentInlineDiff>)>)> = None;
        if let Some(existing) = self.items.iter_mut().rev().find_map(|item| match item {
            AgentTranscriptItem::Tool(tc) if tc.call_id == incoming.call_id => Some(tc),
            _ => None,
        }) {
            let was_completed = existing.status == AgentToolStatus::Completed;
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
            let is_edit = existing.category == AgentToolCategory::Edit
                || existing.diff.is_some()
                || !existing.extra_diffs.is_empty();
            if is_edit {
                let mut targets: Vec<(String, Option<AgentInlineDiff>)> = Vec::new();
                if let Some(d) = &existing.diff {
                    targets.push((d.path.clone(), Some(d.clone())));
                }
                for d in &existing.extra_diffs {
                    if !targets.iter().any(|(p, _)| p == &d.path) {
                        targets.push((d.path.clone(), Some(d.clone())));
                    }
                }
                if targets.is_empty()
                    && let Some(fp) = &existing.file_path
                {
                    targets.push((fp.clone(), None));
                }
                if !targets.is_empty() {
                    if existing.status == AgentToolStatus::Running {
                        edit_capture = Some((false, targets));
                    } else if existing.status == AgentToolStatus::Completed && !was_completed {
                        edit_capture = Some((true, targets));
                    }
                }
            }
        } else {
            let is_edit = incoming.category == AgentToolCategory::Edit
                || incoming.diff.is_some()
                || !incoming.extra_diffs.is_empty();
            if is_edit {
                let mut targets: Vec<(String, Option<AgentInlineDiff>)> = Vec::new();
                if let Some(d) = &incoming.diff {
                    targets.push((d.path.clone(), Some(d.clone())));
                }
                for d in &incoming.extra_diffs {
                    if !targets.iter().any(|(p, _)| p == &d.path) {
                        targets.push((d.path.clone(), Some(d.clone())));
                    }
                }
                if targets.is_empty()
                    && let Some(fp) = &incoming.file_path
                {
                    targets.push((fp.clone(), None));
                }
                if !targets.is_empty() {
                    if incoming.status == AgentToolStatus::Running {
                        edit_capture = Some((false, targets));
                    } else if incoming.status == AgentToolStatus::Completed {
                        edit_capture = Some((true, targets));
                    }
                }
            }
            self.items.push(AgentTranscriptItem::Tool(incoming));
        }
        if let Some((completed, targets)) = edit_capture {
            for (path, diff_opt) in targets {
                if completed {
                    self.record_completed_edit_tool(&path, diff_opt.as_ref());
                } else {
                    self.capture_pre_edit_snapshot(&path);
                }
            }
        }
        self.bump();
    }

    pub(crate) fn upsert_subagents(&mut self, workers: Vec<AgentSubagentWorker>) {
        if workers.is_empty() {
            return;
        }
        for mut incoming in workers {
            if let Some(existing) = self.subagents.iter_mut().find(|w| {
                w.id == incoming.id
                    && (w.parent_call_id == incoming.parent_call_id
                        || incoming.parent_call_id.is_empty()
                        || w.parent_call_id.is_empty())
            }) {
                let was_terminal = existing.status != AgentToolStatus::Running;
                if existing.parent_call_id.is_empty() && !incoming.parent_call_id.is_empty() {
                    existing.parent_call_id = incoming.parent_call_id;
                }
                if !was_terminal || incoming.status != AgentToolStatus::Running {
                    existing.status = incoming.status;
                }
                existing.is_async |= incoming.is_async;
                if !incoming.agent_role.is_empty()
                    && (existing.agent_role.is_empty()
                        || existing.agent_role == "task"
                        || incoming.agent_role != "task")
                {
                    existing.agent_role = incoming.agent_role;
                }
                if !incoming.description.is_empty()
                    && (existing.description.is_empty()
                        || existing.description == existing.id
                        || incoming.description != incoming.id)
                {
                    existing.description = incoming.description;
                }
                if !incoming.task_prompt.is_empty() {
                    existing.task_prompt = incoming.task_prompt;
                }
                if incoming.resolved_model.is_some() {
                    existing.resolved_model = incoming.resolved_model;
                }
                if incoming.resolved_thinking.is_some() {
                    existing.resolved_thinking = incoming.resolved_thinking;
                }
                if incoming.stage.is_some() {
                    existing.stage = incoming.stage;
                } else if existing.status == AgentToolStatus::Completed
                    && (!was_terminal || existing.stage.is_none())
                {
                    existing.stage = Some("Done".to_string());
                }
                if incoming.completion_percent.is_some() {
                    existing.completion_percent = incoming.completion_percent;
                } else if existing.status == AgentToolStatus::Completed
                    && existing.completion_percent.is_none()
                {
                    existing.completion_percent = Some(100);
                }
                if incoming.last_intent.is_some() {
                    existing.last_intent = incoming.last_intent;
                }
                if existing.status != AgentToolStatus::Running {
                    existing.current_tool = None;
                    existing.current_tool_args = None;
                } else if incoming.current_tool.is_some() {
                    existing.current_tool = incoming.current_tool;
                    existing.current_tool_args = incoming.current_tool_args;
                }
                if !incoming.recent_tools.is_empty() {
                    existing.recent_tools = incoming.recent_tools;
                }
                if !incoming.recent_output.is_empty() {
                    existing.recent_output = incoming.recent_output;
                }
                if incoming.final_output.is_some() {
                    existing.final_output = incoming.final_output;
                }
                if incoming.error.is_some() {
                    existing.error = incoming.error;
                }
                existing.tool_count = existing.tool_count.max(incoming.tool_count);
                existing.requests = existing.requests.max(incoming.requests);
                existing.tokens = existing.tokens.max(incoming.tokens);
                existing.context_tokens = existing.context_tokens.max(incoming.context_tokens);
                existing.context_window = existing.context_window.max(incoming.context_window);
                if incoming.cost_usd > 0.0 {
                    existing.cost_usd = incoming.cost_usd;
                }
                existing.duration_ms = existing.duration_ms.max(incoming.duration_ms);
            } else {
                if incoming.status == AgentToolStatus::Completed {
                    if incoming.stage.is_none() {
                        incoming.stage = Some("Done".to_string());
                    }
                    if incoming.completion_percent.is_none() {
                        incoming.completion_percent = Some(100);
                    }
                }
                self.subagents.push(incoming);
            }
        }
        self.bump();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_irc_item(
        &mut self,
        id: String,
        direction: AgentIrcDirection,
        from: String,
        to: String,
        body: String,
        status: Option<String>,
        timestamp_ms: u64,
    ) {
        if let Some(AgentTranscriptItem::Irc {
            direction: existing_dir,
            from: existing_from,
            to: existing_to,
            body: existing_body,
            status: existing_status,
            ..
        }) = self
            .items
            .iter_mut()
            .find(|it| matches!(it, AgentTranscriptItem::Irc { id: eid, .. } if eid == &id))
        {
            let mut changed = false;
            if *existing_dir != direction {
                *existing_dir = direction;
                changed = true;
            }
            if !from.is_empty() && *existing_from != from {
                *existing_from = from;
                changed = true;
            }
            if !to.is_empty() && *existing_to != to {
                *existing_to = to;
                changed = true;
            }
            if !body.is_empty() && *existing_body != body {
                *existing_body = body;
                changed = true;
            }
            if status.is_some() && *existing_status != status {
                *existing_status = status;
                changed = true;
            }
            if changed {
                self.bump();
            }
        } else {
            self.items.push(AgentTranscriptItem::Irc {
                id,
                direction,
                from,
                to,
                body,
                status,
                timestamp_ms,
            });
            self.bump();
        }
    }

    pub(crate) fn apply_parsed_irc_blocks(&mut self, blocks: Vec<ParsedIrcBlock>) {
        if blocks.is_empty() {
            return;
        }
        let ts = now_unix_ms();
        let mut subagent_changed = false;
        for block in blocks {
            if block.is_task_result {
                let st_lower = block
                    .status
                    .as_deref()
                    .unwrap_or("completed")
                    .to_ascii_lowercase();
                let resolved_status = if matches!(
                    st_lower.as_str(),
                    "failed" | "error" | "aborted" | "cancelled" | "canceled"
                ) {
                    AgentToolStatus::Failed
                } else {
                    AgentToolStatus::Completed
                };
                let resolved_stage = match st_lower.as_str() {
                    "cancelled" | "canceled" | "aborted" => Some("Cancelled".to_string()),
                    "failed" | "error" => Some("Failed".to_string()),
                    _ => Some("Done".to_string()),
                };

                if let Some(w) = self
                    .subagents
                    .iter_mut()
                    .find(|w| w.id == block.from || w.description == block.from)
                {
                    if w.status != resolved_status {
                        w.status = resolved_status;
                        subagent_changed = true;
                    }
                    if w.current_tool.is_some() || w.current_tool_args.is_some() {
                        w.current_tool = None;
                        w.current_tool_args = None;
                        subagent_changed = true;
                    }
                    if w.status == AgentToolStatus::Completed
                        && w.completion_percent != Some(100)
                    {
                        w.completion_percent = Some(100);
                        subagent_changed = true;
                    }
                    if w.stage != resolved_stage {
                        w.stage = resolved_stage;
                        subagent_changed = true;
                    }
                    if !block.body.is_empty() && w.final_output.is_none() {
                        if w.status == AgentToolStatus::Failed && w.error.is_none() {
                            w.error = Some(block.body.clone());
                        }
                        w.final_output = Some(block.body.clone());
                        subagent_changed = true;
                    }
                    if w.resolved_model.is_none()
                        && let Some(model) = block.model.as_ref()
                        && !model.is_empty()
                    {
                        w.resolved_model = Some(model.clone());
                        subagent_changed = true;
                    }
                    if let Some(dur) = block.duration_ms
                        && dur > w.duration_ms
                    {
                        w.duration_ms = dur;
                        subagent_changed = true;
                    }
                    if let Some(role) = block.agent_role.as_ref()
                        && !role.is_empty()
                        && (w.agent_role.is_empty() || w.agent_role == "task")
                        && w.agent_role != *role
                    {
                        w.agent_role = role.clone();
                        subagent_changed = true;
                    }
                } else {
                    self.subagents.push(AgentSubagentWorker {
                        id: block.from.clone(),
                        parent_call_id: String::new(),
                        agent_role: block
                            .agent_role
                            .clone()
                            .filter(|r| !r.is_empty())
                            .unwrap_or_else(|| "task".to_string()),
                        status: resolved_status,
                        description: block.from.clone(),
                        task_prompt: String::new(),
                        resolved_model: block.model.clone().filter(|m| !m.is_empty()),
                        resolved_thinking: None,
                        stage: resolved_stage,
                        completion_percent: (resolved_status == AgentToolStatus::Completed)
                            .then_some(100),
                        last_intent: None,
                        current_tool: None,
                        current_tool_args: None,
                        recent_tools: Vec::new(),
                        recent_output: Vec::new(),
                        final_output: (!block.body.is_empty()).then(|| block.body.clone()),
                        error: (resolved_status == AgentToolStatus::Failed
                            && !block.body.is_empty())
                        .then(|| block.body.clone()),
                        tool_count: 0,
                        requests: 0,
                        tokens: 0,
                        context_tokens: 0,
                        context_window: 0,
                        cost_usd: 0.0,
                        duration_ms: block.duration_ms.unwrap_or(0),
                        is_async: true,
                    });
                    subagent_changed = true;
                }
            }

            let from_is_main = block.from.eq_ignore_ascii_case("main")
                || block.from.eq_ignore_ascii_case("parent");
            let direction = if from_is_main {
                AgentIrcDirection::PushbackToAgent
            } else {
                AgentIrcDirection::PushForwardToMain
            };
            let normalized_to = if block.to.eq_ignore_ascii_case("parent")
                || block.to.eq_ignore_ascii_case("main")
                || block.to.trim().is_empty()
            {
                "Main".to_string()
            } else {
                block.to.trim().to_string()
            };

            if !block.is_task_result
                && direction == AgentIrcDirection::PushbackToAgent
                && self.items.iter().any(|it| {
                    matches!(
                        it,
                        AgentTranscriptItem::Irc {
                            direction: existing_dir,
                            to: existing_to,
                            body: existing_body,
                            ..
                        } if *existing_dir == direction
                            && existing_to.eq_ignore_ascii_case(&normalized_to)
                            && existing_body.trim() == block.body.trim()
                    )
                })
            {
                continue;
            }

            let irc_id = if block.is_task_result {
                format!("irc-result-{}", block.from)
            } else {
                format!(
                    "irc-msg-{}-{:016x}",
                    block.from,
                    short_irc_hash(&block.body)
                )
            };
            let display_from = if from_is_main {
                "Main".to_string()
            } else {
                match block.agent_role.as_deref() {
                    Some(role) if !role.is_empty() && role != block.from => {
                        format!("{} ({role})", block.from)
                    }
                    _ => block.from,
                }
            };
            self.upsert_irc_item(
                irc_id,
                direction,
                display_from,
                normalized_to,
                block.body,
                block.status,
                ts,
            );
        }
        if subagent_changed {
            self.bump();
        }
    }
}

// ── Live Multi-Agent Process Session (ACP / Claude stream-json / Codex / Pi) ──

#[derive(Debug, Clone)]
struct AcpInFlightPrompt {
    local_user_id: String,
    display_text: String,
    wire_text: String,
    images: Vec<AgentImageAttachment>,
}

fn is_prompt_cancelling_rpc_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("being cancelled")
        || lower.contains("being canceled")
        || lower.contains("prompt is cancelling")
        || lower.contains("prompt is canceling")
}

struct AcpWire {
    agent_kind: AgentKind,
    stdin: ChildStdin,
    next_id: u64,
    init_req_id: Option<u64>,
    session_req_id: Option<u64>,
    tried_load_session: bool,
    active_prompt_id: Option<u64>,
    /// RPC id of a `session/prompt` currently unwinding after `session/cancel`.
    cancelling_prompt_id: Option<u64>,
    /// Metadata for the currently in-flight `session/prompt` so transient
    /// "running prompt is being cancelled" RPC errors can re-queue cleanly in chat.
    active_prompt_payload: Option<AcpInFlightPrompt>,
    cancel_retry_active: bool,
    cancel_retry_attempts: u8,
    pending_prompts: VecDeque<(String, Vec<AgentImageAttachment>)>,
    /// Tracks in-flight `session/set_config_option` RPC ids -> config key so stale
    /// responses from rapid slider drags never overwrite a newer selection.
    pending_config_reqs: HashMap<u64, String>,
    latest_config_req_by_key: HashMap<String, u64>,
    allow_http_mcp: bool,
    allow_sse_mcp: bool,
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
                    "_meta": {
                        "terminal_output_delta": true,
                        "emu_protocol": emu_protocol::EMU_PROTOCOL_VERSION
                    }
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
        let mcp = encode_acp_mcp_servers_filtered(
            &self.mcp_servers,
            self.allow_http_mcp,
            self.allow_sse_mcp,
        );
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
        let mcp = encode_acp_mcp_servers_filtered(
            &self.mcp_servers,
            self.allow_http_mcp,
            self.allow_sse_mcp,
        );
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

    fn send_prompt(
        &mut self,
        session_id: &str,
        text: &str,
        images: &[AgentImageAttachment],
    ) -> bool {
        let blocks = build_acp_prompt_blocks(text, images);
        if blocks.is_empty() {
            return false;
        }
        let id = self.alloc_id();
        self.active_prompt_id = Some(id);
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": blocks
            }
        }))
    }

    fn send_steering(
        &mut self,
        session_id: &str,
        text: &str,
        images: &[AgentImageAttachment],
        is_steering: bool,
    ) -> bool {
        let blocks = build_acp_prompt_blocks(text, images);
        if blocks.is_empty() {
            return false;
        }
        let id = self.alloc_id();
        let queue = if is_steering { "steering" } else { "followUp" };
        if self.agent_kind == AgentKind::Emu {
            return self.send_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": emu_protocol::emu_ext::METHOD_EMU_STEERING,
                "params": {
                    "sessionId": session_id,
                    "queue": queue,
                    "prompt": blocks
                }
            }));
        }
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "_session/steering",
            "params": {
                "sessionId": session_id,
                "prompt": blocks,
                "_meta": {
                    "steering": { "queue": queue }
                }
            }
        }))
    }

    fn send_emu_request(&mut self, method: &str, params: Value) -> bool {
        let id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
    }

    fn send_method_not_found(&mut self, rpc_id: Value, method: &str) -> bool {
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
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

fn items_same_fast(a: &AgentTranscriptItem, b: &AgentTranscriptItem) -> bool {
    match (a, b) {
        (
            AgentTranscriptItem::User {
                id: id_a,
                timestamp_ms: ts_a,
                text: ta,
                images: ia,
            },
            AgentTranscriptItem::User {
                id: id_b,
                timestamp_ms: ts_b,
                text: tb,
                images: ib,
            },
        ) => id_a == id_b && ts_a == ts_b && ta.len() == tb.len() && ia.len() == ib.len(),
        (
            AgentTranscriptItem::Thinking {
                id: id_a,
                text: ta,
                collapsed: ca,
                started_ms: sa,
                duration_ms: da,
            },
            AgentTranscriptItem::Thinking {
                id: id_b,
                text: tb,
                collapsed: cb,
                started_ms: sb,
                duration_ms: db,
            },
        ) => id_a == id_b && ca == cb && sa == sb && da == db && ta.len() == tb.len(),
        (
            AgentTranscriptItem::Assistant {
                id: id_a,
                text: ta,
                started_ms: sa,
            },
            AgentTranscriptItem::Assistant {
                id: id_b,
                text: tb,
                started_ms: sb,
            },
        ) => id_a == id_b && sa == sb && ta.len() == tb.len(),
        (AgentTranscriptItem::Tool(ta), AgentTranscriptItem::Tool(tb)) => {
            ta.call_id == tb.call_id
                && ta.status == tb.status
                && ta.expanded == tb.expanded
                && ta.exit_code == tb.exit_code
                && ta.duration_ms == tb.duration_ms
                && ta.category == tb.category
                && ta.title == tb.title
                && ta.intent == tb.intent
                && ta.file_path == tb.file_path
                && ta.output_text.len() == tb.output_text.len()
                && ta.terminal_output.len() == tb.terminal_output.len()
                && ta.input_json.len() == tb.input_json.len()
                && ta
                    .diff
                    .as_ref()
                    .map(|d| (d.old_text.len(), d.new_text.len()))
                    == tb
                        .diff
                        .as_ref()
                        .map(|d| (d.old_text.len(), d.new_text.len()))
                && ta.extra_diffs.len() == tb.extra_diffs.len()
        }
        (AgentTranscriptItem::Permission(pa), AgentTranscriptItem::Permission(pb)) => {
            pa.id == pb.id && pa.resolved == pb.resolved
        }
        (AgentTranscriptItem::Elicitation(ea), AgentTranscriptItem::Elicitation(eb)) => {
            ea.id == eb.id && ea.resolved == eb.resolved
        }
        (
            AgentTranscriptItem::Compaction {
                id: id_a,
                tokens_before: ba,
                tokens_after: aa,
                error: ea,
            },
            AgentTranscriptItem::Compaction {
                id: id_b,
                tokens_before: bb,
                tokens_after: ab,
                error: eb,
            },
        ) => id_a == id_b && ba == bb && aa == ab && ea == eb,
        (
            AgentTranscriptItem::Notice {
                id: id_a,
                text: ta,
                is_error: ea,
            },
            AgentTranscriptItem::Notice {
                id: id_b,
                text: tb,
                is_error: eb,
            },
        ) => id_a == id_b && ea == eb && ta.len() == tb.len(),
        (
            AgentTranscriptItem::Irc {
                id: id_a,
                body: ba,
                status: sa,
                ..
            },
            AgentTranscriptItem::Irc {
                id: id_b,
                body: bb,
                status: sb,
                ..
            },
        ) => id_a == id_b && sa == sb && ba.len() == bb.len(),
        _ => false,
    }
}

fn sync_transcript_state_incremental(src: &AgentTranscriptState, dest: &mut AgentTranscriptState) {
    dest.agent_kind = src.agent_kind;
    if dest.status != src.status {
        dest.status.clone_from(&src.status);
    }
    if dest.agent_version != src.agent_version {
        dest.agent_version.clone_from(&src.agent_version);
    }
    if dest.session_id != src.session_id {
        dest.session_id.clone_from(&src.session_id);
    }
    if dest.session_title != src.session_title {
        dest.session_title.clone_from(&src.session_title);
    }
    if dest.cwd != src.cwd {
        dest.cwd.clone_from(&src.cwd);
    }
    if dest.config_options != src.config_options {
        dest.config_options.clone_from(&src.config_options);
    }
    if dest.slash_commands != src.slash_commands {
        dest.slash_commands.clone_from(&src.slash_commands);
    }
    if dest.plan != src.plan {
        dest.plan.clone_from(&src.plan);
    }
    if dest.plan_draft != src.plan_draft {
        dest.plan_draft.clone_from(&src.plan_draft);
    }
    if dest.subagents != src.subagents {
        dest.subagents.clone_from(&src.subagents);
    }
    if dest.usage != src.usage {
        dest.usage.clone_from(&src.usage);
    }
    if dest.model_context_windows.len() != src.model_context_windows.len() {
        dest.model_context_windows
            .clone_from(&src.model_context_windows);
    }
    if dest.compaction != src.compaction {
        dest.compaction.clone_from(&src.compaction);
    }
    if dest.retry != src.retry {
        dest.retry.clone_from(&src.retry);
    }
    if dest.queued_messages != src.queued_messages {
        dest.queued_messages.clone_from(&src.queued_messages);
    }
    dest.cancelling_turn = src.cancelling_turn;
    dest.replaying_history = src.replaying_history;
    if dest.startup_warnings != src.startup_warnings {
        dest.startup_warnings.clone_from(&src.startup_warnings);
    }
    if dest.active_mcp_servers.len() != src.active_mcp_servers.len() {
        dest.active_mcp_servers.clone_from(&src.active_mcp_servers);
    }
    if dest.pending_bash_context.len() != src.pending_bash_context.len() {
        dest.pending_bash_context
            .clone_from(&src.pending_bash_context);
    }

    // Incremental transcript item sync: reuse unchanged historical items without reallocating,
    // and append only newly streamed byte deltas onto growing Assistant/Thinking tails.
    if src.items.len() < dest.items.len() {
        dest.items.clone_from(&src.items);
    } else {
        let shared = dest.items.len();
        for i in 0..shared {
            let is_active_tool = matches!(
                &src.items[i],
                AgentTranscriptItem::Tool(tc) if tc.status == AgentToolStatus::Running
            ) || matches!(
                &dest.items[i],
                AgentTranscriptItem::Tool(tc) if tc.status == AgentToolStatus::Running
            );
            if !is_active_tool && items_same_fast(&dest.items[i], &src.items[i]) {
                continue;
            }
            match (&mut dest.items[i], &src.items[i]) {
                (
                    AgentTranscriptItem::Assistant {
                        id: da,
                        text: dt,
                        started_ms: dts,
                    },
                    AgentTranscriptItem::Assistant {
                        id: sa,
                        text: st,
                        started_ms: sts,
                    },
                ) if da == sa && st.len() >= dt.len() && st.starts_with(dt.as_str()) => {
                    if st.len() > dt.len() {
                        dt.push_str(&st[dt.len()..]);
                    }
                    *dts = *sts;
                }
                (
                    AgentTranscriptItem::Thinking {
                        id: da,
                        text: dt,
                        collapsed: dc,
                        started_ms: dstart,
                        duration_ms: ddur,
                    },
                    AgentTranscriptItem::Thinking {
                        id: sa,
                        text: st,
                        collapsed: sc,
                        started_ms: sstart,
                        duration_ms: sdur,
                    },
                ) if da == sa && st.len() >= dt.len() && st.starts_with(dt.as_str()) => {
                    if st.len() > dt.len() {
                        dt.push_str(&st[dt.len()..]);
                    }
                    *dc = *sc;
                    *dstart = *sstart;
                    *ddur = *sdur;
                }
                _ => {
                    dest.items[i].clone_from(&src.items[i]);
                }
            }
        }
        if src.items.len() > shared {
            dest.items.extend(src.items[shared..].iter().cloned());
        }
    }

    dest.revision = src.revision;
    dest.pending_alert.clone_from(&src.pending_alert);
}

pub(crate) fn should_respawn_for_workspace_change(
    kind: AgentKind,
    old_cwd: &Path,
    new_cwd: &Path,
    is_sandboxed: bool,
) -> bool {
    if old_cwd != new_cwd && is_sandboxed {
        return true;
    }
    matches!(kind, AgentKind::ClaudeCode) || (kind == AgentKind::Pi && old_cwd != new_cwd)
}

enum SessionBackend {
    Acp(AcpWire),
    Claude(ClaudeWire),
    Codex(CodexWire),
    Pi(PiWire),
}

/// Lightweight cloneable handle to an `AgentSession`'s checkpoint store without
/// owning or extending the lifetime of the underlying agent child process.
#[derive(Clone)]
pub struct AgentCheckpointHandle {
    state: Arc<Mutex<AgentTranscriptState>>,
}

impl AgentCheckpointHandle {
    pub fn with_checkpoints_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::checkpoints::SessionCheckpointStore, &Path) -> R,
    ) -> R {
        let mut st = self.state.lock();
        st.ensure_checkpoints_session_id();
        let cwd = st.cwd.clone();
        let out = f(&mut st.checkpoints, &cwd);
        if !st.checkpoints.session_id.is_empty() {
            let _ = st.checkpoints.save();
        }
        st.bump();
        out
    }

    pub fn checkpoints_snapshot(&self) -> crate::checkpoints::SessionCheckpointStore {
        self.state.lock().checkpoints.clone()
    }
}

/// Cloneable background handle for tailing OMP subagent files off the UI thread.
#[derive(Clone)]
pub struct SubagentRefreshHandle {
    agent_kind: AgentKind,
    state: Arc<Mutex<AgentTranscriptState>>,
    subagent_tail_cache: Arc<Mutex<HashMap<String, (u64, u64, bool, u64)>>>,
    backfilled_completed: Arc<Mutex<HashSet<String>>>,
    parent_jsonl_cursor: Arc<Mutex<u64>>,
    cached_parent_jsonl: Arc<Mutex<Option<(String, PathBuf)>>>,
}

impl SubagentRefreshHandle {
    pub fn refresh_live_subagents(&self) {
        if self.agent_kind != AgentKind::Omp {
            return;
        }
        let (session_id, workers_to_check) = {
            let st = self.state.lock();
            let Some(sid) = st.session_id.clone() else {
                return;
            };
            let backfilled = self.backfilled_completed.lock();
            let ids: Vec<(String, bool)> = st
                .subagents
                .iter()
                .filter(|w| {
                    w.status == AgentToolStatus::Running || !backfilled.contains(&w.id)
                })
                .map(|w| (w.id.clone(), w.status == AgentToolStatus::Running))
                .collect();
            (sid, ids)
        };
        if workers_to_check.is_empty() {
            return;
        }

        let parent_path = {
            let cached = self.cached_parent_jsonl.lock().clone();
            if let Some((cached_sid, p)) = cached
                && cached_sid == session_id
                && p.is_file()
            {
                p
            } else if let Some(found) = find_omp_session_jsonl(&session_id) {
                *self.cached_parent_jsonl.lock() = Some((session_id.clone(), found.clone()));
                *self.parent_jsonl_cursor.lock() = 0;
                found
            } else {
                return;
            }
        };

        // 1. Tail newly appended complete lines from the parent session JSONL.
        let parent_chunk = {
            let mut cursor = self.parent_jsonl_cursor.lock();
            read_new_complete_lines(&parent_path, &mut cursor)
        };
        if let Some(chunk) = parent_chunk {
            let (parent_workers, parent_irc_blocks) =
                parse_omp_parent_jsonl_subagent_updates(&chunk);
            if !parent_workers.is_empty() || !parent_irc_blocks.is_empty() {
                let mut st = self.state.lock();
                if st.session_id.as_deref() != Some(session_id.as_str()) {
                    return;
                }
                if !parent_workers.is_empty() {
                    st.upsert_subagents(parent_workers);
                }
                if !parent_irc_blocks.is_empty() {
                    st.apply_parsed_irc_blocks(parent_irc_blocks);
                }
            }
        }

        // 2. Tail each running (or one-shot completed 0-tool) subagent's files.
        let Some(stem) = parent_path.file_stem().and_then(|s| s.to_str()) else {
            return;
        };
        let Some(parent_dir) = parent_path.parent() else {
            return;
        };
        let subagent_dir = parent_dir.join(stem);

        let now = now_unix_ms();
        let mut updates: Vec<(String, SubagentLiveActivity)> = Vec::new();
        let mut completed_checked: Vec<String> = Vec::new();
        {
            let mut cache = self.subagent_tail_cache.lock();
            for (worker_id, is_running) in workers_to_check {
                if !is_running {
                    completed_checked.push(worker_id.clone());
                }
                let (last_jsonl_len, last_md_len, last_has_tombstone, last_checked_ms) =
                    cache.get(&worker_id).copied().unwrap_or((0, 0, false, 0));
                if is_running && last_checked_ms > 0 && now.saturating_sub(last_checked_ms) < 250 {
                    continue;
                }
                if let Some((new_jsonl_len, new_md_len, new_has_tombstone, activity)) =
                    read_omp_subagent_live_activity_in_dir(
                        &subagent_dir,
                        &worker_id,
                        last_jsonl_len,
                        last_md_len,
                        last_has_tombstone,
                    )
                {
                    cache.insert(
                        worker_id.clone(),
                        (new_jsonl_len, new_md_len, new_has_tombstone, now),
                    );
                    updates.push((worker_id, activity));
                } else {
                    cache.insert(
                        worker_id,
                        (last_jsonl_len, last_md_len, last_has_tombstone, now),
                    );
                }
            }
        }
        if !completed_checked.is_empty() {
            let mut backfilled = self.backfilled_completed.lock();
            for id in completed_checked {
                backfilled.insert(id);
            }
        }

        if updates.is_empty() {
            return;
        }
        let mut st = self.state.lock();
        if st.session_id.as_deref() != Some(session_id.as_str()) {
            return;
        }
        let mut changed = false;
        for (worker_id, activity) in updates {
            if apply_subagent_live_activity(&mut st, &worker_id, activity) {
                changed = true;
            }
        }
        if changed {
            st.bump();
        }
    }
}

pub struct AgentSession {
    agent_kind: AgentKind,
    state: Arc<Mutex<AgentTranscriptState>>,
    backend: Arc<Mutex<Option<SessionBackend>>>,
    child: Mutex<Option<Child>>,
    sandbox_policy: AgentSandboxPolicy,
    binary_path: PathBuf,
    env_extra: Vec<(String, String)>,
    temp_files: Mutex<Vec<PathBuf>>,
    subagent_tail_cache: Arc<Mutex<HashMap<String, (u64, u64, bool, u64)>>>,
    backfilled_completed: Arc<Mutex<HashSet<String>>>,
    parent_jsonl_cursor: Arc<Mutex<u64>>,
    cached_parent_jsonl: Arc<Mutex<Option<(String, PathBuf)>>>,
    local_bash_cancel: Arc<AtomicBool>,
}

impl AgentSession {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        agent_kind: AgentKind,
        cwd: PathBuf,
        resume_session_id: Option<String>,
        continue_latest: bool,
        binary_override: Option<&str>,
        mcp_servers: Vec<McpServerEntry>,
        env_extra: Vec<(String, String)>,
        sandbox_policy: AgentSandboxPolicy,
    ) -> Result<Self> {
        let Some(binary_path) = resolve_agent_binary(agent_kind, binary_override) else {
            bail!(
                "Could not locate `{}` binary. {}",
                agent_kind.cli_binary_name(),
                agent_kind.install_hint()
            );
        };

        let state = Arc::new(Mutex::new(AgentTranscriptState::new(
            agent_kind,
            cwd.clone(),
            mcp_servers.clone(),
        )));
        let backend: Arc<Mutex<Option<SessionBackend>>> = Arc::new(Mutex::new(None));
        let mut temp_files = Vec::new();

        let child = match agent_kind {
            AgentKind::Emu => spawn_emu_acp_session(
                &binary_path,
                cwd,
                resume_session_id,
                mcp_servers,
                &env_extra,
                &sandbox_policy,
                Arc::clone(&state),
                Arc::clone(&backend),
            )?,
            AgentKind::Omp => spawn_omp_acp_session(
                &binary_path,
                cwd,
                resume_session_id,
                mcp_servers,
                &env_extra,
                &sandbox_policy,
                Arc::clone(&state),
                Arc::clone(&backend),
                &mut temp_files,
            )?,
            AgentKind::Antigravity => spawn_antigravity_acp_session(
                &binary_path,
                cwd,
                resume_session_id,
                mcp_servers,
                &env_extra,
                &sandbox_policy,
                Arc::clone(&state),
                Arc::clone(&backend),
            )?,
            AgentKind::ClaudeCode => {
                let (mut ch, wire, mcp_temp) = spawn_claude_process(
                    &binary_path,
                    &cwd,
                    resume_session_id.as_deref(),
                    continue_latest,
                    &mcp_servers,
                    &env_extra,
                    &sandbox_policy,
                    Arc::clone(&state),
                )?;
                if let Some(p) = mcp_temp {
                    temp_files.push(p);
                }
                let stdout = ch.stdout.take().context("claude stdout unavailable")?;
                *backend.lock() = Some(SessionBackend::Claude(wire));
                spawn_claude_reader(stdout, Arc::clone(&state), Arc::clone(&backend));
                ch
            }
            AgentKind::Codex => {
                let (mut ch, wire) = spawn_codex_process(
                    &binary_path,
                    &cwd,
                    resume_session_id,
                    &env_extra,
                    &sandbox_policy,
                    Arc::clone(&state),
                )?;
                let stdout = ch
                    .stdout
                    .take()
                    .context("codex app-server stdout unavailable")?;
                *backend.lock() = Some(SessionBackend::Codex(wire));
                spawn_codex_reader(stdout, Arc::clone(&state), Arc::clone(&backend));
                ch
            }
            AgentKind::Pi => {
                let (mut ch, wire) = spawn_pi_process(
                    &binary_path,
                    &cwd,
                    resume_session_id.as_deref(),
                    continue_latest,
                    &env_extra,
                    &sandbox_policy,
                    Arc::clone(&state),
                )?;
                let stdout = ch.stdout.take().context("pi RPC stdout unavailable")?;
                *backend.lock() = Some(SessionBackend::Pi(wire));
                spawn_pi_reader(stdout, Arc::clone(&state), Arc::clone(&backend));
                ch
            }
        };

        Ok(Self {
            agent_kind,
            state,
            backend,
            child: Mutex::new(Some(child)),
            sandbox_policy,
            binary_path,
            env_extra,
            temp_files: Mutex::new(temp_files),
            subagent_tail_cache: Arc::new(Mutex::new(HashMap::new())),
            backfilled_completed: Arc::new(Mutex::new(HashSet::new())),
            parent_jsonl_cursor: Arc::new(Mutex::new(0)),
            cached_parent_jsonl: Arc::new(Mutex::new(None)),
            local_bash_cancel: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn agent_kind(&self) -> AgentKind {
        self.agent_kind
    }

    pub fn has_pending_subagent_refresh(&self) -> bool {
        if self.agent_kind != AgentKind::Omp {
            return false;
        }
        let st = self.state.lock();
        let backfilled = self.backfilled_completed.lock();
        st.subagents.iter().any(|w| {
            w.status == AgentToolStatus::Running || !backfilled.contains(&w.id)
        })
    }

    pub fn subagent_refresh_handle(&self) -> SubagentRefreshHandle {
        SubagentRefreshHandle {
            agent_kind: self.agent_kind,
            state: Arc::clone(&self.state),
            subagent_tail_cache: Arc::clone(&self.subagent_tail_cache),
            backfilled_completed: Arc::clone(&self.backfilled_completed),
            parent_jsonl_cursor: Arc::clone(&self.parent_jsonl_cursor),
            cached_parent_jsonl: Arc::clone(&self.cached_parent_jsonl),
        }
    }

    /// Tails the OMP parent session JSONL and subagent transcripts/artifacts on disk to backfill
    /// live tool calls, completion/cancellation status, outputs, and bidirectional IRC messages.
    pub fn refresh_live_subagents(&self) {
        self.subagent_refresh_handle().refresh_live_subagents();
    }

    pub fn sandbox_policy(&self) -> &AgentSandboxPolicy {
        &self.sandbox_policy
    }

    pub fn set_wakeup(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        self.state.lock().wakeup = WakeupHook(Some(cb));
    }

    pub fn snapshot(&self) -> AgentTranscriptState {
        self.state.lock().clone()
    }

    /// Incrementally synchronizes `dest` with live session state without re-cloning
    /// immutable historical transcript items. On long chats during streaming, only the
    /// changed tail item(s) and small metadata fields are cloned.
    pub fn sync_snapshot_into(&self, dest: &mut AgentTranscriptState) -> bool {
        let st = self.state.lock();
        if dest.revision == st.revision {
            return false;
        }
        sync_transcript_state_incremental(&st, dest);
        true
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
        self.send_prompt_with_images(raw_text, Vec::new());
    }

    pub fn send_prompt_with_images(&self, raw_text: &str, images: Vec<AgentImageAttachment>) {
        self.send_prompt_with_display(raw_text, raw_text, images);
    }

    /// Sends a prompt where the user bubble displays `display_raw` while the backend receives
    /// `wire_raw` (with any pending `!cmd` local bash context prepended automatically).
    pub fn send_prompt_with_display(
        &self,
        display_raw: &str,
        wire_raw: &str,
        images: Vec<AgentImageAttachment>,
    ) {
        let display_text = display_raw.trim();
        let wire_base = wire_raw.trim();
        if display_text.is_empty() && wire_base.is_empty() && images.is_empty() {
            return;
        }
        let (
            session_id,
            is_streaming,
            sel_model,
            sel_effort,
            sel_mode,
            effective_wire,
            local_user_id,
            clean_display_out,
        ) = {
            let mut st = self.state.lock();
            st.replaying_history = false;
            let effective_wire = if st.pending_bash_context.is_empty() {
                wire_base.to_string()
            } else {
                let prefix = st.pending_bash_context.drain(..).collect::<Vec<_>>().join("\n\n");
                if wire_base.is_empty() {
                    prefix
                } else {
                    format!("{prefix}\n\n{wire_base}")
                }
            };
            let clean_display = sanitize_user_message_for_display(display_text).into_owned();
            if st.cancelling_turn {
                // Previous turn is still unwinding cancellation on the ACP backend; queue
                // in chat so it drains automatically the instant cancellation finishes.
                st.enqueue_pending_message_with_display(
                    &clean_display,
                    Some(effective_wire),
                    images,
                );
                return;
            }
            let busy = matches!(st.status, AgentRunStatus::Streaming);
            let supports_mid_turn_steer = matches!(
                self.agent_kind,
                AgentKind::Emu | AgentKind::Omp | AgentKind::Codex | AgentKind::Pi
            );
            if busy {
                if supports_mid_turn_steer {
                    let distinct_wire =
                        (effective_wire != clean_display).then(|| effective_wire.clone());
                    st.queued_messages.push(AgentQueuedMessage {
                        id: Uuid::new_v4().to_string(),
                        text: clean_display.clone(),
                        wire_text: distinct_wire,
                        images: images.clone(),
                        is_steering: true,
                    });
                    st.bump();
                    (
                        st.session_id.clone(),
                        true,
                        None,
                        None,
                        None,
                        effective_wire,
                        String::new(),
                        clean_display,
                    )
                } else {
                    // Claude Code & Antigravity queue follow-ups locally and drain on turn end.
                    st.enqueue_pending_message_with_display(
                        &clean_display,
                        Some(effective_wire),
                        images,
                    );
                    return;
                }
            } else {
                let local_id = Uuid::new_v4().to_string();
                st.items.push(AgentTranscriptItem::User {
                    id: local_id.clone(),
                    text: clean_display.clone(),
                    images: images.clone(),
                    timestamp_ms: now_unix_ms(),
                });
                st.last_local_user_msg_id = Some(local_id.clone());
                st.echo_suppress_msg_id = None;
                st.ensure_session_title_from_prompt(&clean_display);
                st.status = AgentRunStatus::Streaming;
                st.usage.turn_started_ms = Some(now_unix_ms());
                st.compaction = None;
                st.retry = None;
                let m = st.config_option("model").map(|c| c.current_value.clone());
                let e = st
                    .config_option("thought_level")
                    .map(|c| c.current_value.clone());
                let md = st.config_option("mode").map(|c| c.current_value.clone());
                st.bump();
                (
                    st.session_id.clone(),
                    false,
                    m,
                    e,
                    md,
                    effective_wire,
                    local_id,
                    clean_display,
                )
            }
        };

        let wire_text = effective_wire.as_str();
        let mut guard = self.backend.lock();
        let Some(backend) = guard.as_mut() else {
            return;
        };
        match backend {
            SessionBackend::Acp(wire) => {
                if is_streaming {
                    if let Some(sid) = session_id {
                        let _ = wire.send_steering(&sid, wire_text, &images, true);
                    }
                } else if wire.active_prompt_id.is_some() || wire.cancelling_prompt_id.is_some() {
                    // Race guard: an earlier ACP prompt/cancel is still in-flight on the wire.
                    // Roll back the optimistic user bubble and queue cleanly in chat instead of
                    // overwriting `active_prompt_id` or hitting a "being cancelled" RPC error.
                    let mut st = self.state.lock();
                    if let Some(pos) = st.items.iter().rposition(|it| {
                        matches!(it, AgentTranscriptItem::User { id, .. } if id == &local_user_id)
                    }) {
                        st.items.remove(pos);
                    }
                    if st.last_local_user_msg_id.as_deref() == Some(local_user_id.as_str()) {
                        st.last_local_user_msg_id = None;
                    }
                    let distinct_wire = (effective_wire != clean_display_out).then_some(effective_wire);
                    st.queued_messages.push(AgentQueuedMessage {
                        id: local_user_id,
                        text: clean_display_out,
                        wire_text: distinct_wire,
                        images,
                        is_steering: false,
                    });
                    if wire.cancelling_prompt_id.is_some() {
                        st.cancelling_turn = true;
                        st.status = AgentRunStatus::Idle;
                        st.usage.turn_started_ms = None;
                    }
                    st.bump();
                } else if let Some(sid) = session_id {
                    wire.active_prompt_payload = Some(AcpInFlightPrompt {
                        local_user_id,
                        display_text: clean_display_out,
                        wire_text: effective_wire.clone(),
                        images: images.clone(),
                    });
                    if !wire.send_prompt(&sid, wire_text, &images) {
                        wire.active_prompt_payload = None;
                        let mut st = self.state.lock();
                        st.status = AgentRunStatus::Error(format!(
                            "Failed to write prompt to {} ACP",
                            self.agent_kind.display_name()
                        ));
                        st.bump();
                    }
                } else {
                    wire.pending_prompts
                        .push_back((wire_text.to_string(), images));
                }
            }
            SessionBackend::Claude(wire) => {
                if !wire.send_user_message(wire_text, &images) {
                    let mut st = self.state.lock();
                    st.status = AgentRunStatus::Error(
                        "Failed to write prompt to Claude Code".to_string(),
                    );
                    st.bump();
                }
            }
            SessionBackend::Codex(wire) => {
                if is_streaming {
                    let _ = wire.send_turn_steer(wire_text, &images);
                } else if !wire.send_turn_start(
                    wire_text,
                    &images,
                    sel_model.as_deref(),
                    sel_effort.as_deref(),
                    sel_mode.as_deref(),
                ) {
                    let mut st = self.state.lock();
                    st.status =
                        AgentRunStatus::Error("Failed to write turn to Codex app-server".into());
                    st.bump();
                }
            }
            SessionBackend::Pi(wire) => {
                if is_streaming {
                    let _ = wire.send_steering(wire_text, &images, true);
                } else if wire.initialized {
                    if !wire.send_prompt(wire_text, &images) {
                        let mut st = self.state.lock();
                        st.status =
                            AgentRunStatus::Error("Failed to write prompt to Pi RPC".into());
                        st.bump();
                    }
                } else {
                    wire.pending_prompts
                        .push_back((wire_text.to_string(), images));
                }
            }
        }
    }

    /// Appends an instant local informational or error notice into the transcript
    /// without invoking the LLM backend.
    pub fn push_notice(&self, text: impl Into<String>, is_error: bool) {
        self.state.lock().append_notice(text, is_error);
    }

    /// Executes a shell command directly in the session workspace (`!cmd` / `!!cmd` / `/bash cmd`),
    /// streaming live output into a transcript Shell tool card without an LLM round-trip.
    pub fn run_local_bash(
        &self,
        command: &str,
        display_user_text: &str,
        include_in_context: bool,
    ) {
        self.local_bash_cancel.store(false, Ordering::Release);
        spawn_local_bash_into_state(
            Arc::clone(&self.state),
            Arc::clone(&self.local_bash_cancel),
            command.to_string(),
            display_user_text.to_string(),
            include_in_context,
        );
    }

    /// Holds a message locally in the client-side queue while the agent is busy
    /// (first Enter), so it waits until the active turn finishes unless promoted
    /// immediately (second Enter / "Send now"). When idle, sends immediately.
    pub fn queue_message(&self, raw_text: &str) -> Option<String> {
        self.queue_message_with_images(raw_text, Vec::new())
    }

    pub fn queue_message_with_images(
        &self,
        raw_text: &str,
        images: Vec<AgentImageAttachment>,
    ) -> Option<String> {
        self.queue_message_with_display(raw_text, raw_text, images)
    }

    pub fn queue_message_with_display(
        &self,
        display_raw: &str,
        wire_raw: &str,
        images: Vec<AgentImageAttachment>,
    ) -> Option<String> {
        let display_text = display_raw.trim();
        let wire_text = wire_raw.trim();
        if display_text.is_empty() && wire_text.is_empty() && images.is_empty() {
            return None;
        }
        let mut st = self.state.lock();
        if !st.cancelling_turn
            && !matches!(
                st.status,
                AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
            )
        {
            drop(st);
            self.send_prompt_with_display(display_text, wire_text, images);
            return None;
        }
        Some(st.enqueue_pending_message_with_display(
            display_text,
            Some(wire_text.to_string()),
            images,
        ))
    }

    /// Promotes a locally queued message to immediate mid-turn steering (second Enter
    /// or "Send now"), or sends it as a normal prompt if the session became idle.
    pub fn promote_queued_message(&self, target_id: Option<&str>) -> bool {
        let action = {
            let mut st = self.state.lock();
            if st.cancelling_turn {
                // Cancellation is unwinding on the ACP backend; prioritize this item at the front
                // of the queue so it fires immediately when cancellation finishes.
                if let Some(tid) = target_id
                    && let Some(pos) = st
                        .queued_messages
                        .iter()
                        .position(|q| !q.is_steering && q.id == tid)
                {
                    let item = st.queued_messages.remove(pos);
                    st.queued_messages.insert(0, item);
                    st.bump();
                }
                return false;
            }
            if matches!(
                st.status,
                AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
            ) {
                if self.agent_kind == AgentKind::Antigravity {
                    // Antigravity ACP does not expose `_session/steering`; move target to front of local queue.
                    if let Some(tid) = target_id
                        && let Some(pos) = st
                            .queued_messages
                            .iter()
                            .position(|q| !q.is_steering && q.id == tid)
                    {
                        let item = st.queued_messages.remove(pos);
                        st.queued_messages.insert(0, item);
                        st.bump();
                    }
                    return false;
                }
                st.promote_pending_message_with_images(target_id).map(
                    |(_, wire_text, images)| {
                        (
                            true,
                            st.session_id.clone(),
                            wire_text.clone(),
                            wire_text,
                            images,
                        )
                    },
                )
            } else {
                let idx = target_id
                    .and_then(|tid| {
                        st.queued_messages
                            .iter()
                            .position(|q| !q.is_steering && q.id == tid)
                    })
                    .or_else(|| st.queued_messages.iter().position(|q| !q.is_steering));
                idx.map(|i| {
                    let msg = st.queued_messages.remove(i);
                    let wire = msg.wire_payload().to_string();
                    st.bump();
                    (false, st.session_id.clone(), msg.text, wire, msg.images)
                })
            }
        };

        let Some((is_busy, sid, display_text, wire_text, images)) = action else {
            return false;
        };

        if is_busy {
            let mut guard = self.backend.lock();
            if let Some(backend) = guard.as_mut() {
                match backend {
                    SessionBackend::Acp(wire) => {
                        if let Some(sid) = sid {
                            let _ = wire.send_steering(&sid, &wire_text, &images, true);
                        }
                    }
                    SessionBackend::Claude(wire) => {
                        let _ = wire.send_user_message(&wire_text, &images);
                    }
                    SessionBackend::Codex(wire) => {
                        let _ = wire.send_turn_steer(&wire_text, &images);
                    }
                    SessionBackend::Pi(wire) => {
                        let _ = wire.send_steering(&wire_text, &images, true);
                    }
                }
            }
        } else {
            self.send_prompt_with_display(&display_text, &wire_text, images);
        }
        true
    }

    /// Removes a queued or steering message by ID.
    pub fn remove_queued_message(&self, target_id: &str) -> Option<String> {
        self.state.lock().remove_pending_message(target_id)
    }

    /// Interrupts the active turn (if busy) and immediately moves a queued or steering
    /// message into the live session as the next user turn, preserving any other queued items.
    pub fn interrupt_and_send_queued(&self, target_id: Option<&str>) -> bool {
        // Lock `backend` before `state` to match `process_acp_line` lock order.
        let send_now = {
            let mut guard = self.backend.lock();
            let mut st = self.state.lock();
            let Some(mut msg) = st.take_message_for_session(target_id) else {
                return false;
            };
            let was_busy = matches!(
                st.status,
                AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
            );
            let sid = st.session_id.clone();

            if let Some(SessionBackend::Acp(wire)) = guard.as_mut()
                && (wire.active_prompt_id.is_some() || wire.cancelling_prompt_id.is_some())
            {
                // ACP rejects `session/prompt` while an earlier turn is still cancelling;
                // issue cancel (if not already sent) and stage `msg` at the front of the
                // chat queue so it drains automatically the instant cancellation completes.
                if wire.cancelling_prompt_id.is_none() {
                    if let Some(sid) = sid.as_deref() {
                        wire.send_cancel(sid);
                    }
                    wire.cancelling_prompt_id = wire.active_prompt_id;
                }
                msg.is_steering = false;
                st.queued_messages.insert(0, msg);
                st.cancelling_turn = true;
                st.status = AgentRunStatus::Idle;
                st.usage.turn_started_ms = None;
                st.bump();
                return true;
            }

            if was_busy {
                st.status = AgentRunStatus::Idle;
                st.usage.turn_started_ms = None;
                st.bump();
                if let Some(backend) = guard.as_mut() {
                    match backend {
                        SessionBackend::Acp(wire) => {
                            if let Some(sid) = sid {
                                wire.send_cancel(&sid);
                            }
                        }
                        SessionBackend::Claude(wire) => {
                            let _ = wire.send_interrupt();
                        }
                        SessionBackend::Codex(wire) => {
                            let _ = wire.send_turn_interrupt();
                        }
                        SessionBackend::Pi(wire) => {
                            wire.send_abort();
                        }
                    }
                }
            }
            msg
        };

        let wire = send_now.wire_payload().to_string();
        self.send_prompt_with_display(&send_now.text, &wire, send_now.images);
        true
    }

    /// Sends a mid-turn steering (`is_steering = true`) or post-turn follow-up (`is_steering = false`)
    /// message using the active backend's native queue/steering mechanism.
    pub fn send_steering(&self, raw_text: &str, is_steering: bool) {
        self.send_steering_with_images(raw_text, Vec::new(), is_steering);
    }

    pub fn send_steering_with_images(
        &self,
        raw_text: &str,
        images: Vec<AgentImageAttachment>,
        is_steering: bool,
    ) {
        self.send_steering_with_display(raw_text, raw_text, images, is_steering);
    }

    pub fn send_steering_with_display(
        &self,
        display_raw: &str,
        wire_raw: &str,
        images: Vec<AgentImageAttachment>,
        is_steering: bool,
    ) {
        let display_text = display_raw.trim();
        let wire_text = wire_raw.trim();
        if display_text.is_empty() && wire_text.is_empty() && images.is_empty() {
            return;
        }
        let sid = {
            let mut st = self.state.lock();
            let clean_display = sanitize_user_message_for_display(display_text).into_owned();
            if st.cancelling_turn {
                st.enqueue_pending_message_with_display(
                    &clean_display,
                    Some(wire_text.to_string()),
                    images,
                );
                return;
            }
            if !matches!(
                st.status,
                AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
            ) {
                drop(st);
                self.send_prompt_with_display(display_text, wire_text, images);
                return;
            }
            // Antigravity ACP has no `_session/steering`, so always hold in the local follow-up
            // queue (even when `is_steering` is requested) so messages are never dropped on turn end.
            if self.agent_kind == AgentKind::Antigravity
                || (self.agent_kind == AgentKind::ClaudeCode && !is_steering)
            {
                st.enqueue_pending_message_with_display(
                    &clean_display,
                    Some(wire_text.to_string()),
                    images,
                );
                return;
            }
            let distinct_wire = (wire_text != clean_display).then(|| wire_text.to_string());
            st.queued_messages.push(AgentQueuedMessage {
                id: Uuid::new_v4().to_string(),
                text: clean_display,
                wire_text: distinct_wire,
                images: images.clone(),
                is_steering,
            });
            st.bump();
            st.session_id.clone()
        };
        let mut guard = self.backend.lock();
        if let Some(backend) = guard.as_mut() {
            match backend {
                SessionBackend::Acp(wire) => {
                    if matches!(wire.agent_kind, AgentKind::Emu | AgentKind::Omp)
                        && let Some(sid) = sid
                    {
                        let _ = wire.send_steering(&sid, wire_text, &images, is_steering);
                    }
                }
                SessionBackend::Claude(wire) => {
                    let _ = wire.send_user_message(wire_text, &images);
                }
                SessionBackend::Codex(wire) => {
                    let _ = wire.send_turn_steer(wire_text, &images);
                }
                SessionBackend::Pi(wire) => {
                    let _ = wire.send_steering(wire_text, &images, is_steering);
                }
            }
        }
    }

    pub fn cancel_turn(&self) {
        self.local_bash_cancel.store(true, Ordering::Release);
        let sid = self.state.lock().session_id.clone();
        let mut acp_cancelling = false;
        {
            let mut guard = self.backend.lock();
            if let Some(backend) = guard.as_mut() {
                match backend {
                    SessionBackend::Acp(wire) => {
                        if let Some(sid) = sid {
                            wire.send_cancel(&sid);
                        }
                        if wire.active_prompt_id.is_some() {
                            wire.cancelling_prompt_id = wire.active_prompt_id;
                        }
                        wire.cancel_retry_attempts = 0;
                        acp_cancelling = wire.cancelling_prompt_id.is_some();
                    }
                    SessionBackend::Claude(wire) => {
                        let _ = wire.send_interrupt();
                    }
                    SessionBackend::Codex(wire) => {
                        let _ = wire.send_turn_interrupt();
                    }
                    SessionBackend::Pi(wire) => {
                        wire.send_abort();
                    }
                }
            }
        }
        let mut st = self.state.lock();
        st.cancelling_turn = acp_cancelling;
        if matches!(
            st.status,
            AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
        ) {
            st.finalize_trailing_thinking();
            st.status = AgentRunStatus::Idle;
            st.usage.turn_started_ms = None;
            st.queued_messages.clear();
            st.bump();
        } else if acp_cancelling {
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
        let mut guard = self.backend.lock();
        if let Some(backend) = guard.as_mut() {
            match backend {
                SessionBackend::Acp(wire) => {
                    if let Some(sid) = sid {
                        let _ = wire.send_set_config(&sid, &wire_config_id, value);
                    }
                }
                SessionBackend::Claude(wire) => {
                    let _ = wire.send_set_config(&wire_config_id, value);
                    if wire_config_id == "model"
                        && let Some(effs) = wire.model_efforts.get(value).cloned()
                    {
                        let mut st = self.state.lock();
                        let cur = st
                            .config_option("thought_level")
                            .map(|c| c.current_value.clone())
                            .unwrap_or_default();
                        st.upsert_config_option(crate::agent_backends::effort_config_option(
                            &effs, &cur,
                        ));
                        st.bump();
                    }
                }
                SessionBackend::Codex(wire) => {
                    if wire_config_id == "model"
                        && let Some((def_eff, choices)) = wire.model_efforts.get(value).cloned()
                    {
                        let mut st = self.state.lock();
                        st.upsert_config_option(AgentConfigOption {
                            id: "thought_level".into(),
                            name: "Reasoning Effort".into(),
                            category: "thought_level".into(),
                            current_value: def_eff,
                            options: choices,
                        });
                        st.bump();
                    }
                }
                SessionBackend::Pi(wire) => {
                    let _ = wire.send_set_config(&wire_config_id, value);
                }
            }
        }
    }

    /// Hot-reloads permission/sandbox/network policy on a live first-party `AgentKind::Emu`
    /// session without respawning the subprocess. Returns `true` if sent live.
    pub fn hot_reload_policy(&self, policy: &AgentSandboxPolicy) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = self.state.lock().session_id.clone();
        let Some(sid) = sid else {
            return false;
        };
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            let params = json!({
                "sessionId": sid,
                "permissionMode": policy.permission_mode.wire_str(),
                "sandboxMode": policy.sandbox_mode.wire_str(),
                "networkAccess": !policy.is_sandboxed() || policy.network_access,
            });
            return wire.send_emu_request(emu_protocol::emu_ext::METHOD_EMU_POLICY_UPDATE, params);
        }
        false
    }

    /// Hot-reloads MCP servers on a live `AgentKind::Emu` session without respawn.
    pub fn hot_reload_mcp(&self, servers: &[McpServerEntry]) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = {
            let mut st = self.state.lock();
            st.startup_warnings.clear();
            st.bump();
            st.session_id.clone()
        };
        let Some(sid) = sid else {
            return false;
        };
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            let mcp = encode_acp_mcp_servers_filtered(servers, true, true);
            let params = json!({
                "sessionId": sid,
                "mcpServers": mcp,
            });
            return wire.send_emu_request(emu_protocol::emu_ext::METHOD_EMU_MCP_RELOAD, params);
        }
        false
    }

    /// Hot-reloads skills on a live `AgentKind::Emu` session.
    pub fn hot_reload_skills(&self) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = self.state.lock().session_id.clone();
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_SKILLS_RELOAD,
                json!({ "sessionId": sid }),
            );
        }
        false
    }

    /// Hot-reloads Vault/OAuth credentials on a live `AgentKind::Emu` session.
    pub fn hot_reload_auth(&self, providers: &[String]) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_AUTH_UPDATE,
                json!({ "providers": providers }),
            );
        }
        false
    }

    /// Hot-reloads a single Emu config key on a live `AgentKind::Emu` session.
    pub fn hot_reload_config(&self, key: &str, value: Value) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_CONFIG_UPDATE,
                json!({ "key": key, "value": value }),
            );
        }
        false
    }

    /// Sends a live steering message directly to a running Emu subagent worker.
    pub fn steer_subagent(&self, subagent_id: &str, message: &str) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = self.state.lock().session_id.clone();
        let Some(sid) = sid else {
            return false;
        };
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_SUBAGENT_STEER,
                json!({
                    "sessionId": sid,
                    "subagentId": subagent_id,
                    "message": message,
                }),
            );
        }
        false
    }

    /// Reverts the last turn via Emu's Git shadow snapshot (`_emu/undo`).
    pub fn undo_turn(&self) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = self.state.lock().session_id.clone();
        let Some(sid) = sid else {
            return false;
        };
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_UNDO,
                json!({ "sessionId": sid }),
            );
        }
        false
    }

    /// Re-applies the last undone turn via Emu's Git shadow snapshot (`_emu/redo`).
    pub fn redo_turn(&self) -> bool {
        if self.agent_kind != AgentKind::Emu {
            return false;
        }
        let sid = self.state.lock().session_id.clone();
        let Some(sid) = sid else {
            return false;
        };
        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            return wire.send_emu_request(
                emu_protocol::emu_ext::METHOD_EMU_REDO,
                json!({ "sessionId": sid }),
            );
        }
        false
    }

    pub fn checkpoint_handle(&self) -> AgentCheckpointHandle {
        AgentCheckpointHandle {
            state: Arc::clone(&self.state),
        }
    }

    pub fn with_checkpoints_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::checkpoints::SessionCheckpointStore, &Path) -> R,
    ) -> R {
        self.checkpoint_handle().with_checkpoints_mut(f)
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

        let mut guard = self.backend.lock();
        if let Some(backend) = guard.as_mut() {
            match backend {
                SessionBackend::Acp(wire) => {
                    if let Some(rpc_id) = rpc_id {
                        let _ = wire.send_permission_response(rpc_id, option_id);
                    }
                }
                SessionBackend::Claude(wire) => {
                    let _ = wire.send_permission_response(prompt_id, option_id);
                }
                SessionBackend::Codex(wire) => {
                    let _ = wire.send_permission_response(prompt_id, option_id);
                }
                SessionBackend::Pi(wire) => {
                    let _ = wire.send_permission_response(prompt_id, option_id);
                }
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

        let mut guard = self.backend.lock();
        if let Some(backend) = guard.as_mut() {
            match backend {
                SessionBackend::Acp(wire) => {
                    if let Some(rpc_id) = rpc_id {
                        let _ = wire.send_elicitation_response(rpc_id, action, content);
                    }
                }
                SessionBackend::Claude(wire) => {
                    let _ = wire.send_elicitation_response(prompt_id, action, content);
                }
                SessionBackend::Codex(wire) => {
                    let _ = wire.send_elicitation_response(prompt_id, action, content);
                }
                SessionBackend::Pi(wire) => {
                    let _ = wire.send_elicitation_response(prompt_id, action, content);
                }
            }
        }
    }

    /// Resolves a plan-review elicitation (`Approve and execute` / `Refine plan`), optionally
    /// following up immediately via steering/prompt so revision notes reach the agent right away.
    pub fn respond_plan_review(
        &self,
        prompt_id: &str,
        field_key: &str,
        option_value: &str,
        label: &str,
        follow_up_text: Option<&str>,
    ) {
        let mut obj = serde_json::Map::new();
        obj.insert(field_key.to_string(), json!(option_value));
        self.respond_elicitation(prompt_id, "accept", Some(Value::Object(obj)), label);
        if let Some(text) = follow_up_text.map(str::trim).filter(|s| !s.is_empty()) {
            self.send_steering(text, true);
        }
    }

    /// Starts a fresh session with an updated MCP server set and optional new working
    /// directory (e.g. a mounted LayerFS isolated workspace). Reuses the live process
    /// for unsandboxed ACP/Codex/Pi-same-cwd, or respawns cleanly when required (including
    /// any cwd change while sandboxed, since macOS Seatbelt profiles are immutable after exec).
    pub fn reset_with_workspace(&self, cwd: PathBuf, mcp_servers: Vec<McpServerEntry>) {
        let old_cwd = {
            let mut st = self.state.lock();
            let prev = st.cwd.clone();
            st.cwd = cwd.clone();
            st.items.clear();
            st.plan.clear();
            st.plan_draft = AgentPlanDraft::default();
            st.subagents.clear();
            st.queued_messages.clear();
            st.cancelling_turn = false;
            st.replaying_history = false;
            st.startup_warnings.clear();
            st.compaction = None;
            st.retry = None;
            st.usage = AgentUsageMetrics::default();
            st.session_id = None;
            st.session_title = None;
            st.active_mcp_servers = mcp_servers.clone();
            st.status = AgentRunStatus::Connecting;
            st.bump();
            prev
        };
        self.subagent_tail_cache.lock().clear();
        self.backfilled_completed.lock().clear();
        *self.parent_jsonl_cursor.lock() = 0;
        *self.cached_parent_jsonl.lock() = None;

        let mut needs_respawn = should_respawn_for_workspace_change(
            self.agent_kind,
            &old_cwd,
            &cwd,
            self.sandbox_policy.is_sandboxed(),
        );
        if !needs_respawn {
            let mut guard = self.backend.lock();
            match guard.as_mut() {
                Some(SessionBackend::Acp(wire)) => {
                    wire.cwd = cwd.clone();
                    wire.mcp_servers = mcp_servers.clone();
                    wire.resume_session_id = None;
                    wire.active_prompt_id = None;
                    wire.cancelling_prompt_id = None;
                    wire.active_prompt_payload = None;
                    wire.cancel_retry_active = false;
                    wire.cancel_retry_attempts = 0;
                    let _ = wire.send_session_new();
                }
                Some(SessionBackend::Codex(wire)) => {
                    let mode = self
                        .state
                        .lock()
                        .config_option("mode")
                        .map(|c| c.current_value.clone())
                        .unwrap_or_else(|| "on-request".into());
                    wire.cwd = cwd.clone();
                    wire.resume_session_id = None;
                    wire.thread_id = None;
                    wire.active_turn_id = None;
                    wire.pending_requests.clear();
                    let _ = wire.send_thread_start(&mode);
                }
                Some(SessionBackend::Pi(wire)) => {
                    wire.pending_ui.clear();
                    let _ = wire.send_new_session();
                }
                _ => {
                    needs_respawn = true;
                }
            }
        }

        if needs_respawn {
            *self.backend.lock() = None;
            if let Some(mut old) = self.child.lock().take() {
                let _ = old.kill();
                let _ = old.wait();
            }
            for p in self.temp_files.lock().drain(..) {
                let _ = fs::remove_file(p);
            }
            match self.agent_kind {
                AgentKind::Emu => {
                    match spawn_emu_acp_session(
                        &self.binary_path,
                        cwd,
                        None,
                        mcp_servers,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                        Arc::clone(&self.backend),
                    ) {
                        Ok(ch) => {
                            *self.child.lock() = Some(ch);
                        }
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
                AgentKind::Omp => {
                    let mut temp_files = Vec::new();
                    match spawn_omp_acp_session(
                        &self.binary_path,
                        cwd,
                        None,
                        mcp_servers,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                        Arc::clone(&self.backend),
                        &mut temp_files,
                    ) {
                        Ok(ch) => {
                            if !temp_files.is_empty() {
                                self.temp_files.lock().extend(temp_files);
                            }
                            *self.child.lock() = Some(ch);
                        }
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
                AgentKind::Antigravity => {
                    match spawn_antigravity_acp_session(
                        &self.binary_path,
                        cwd,
                        None,
                        mcp_servers,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                        Arc::clone(&self.backend),
                    ) {
                        Ok(ch) => {
                            *self.child.lock() = Some(ch);
                        }
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
                AgentKind::Codex => {
                    match spawn_codex_process(
                        &self.binary_path,
                        &cwd,
                        None,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                    ) {
                        Ok((mut ch, wire)) => match ch.stdout.take() {
                            Some(stdout) => {
                                *self.backend.lock() = Some(SessionBackend::Codex(wire));
                                *self.child.lock() = Some(ch);
                                spawn_codex_reader(
                                    stdout,
                                    Arc::clone(&self.state),
                                    Arc::clone(&self.backend),
                                );
                            }
                            None => {
                                let mut st = self.state.lock();
                                st.status = AgentRunStatus::Error(
                                    "codex app-server stdout unavailable".into(),
                                );
                                st.bump();
                            }
                        },
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
                AgentKind::ClaudeCode => {
                    match spawn_claude_process(
                        &self.binary_path,
                        &cwd,
                        None,
                        false,
                        &mcp_servers,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                    ) {
                        Ok((mut ch, wire, mcp_temp)) => {
                            if let Some(p) = mcp_temp {
                                self.temp_files.lock().push(p);
                            }
                            if let Some(stdout) = ch.stdout.take() {
                                *self.backend.lock() = Some(SessionBackend::Claude(wire));
                                *self.child.lock() = Some(ch);
                                spawn_claude_reader(
                                    stdout,
                                    Arc::clone(&self.state),
                                    Arc::clone(&self.backend),
                                );
                            }
                        }
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
                AgentKind::Pi => {
                    match spawn_pi_process(
                        &self.binary_path,
                        &cwd,
                        None,
                        false,
                        &self.env_extra,
                        &self.sandbox_policy,
                        Arc::clone(&self.state),
                    ) {
                        Ok((mut ch, wire)) => {
                            if let Some(stdout) = ch.stdout.take() {
                                *self.backend.lock() = Some(SessionBackend::Pi(wire));
                                *self.child.lock() = Some(ch);
                                spawn_pi_reader(
                                    stdout,
                                    Arc::clone(&self.state),
                                    Arc::clone(&self.backend),
                                );
                            }
                        }
                        Err(err) => {
                            let mut st = self.state.lock();
                            st.status = AgentRunStatus::Error(err.to_string());
                            st.bump();
                        }
                    }
                }
            }
        }
    }

    pub fn reset_with_mcp_servers(&self, mcp_servers: Vec<McpServerEntry>) {
        let cwd = self.state.lock().cwd.clone();
        self.reset_with_workspace(cwd, mcp_servers);
    }

    /// Loads an existing session in-place on ACP backends (`session/load`).
    /// Returns `true` when the request was dispatched over the live ACP wire,
    /// or `false` when the active backend requires a respawn to resume.
    pub fn load_session(
        &self,
        session_id: &str,
        cwd: PathBuf,
        title: Option<String>,
        mcp_servers: Vec<McpServerEntry>,
    ) -> bool {
        let target_sid = session_id.trim();
        if target_sid.is_empty() {
            return false;
        }
        let (was_busy, active_sid) = {
            let mut st = self.state.lock();
            let busy = matches!(
                st.status,
                AgentRunStatus::Streaming | AgentRunStatus::WaitingApproval
            );
            let prev_sid = st.session_id.clone();
            st.cwd = cwd.clone();
            st.items.clear();
            st.plan.clear();
            st.plan_draft = AgentPlanDraft::default();
            st.subagents.clear();
            st.queued_messages.clear();
            st.cancelling_turn = false;
            st.startup_warnings.clear();
            st.compaction = None;
            st.retry = None;
            st.usage = AgentUsageMetrics::default();
            st.session_id = Some(target_sid.to_string());
            st.session_title = title
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
            st.active_mcp_servers = mcp_servers.clone();
            st.replaying_history = true;
            st.status = AgentRunStatus::Connecting;
            st.bump();
            (busy, prev_sid)
        };
        self.subagent_tail_cache.lock().clear();
        self.backfilled_completed.lock().clear();
        *self.parent_jsonl_cursor.lock() = 0;
        *self.cached_parent_jsonl.lock() = None;

        let mut guard = self.backend.lock();
        if let Some(SessionBackend::Acp(wire)) = guard.as_mut() {
            if was_busy
                && let Some(prev) = active_sid.as_deref()
            {
                let _ = wire.send_cancel(prev);
            }
            wire.cwd = cwd;
            wire.mcp_servers = mcp_servers;
            wire.resume_session_id = Some(target_sid.to_string());
            wire.active_prompt_id = None;
            wire.cancelling_prompt_id = None;
            wire.active_prompt_payload = None;
            wire.cancel_retry_active = false;
            wire.cancel_retry_attempts = 0;
            wire.pending_prompts.clear();
            if !wire.send_session_load(target_sid) {
                let mut st = self.state.lock();
                handle_session_load_error(&mut st, "failed to write session/load request");
                st.status = AgentRunStatus::Error("Failed to write session/load request".into());
                st.bump();
            }
            true
        } else {
            false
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

impl Drop for AgentSession {
    fn drop(&mut self) {
        self.local_bash_cancel.store(true, Ordering::Release);
        *self.backend.lock() = None;
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        for path in self.temp_files.lock().drain(..) {
            let _ = fs::remove_file(path);
        }
    }
}

fn resolve_local_bash_shell() -> (String, &'static str) {
    if let Ok(shell) = std::env::var("SHELL") {
        let trimmed = shell.trim();
        if !trimmed.is_empty() && Path::new(trimmed).exists() {
            let flag = if trimmed.ends_with("zsh") || trimmed.ends_with("bash") {
                "-lc"
            } else {
                "-c"
            };
            return (trimmed.to_string(), flag);
        }
    }
    if Path::new("/bin/zsh").exists() {
        ("/bin/zsh".to_string(), "-lc")
    } else if Path::new("/bin/bash").exists() {
        ("/bin/bash".to_string(), "-lc")
    } else {
        ("/bin/sh".to_string(), "-c")
    }
}

/// Runs a direct bash command (`!cmd`, `!!cmd`, `/bash cmd`) in `state.cwd` on a background thread,
/// streaming stdout/stderr into an expanded `AgentToolCategory::Shell` transcript card.
/// When `include_in_context` is `true`, appends a compact `<user-shell-command>` record to
/// `state.pending_bash_context` so the next agent prompt sees the command and output.
pub fn spawn_local_bash_into_state(
    state: Arc<Mutex<AgentTranscriptState>>,
    cancel_flag: Arc<AtomicBool>,
    command: String,
    display_user_text: String,
    include_in_context: bool,
) -> thread::JoinHandle<()> {
    let call_id = format!("local-bash-{}", Uuid::new_v4());
    let started_ms = now_unix_ms();
    let cwd = {
        let mut st = state.lock();
        let cwd = st.cwd.clone();
        st.items.push(AgentTranscriptItem::User {
            id: Uuid::new_v4().to_string(),
            text: display_user_text,
            images: Vec::new(),
            timestamp_ms: started_ms,
        });
        st.items.push(AgentTranscriptItem::Tool(AgentToolCall {
            call_id: call_id.clone(),
            name: "bash".to_string(),
            mcp_server: None,
            mcp_tool: None,
            category: AgentToolCategory::Shell,
            title: format!("$ {command}"),
            intent: Some(if include_in_context {
                "Local bash (added to context)".to_string()
            } else {
                "Local bash (excluded from context)".to_string()
            }),
            status: AgentToolStatus::Running,
            input_json: json!({ "command": command }).to_string(),
            output_text: String::new(),
            terminal_output: String::new(),
            exit_code: None,
            language: Some("bash".to_string()),
            file_path: None,
            diff: None,
            extra_diffs: Vec::new(),
            sources: Vec::new(),
            match_count: None,
            started_ms,
            duration_ms: None,
            expanded: true,
        }));
        st.bump();
        cwd
    };

    thread::spawn(move || {
        let (shell, flag) = resolve_local_bash_shell();
        let mut cmd = Command::new(&shell);
        cmd.arg(flag)
            .arg(&command)
            .env("PATH", crate::sandbox::enriched_agent_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if cwd.is_dir() {
            cmd.current_dir(&cwd);
        }

        let mut child = match cmd.spawn() {
            Ok(ch) => ch,
            Err(err) => {
                let mut st = state.lock();
                if let Some(AgentTranscriptItem::Tool(tc)) = st
                    .items
                    .iter_mut()
                    .rev()
                    .find(|it| matches!(it, AgentTranscriptItem::Tool(t) if t.call_id == call_id))
                {
                    let msg = format!("Failed to spawn {shell}: {err}");
                    tc.status = AgentToolStatus::Failed;
                    tc.exit_code = Some(-1);
                    tc.output_text = msg.clone();
                    tc.terminal_output = msg;
                    tc.duration_ms = Some(now_unix_ms().saturating_sub(started_ms));
                }
                st.bump();
                return;
            }
        };

        let append_chunk = |st_arc: &Arc<Mutex<AgentTranscriptState>>, cid: &str, chunk: &str| {
            if chunk.is_empty() {
                return;
            }
            let mut st = st_arc.lock();
            if let Some(AgentTranscriptItem::Tool(tc)) = st
                .items
                .iter_mut()
                .rev()
                .find(|it| matches!(it, AgentTranscriptItem::Tool(t) if t.call_id == cid))
            {
                tc.terminal_output.push_str(chunk);
                if tc.terminal_output.len() > 64_000 {
                    let cut = tc.terminal_output.len() - 48_000;
                    let safe_cut = tc.terminal_output.ceil_char_boundary(cut);
                    tc.terminal_output.drain(..safe_cut);
                }
            }
            st.bump();
        };

        let out_handle = child.stdout.take().map(|mut reader| {
            let st_arc = Arc::clone(&state);
            let cid = call_id.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let text = String::from_utf8_lossy(&buf[..n]);
                            append_chunk(&st_arc, &cid, &text);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
        });

        let err_handle = child.stderr.take().map(|mut reader| {
            let st_arc = Arc::clone(&state);
            let cid = call_id.clone();
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let text = String::from_utf8_lossy(&buf[..n]);
                            append_chunk(&st_arc, &cid, &text);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
        });

        let mut cancelled = false;
        let exit_code = loop {
            if cancel_flag.load(Ordering::Acquire) {
                cancelled = true;
                let _ = child.kill();
                let _ = child.wait();
                break Some(130);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status.code().or(Some(0)),
                Ok(None) => thread::sleep(std::time::Duration::from_millis(25)),
                Err(_) => break Some(-1),
            }
        };

        if let Some(h) = out_handle {
            let _ = h.join();
        }
        if let Some(h) = err_handle {
            let _ = h.join();
        }

        let elapsed = now_unix_ms().saturating_sub(started_ms);
        let mut st = state.lock();
        let mut final_output = String::new();
        if let Some(AgentTranscriptItem::Tool(tc)) = st
            .items
            .iter_mut()
            .rev()
            .find(|it| matches!(it, AgentTranscriptItem::Tool(t) if t.call_id == call_id))
        {
            if cancelled {
                if !tc.terminal_output.is_empty() && !tc.terminal_output.ends_with('\n') {
                    tc.terminal_output.push('\n');
                }
                tc.terminal_output.push_str("[Cancelled]");
                tc.output_text = tc.terminal_output.clone();
                tc.status = AgentToolStatus::Failed;
            } else {
                tc.output_text = tc.terminal_output.clone();
                tc.status = if exit_code == Some(0) {
                    AgentToolStatus::Completed
                } else {
                    AgentToolStatus::Failed
                };
            }
            tc.exit_code = exit_code;
            tc.duration_ms = Some(elapsed);
            final_output = tc.terminal_output.clone();
        }
        if include_in_context && !cancelled {
            let max_chars = 8_000;
            let trimmed_out = if final_output.chars().count() > max_chars {
                let tail: String = final_output
                    .chars()
                    .rev()
                    .take(max_chars)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("…(truncated)…\n{tail}")
            } else {
                final_output
            };
            let code_str = exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            let record = format!(
                "<user-shell-command cwd=\"{}\" exit_code=\"{}\">\n$ {}\n{}</user-shell-command>",
                cwd.display(),
                code_str,
                command,
                if trimmed_out.is_empty() {
                    "(no output)".to_string()
                } else {
                    trimmed_out
                }
            );
            st.pending_bash_context.push(record);
            if st.pending_bash_context.len() > 8 {
                let drop_n = st.pending_bash_context.len() - 8;
                st.pending_bash_context.drain(..drop_n);
            }
        }
        st.bump();
    })
}

// ── Per-Backend Spawners & Reader Threads ────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn spawn_emu_acp_session(
    emu_bin: &Path,
    cwd: PathBuf,
    resume_session_id: Option<String>,
    mcp_servers: Vec<McpServerEntry>,
    env_extra: &[(String, String)],
    sandbox_policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
    backend: Arc<Mutex<Option<SessionBackend>>>,
) -> Result<Child> {
    let mut cmd = build_emu_launch_command(emu_bin, &cwd, sandbox_policy);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env_extra {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {} acp", emu_bin.display()))?;
    let stdin = child.stdin.take().context("emu ACP stdin unavailable")?;
    let stdout = child.stdout.take().context("emu ACP stdout unavailable")?;
    if let Some(err_stream) = child.stderr.take() {
        spawn_stderr_watcher(err_stream, Arc::clone(&state), "Emu");
    }

    let mut wire = AcpWire {
        agent_kind: AgentKind::Emu,
        stdin,
        next_id: 1,
        init_req_id: None,
        session_req_id: None,
        tried_load_session: false,
        active_prompt_id: None,
        cancelling_prompt_id: None,
        active_prompt_payload: None,
        cancel_retry_active: false,
        cancel_retry_attempts: 0,
        pending_prompts: VecDeque::new(),
        pending_config_reqs: HashMap::new(),
        latest_config_req_by_key: HashMap::new(),
        allow_http_mcp: true,
        allow_sse_mcp: true,
        cwd,
        mcp_servers,
        resume_session_id,
    };
    if !wire.send_initialize() {
        let _ = child.kill();
        bail!("Failed to send ACP initialize handshake to emu");
    }
    *backend.lock() = Some(SessionBackend::Acp(wire));

    // Zero workarounds: no 750ms JSONL polling thread, no `omp models --json` probe,
    // and no subagent disk tailing — Emu pushes exact structured `_emu/*` events directly.
    spawn_acp_reader(stdout, AgentKind::Emu, Arc::clone(&state), Arc::clone(&backend));
    Ok(child)
}

#[allow(clippy::too_many_arguments)]
fn spawn_omp_acp_session(
    omp_bin: &Path,
    cwd: PathBuf,
    resume_session_id: Option<String>,
    mcp_servers: Vec<McpServerEntry>,
    env_extra: &[(String, String)],
    sandbox_policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
    backend: Arc<Mutex<Option<SessionBackend>>>,
    temp_files: &mut Vec<PathBuf>,
) -> Result<Child> {
    let overlay_config_path = if let Some(yaml) = build_omp_config_overlay_yaml(sandbox_policy) {
        let path =
            std::env::temp_dir().join(format!("term-emu-omp-sandbox-{}.yml", Uuid::new_v4()));
        fs::write(&path, yaml)
            .with_context(|| format!("failed to write sandbox overlay {}", path.display()))?;
        temp_files.push(path.clone());
        Some(path)
    } else {
        None
    };

    let enabled_mcp_names: Vec<String> = mcp_servers
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.clone())
        .collect();
    let mut cmd = build_omp_launch_command(
        omp_bin,
        &cwd,
        sandbox_policy,
        overlay_config_path.as_deref(),
        &enabled_mcp_names,
    );
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env_extra {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            for p in temp_files.drain(..) {
                let _ = fs::remove_file(p);
            }
            return Err(err).with_context(|| format!("failed to spawn {}", omp_bin.display()));
        }
    };
    let stdin = child.stdin.take().context("omp ACP stdin unavailable")?;
    let stdout = child.stdout.take().context("omp ACP stdout unavailable")?;
    if let Some(err_stream) = child.stderr.take() {
        spawn_stderr_watcher(err_stream, Arc::clone(&state), "OMP");
    }

    let mut wire = AcpWire {
        agent_kind: AgentKind::Omp,
        stdin,
        next_id: 1,
        init_req_id: None,
        session_req_id: None,
        tried_load_session: false,
        active_prompt_id: None,
        cancelling_prompt_id: None,
        active_prompt_payload: None,
        cancel_retry_active: false,
        cancel_retry_attempts: 0,
        pending_prompts: VecDeque::new(),
        pending_config_reqs: HashMap::new(),
        latest_config_req_by_key: HashMap::new(),
        allow_http_mcp: true,
        allow_sse_mcp: true,
        cwd,
        mcp_servers,
        resume_session_id,
    };
    if !wire.send_initialize() {
        let _ = child.kill();
        bail!("Failed to send ACP initialize handshake to omp");
    }
    *backend.lock() = Some(SessionBackend::Acp(wire));

    spawn_acp_reader(stdout, AgentKind::Omp, Arc::clone(&state), Arc::clone(&backend));

    // Background hook #1: fetch exact model contextWindow catalog directly from `omp models --json`
    let state_models = Arc::downgrade(&state);
    let omp_bin_for_models = omp_bin.to_path_buf();
    thread::spawn(move || {
        let windows = load_omp_model_context_windows(&omp_bin_for_models);
        if !windows.is_empty()
            && let Some(st_arc) = state_models.upgrade()
        {
            let mut st = st_arc.lock();
            st.model_context_windows = windows;
            st.sync_context_window_from_model();
            st.bump();
        }
    });

    // Background hook #2: incrementally tail OMP's live session JSONL file for real-time
    // mid-turn context occupancy, token breakdown, and exact USD cost with low idle wakeups.
    let state_usage = Arc::downgrade(&state);
    thread::spawn(move || {
        let mut cached_path: Option<(String, PathBuf)> = None;
        let mut usage_cursor: u64 = 0;
        let mut usage_acc = AgentUsageMetrics::default();
        let mut last_miss_sid: Option<String> = None;
        let mut last_miss_probe: Option<std::time::Instant> = None;
        let mut settle_polls_left: u8 = 0;
        loop {
            let Some(st_arc) = state_usage.upgrade() else {
                break;
            };
            let is_busy = {
                let st = st_arc.lock();
                if matches!(st.status, AgentRunStatus::Error(_)) {
                    break;
                }
                st.status.is_busy()
            };
            if is_busy {
                settle_polls_left = 2;
            }
            let sleep_ms = if is_busy || settle_polls_left > 0 {
                750
            } else {
                6_000
            };
            if !is_busy && settle_polls_left > 0 {
                settle_polls_left -= 1;
            }
            thread::sleep(std::time::Duration::from_millis(sleep_ms));

            let Some(st_arc) = state_usage.upgrade() else {
                break;
            };
            // Re-read current session_id AFTER sleeping so session switches never cross-contaminate.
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
            } else {
                // Avoid rescanning ~/.omp/agent/sessions/*/* every 750ms before the file exists.
                if last_miss_sid.as_deref() == Some(sid.as_str())
                    && last_miss_probe
                        .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(4))
                {
                    continue;
                }
                last_miss_sid = Some(sid.clone());
                last_miss_probe = Some(std::time::Instant::now());
                if let Some(found) = find_omp_session_jsonl(&sid) {
                    cached_path = Some((sid.clone(), found.clone()));
                    usage_cursor = 0;
                    usage_acc = AgentUsageMetrics::default();
                    last_miss_sid = None;
                    last_miss_probe = None;
                    found
                } else {
                    continue;
                }
            };
            // Check truncation explicitly before reading so even 0-byte or partial-line
            // truncations reset `usage_acc` and never double-count.
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() < usage_cursor {
                usage_cursor = 0;
                usage_acc = AgentUsageMetrics::default();
            }
            let Some(chunk) = read_new_complete_lines(&path, &mut usage_cursor) else {
                continue;
            };
            parse_omp_session_jsonl_usage_into(&chunk, &mut usage_acc);
            let parsed = &usage_acc;
            let mut st = st_arc.lock();
            if st.session_id.as_deref() != Some(sid.as_str()) {
                continue;
            }
            let mut changed = false;
            if parsed.context_tokens > 0 && st.usage.context_tokens != parsed.context_tokens {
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
    });

    Ok(child)
}

#[allow(clippy::too_many_arguments)]
fn spawn_antigravity_acp_session(
    agy_bin: &Path,
    cwd: PathBuf,
    resume_session_id: Option<String>,
    mcp_servers: Vec<McpServerEntry>,
    env_extra: &[(String, String)],
    sandbox_policy: &AgentSandboxPolicy,
    state: Arc<Mutex<AgentTranscriptState>>,
    backend: Arc<Mutex<Option<SessionBackend>>>,
) -> Result<Child> {
    let mut cmd = Command::new(agy_bin);
    cmd.arg("acp");
    if sandbox_policy.permission_mode == AgentPermissionMode::FullAccess {
        cmd.arg("--dangerously-skip-permissions");
    }
    if sandbox_policy.sandbox_mode != AgentSandboxMode::Off {
        cmd.arg("--sandbox");
    }
    cmd.current_dir(&cwd)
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
        .with_context(|| format!("failed to spawn {} acp", agy_bin.display()))?;
    let stdin = child.stdin.take().context("agy ACP stdin unavailable")?;
    let stdout = child.stdout.take().context("agy ACP stdout unavailable")?;
    if let Some(err_stream) = child.stderr.take() {
        spawn_stderr_watcher(err_stream, Arc::clone(&state), "Antigravity");
    }

    let mut wire = AcpWire {
        agent_kind: AgentKind::Antigravity,
        stdin,
        next_id: 1,
        init_req_id: None,
        session_req_id: None,
        tried_load_session: false,
        active_prompt_id: None,
        cancelling_prompt_id: None,
        active_prompt_payload: None,
        cancel_retry_active: false,
        cancel_retry_attempts: 0,
        pending_prompts: VecDeque::new(),
        pending_config_reqs: HashMap::new(),
        latest_config_req_by_key: HashMap::new(),
        allow_http_mcp: true,
        allow_sse_mcp: false,
        cwd,
        mcp_servers,
        resume_session_id,
    };
    if !wire.send_initialize() {
        let _ = child.kill();
        bail!("Failed to send ACP initialize handshake to agy");
    }
    *backend.lock() = Some(SessionBackend::Acp(wire));

    spawn_acp_reader(
        stdout,
        AgentKind::Antigravity,
        Arc::clone(&state),
        Arc::clone(&backend),
    );
    Ok(child)
}

fn spawn_acp_reader(
    stdout: std::process::ChildStdout,
    kind: AgentKind,
    state_bg: Arc<Mutex<AgentTranscriptState>>,
    backend_bg: Arc<Mutex<Option<SessionBackend>>>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            process_acp_line(&line, &state_bg, &backend_bg);
        }
        let mut st = state_bg.lock();
        if !matches!(st.status, AgentRunStatus::Error(_)) {
            st.status =
                AgentRunStatus::Error(format!("{} ACP session disconnected", kind.display_name()));
            st.bump();
        }
    });
}

fn spawn_claude_reader(
    stdout: std::process::ChildStdout,
    state_bg: Arc<Mutex<AgentTranscriptState>>,
    backend_bg: Arc<Mutex<Option<SessionBackend>>>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let mut guard = backend_bg.lock();
            let Some(SessionBackend::Claude(wire)) = guard.as_mut() else {
                break;
            };
            let effect = {
                let mut st = state_bg.lock();
                let init_id = wire.init_req_id.clone();
                let eff = apply_claude_stream_json_line(
                    &mut st,
                    &line,
                    &mut wire.streamed_text_this_msg,
                    &mut wire.streamed_thinking_this_msg,
                    &mut wire.current_stream_msg_id,
                    &mut wire.pending_controls,
                    &mut wire.model_efforts,
                    init_id.as_deref(),
                );
                if let Some(sid) = st.session_id.clone()
                    && !sid.is_empty()
                {
                    wire.session_id = sid;
                }
                eff
            };
            if let Some((req_id, err)) = effect.unknown_control_error {
                let _ = wire.send_control_error(&req_id, &err);
            }
            if effect.turn_finished {
                let next_queued = {
                    let mut st = state_bg.lock();
                    let next = st.take_next_queued_after_turn();
                    if let Some(q) = &next {
                        st.items.push(AgentTranscriptItem::User {
                            id: q.id.clone(),
                            text: q.text.clone(),
                            images: q.images.clone(),
                            timestamp_ms: now_unix_ms(),
                        });
                        st.ensure_session_title_from_prompt(&q.text);
                        st.status = AgentRunStatus::Streaming;
                        st.usage.turn_started_ms = Some(now_unix_ms());
                        st.compaction = None;
                        st.retry = None;
                        st.pending_alert = None;
                        st.bump();
                    }
                    next
                };
                if let Some(next) = next_queued {
                    let _ = wire.send_user_message(next.wire_payload(), &next.images);
                }
            }
        }
        let mut st = state_bg.lock();
        if !matches!(st.status, AgentRunStatus::Error(_)) {
            st.status = AgentRunStatus::Error("Claude Code session disconnected".to_string());
            st.bump();
        }
    });
}

fn spawn_codex_reader(
    stdout: std::process::ChildStdout,
    state_bg: Arc<Mutex<AgentTranscriptState>>,
    backend_bg: Arc<Mutex<Option<SessionBackend>>>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || !trimmed.starts_with('{') {
                continue;
            }
            let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let mut guard = backend_bg.lock();
            let Some(SessionBackend::Codex(wire)) = guard.as_mut() else {
                break;
            };
            if let Some(method) = json.get("method").and_then(Value::as_str) {
                let params = json.get("params").unwrap_or(&Value::Null);
                let turn_finished = {
                    let mut st = state_bg.lock();
                    apply_codex_notification(
                        &mut st,
                        method,
                        params,
                        json.get("id"),
                        &mut wire.active_turn_id,
                        &mut wire.streamed_item_ids,
                        &mut wire.pending_requests,
                    )
                };
                if turn_finished {
                    let next_payload = {
                        let mut st = state_bg.lock();
                        let next = st.take_next_queued_after_turn();
                        if let Some(q) = next {
                            let wire_text = q.wire_payload().to_string();
                            st.items.push(AgentTranscriptItem::User {
                                id: q.id,
                                text: q.text.clone(),
                                images: q.images.clone(),
                                timestamp_ms: now_unix_ms(),
                            });
                            st.ensure_session_title_from_prompt(&q.text);
                            st.status = AgentRunStatus::Streaming;
                            st.usage.turn_started_ms = Some(now_unix_ms());
                            st.compaction = None;
                            st.retry = None;
                            st.pending_alert = None;
                            let m = st.config_option("model").map(|c| c.current_value.clone());
                            let e = st
                                .config_option("thought_level")
                                .map(|c| c.current_value.clone());
                            let md = st.config_option("mode").map(|c| c.current_value.clone());
                            st.bump();
                            Some((wire_text, q.images, m, e, md))
                        } else {
                            None
                        }
                    };
                    if let Some((text, images, m, e, md)) = next_payload {
                        let _ = wire.send_turn_start(
                            &text,
                            &images,
                            m.as_deref(),
                            e.as_deref(),
                            md.as_deref(),
                        );
                    }
                }
            } else if let Some(resp_id) = json.get("id").and_then(Value::as_u64) {
                apply_codex_response(wire, &state_bg, resp_id, &json);
            }
        }
        let mut st = state_bg.lock();
        if !matches!(st.status, AgentRunStatus::Error(_)) {
            st.status = AgentRunStatus::Error("Codex app-server disconnected".to_string());
            st.bump();
        }
    });
}

fn spawn_pi_reader(
    stdout: std::process::ChildStdout,
    state_bg: Arc<Mutex<AgentTranscriptState>>,
    backend_bg: Arc<Mutex<Option<SessionBackend>>>,
) {
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let mut guard = backend_bg.lock();
            let Some(SessionBackend::Pi(wire)) = guard.as_mut() else {
                break;
            };
            let effect = {
                let mut st = state_bg.lock();
                apply_pi_rpc_line(&mut st, &line, &mut wire.pending_ui)
            };
            if effect.became_ready {
                wire.initialized = true;
                if let Some((prompt, images)) = wire.pending_prompts.pop_front() {
                    let mut st = state_bg.lock();
                    st.status = AgentRunStatus::Streaming;
                    st.usage.turn_started_ms = Some(now_unix_ms());
                    st.bump();
                    drop(st);
                    let _ = wire.send_prompt(&prompt, &images);
                }
            }
            if effect.request_stats {
                wire.send_request_stats();
            }
            if effect.turn_settled {
                let next_queued = {
                    let mut st = state_bg.lock();
                    let next = st.take_next_queued_after_turn();
                    if let Some(q) = &next {
                        st.items.push(AgentTranscriptItem::User {
                            id: q.id.clone(),
                            text: q.text.clone(),
                            images: q.images.clone(),
                            timestamp_ms: now_unix_ms(),
                        });
                        st.ensure_session_title_from_prompt(&q.text);
                        st.status = AgentRunStatus::Streaming;
                        st.usage.turn_started_ms = Some(now_unix_ms());
                        st.compaction = None;
                        st.retry = None;
                        st.pending_alert = None;
                        st.bump();
                    }
                    next
                };
                if let Some(next) = next_queued {
                    let _ = wire.send_prompt(next.wire_payload(), &next.images);
                }
            }
        }
        let mut st = state_bg.lock();
        if !matches!(st.status, AgentRunStatus::Error(_)) {
            st.status = AgentRunStatus::Error("Pi RPC session disconnected".to_string());
            st.bump();
        }
    });
}

/// Retries draining the front locally-queued ACP prompt after a transient
/// "the running prompt is being cancelled" RPC error, using short exponential backoff.
fn spawn_acp_cancel_drain_retry(
    state_lock: Arc<Mutex<AgentTranscriptState>>,
    backend_lock: Arc<Mutex<Option<SessionBackend>>>,
    attempt: u8,
) {
    let delay_ms: u64 = match attempt {
        0 | 1 => 250,
        2 => 450,
        3 => 750,
        4 => 1_100,
        5 => 1_600,
        _ => 2_200,
    };
    thread::spawn(move || {
        thread::sleep(std::time::Duration::from_millis(delay_ms));
        let mut guard = backend_lock.lock();
        let Some(SessionBackend::Acp(wire)) = guard.as_mut() else {
            return;
        };
        wire.cancel_retry_active = false;
        // Another prompt or tracked cancel is already in-flight; let its response drain the queue.
        if wire.active_prompt_id.is_some() || wire.cancelling_prompt_id.is_some() {
            return;
        }
        let mut st = state_lock.lock();
        if matches!(st.status, AgentRunStatus::Error(_)) {
            st.cancelling_turn = false;
            return;
        }
        let Some(sid) = st.session_id.clone() else {
            st.cancelling_turn = false;
            st.bump();
            return;
        };
        let Some(next) = st.take_next_queued_after_turn() else {
            st.cancelling_turn = false;
            st.bump();
            return;
        };
        let wire_text = next.wire_payload().to_string();
        let local_id = next.id;
        let display_text = next.text.clone();
        let next_images = next.images.clone();
        let agent_name = st.agent_kind.display_name();
        st.cancelling_turn = false;
        st.items.push(AgentTranscriptItem::User {
            id: local_id.clone(),
            text: display_text.clone(),
            images: next_images.clone(),
            timestamp_ms: now_unix_ms(),
        });
        st.last_local_user_msg_id = Some(local_id.clone());
        st.echo_suppress_msg_id = None;
        st.ensure_session_title_from_prompt(&display_text);
        st.status = AgentRunStatus::Streaming;
        st.usage.turn_started_ms = Some(now_unix_ms());
        st.compaction = None;
        st.retry = None;
        st.bump();
        drop(st);
        wire.active_prompt_payload = Some(AcpInFlightPrompt {
            local_user_id: local_id,
            display_text,
            wire_text: wire_text.clone(),
            images: next_images.clone(),
        });
        if !wire.send_prompt(&sid, &wire_text, &next_images) {
            wire.active_prompt_payload = None;
            let mut st_err = state_lock.lock();
            st_err.status = AgentRunStatus::Error(format!(
                "Failed to write prompt to {agent_name} ACP"
            ));
            st_err.bump();
        }
    });
}

// ── ACP JSON-RPC Line Processor ──────────────────────────────────────────────

fn process_acp_line(
    raw_line: &str,
    state_lock: &Arc<Mutex<AgentTranscriptState>>,
    backend_lock: &Arc<Mutex<Option<SessionBackend>>>,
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
        let rpc_id = json.get("id");
        let handled = {
            let mut st = state_lock.lock();
            apply_acp_method_checked(&mut st, method, params, rpc_id)
        };
        if !handled
            && let Some(id_val) = rpc_id
            && let Some(SessionBackend::Acp(wire)) = backend_lock.lock().as_mut()
        {
            let _ = wire.send_method_not_found(id_val.clone(), method);
        }
        return;
    }

    // 2. Responses to client->server requests (`id` present).
    let Some(resp_id) = json.get("id").and_then(Value::as_u64) else {
        return;
    };

    let mut guard = backend_lock.lock();
    let Some(SessionBackend::Acp(wire)) = guard.as_mut() else {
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
        if let Some(mcp_caps) = json.pointer("/result/agentCapabilities/mcpCapabilities") {
            if let Some(http) = mcp_caps.get("http").and_then(Value::as_bool) {
                wire.allow_http_mcp = http;
            }
            if let Some(sse) = mcp_caps.get("sse").and_then(Value::as_bool) {
                wire.allow_sse_mcp = sse;
            }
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
            state_lock.lock().replaying_history = true;
            if !wire.send_session_load(&resume_sid) {
                state_lock.lock().replaying_history = false;
            }
        } else {
            state_lock.lock().replaying_history = false;
            let _ = wire.send_session_new();
        }
        return;
    }

    if wire.session_req_id == Some(resp_id) {
        wire.session_req_id = None;
        if let Some(err) = json.get("error") {
            let msg = extract_rpc_error(err);
            if wire.tried_load_session {
                wire.resume_session_id = None;
                {
                    let mut st = state_lock.lock();
                    handle_session_load_error(&mut st, &msg);
                }
                let _ = wire.send_session_new();
            } else {
                let mut st = state_lock.lock();
                st.replaying_history = false;
                st.status = AgentRunStatus::Error(msg);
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
        let (mut parsed_opts, meta_windows) =
            parse_config_options_with_windows(result.get("configOptions"));

        // ACP servers like Antigravity may also populate top-level `models` / `modes`.
        if !parsed_opts.iter().any(|c| c.id == "model" || c.category == "model")
            && let Some(models_obj) = result.get("models")
            && let Some(avail) = models_obj
                .get("availableModels")
                .and_then(Value::as_array)
        {
            let cur = models_obj
                .get("currentModelId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let choices: Vec<AgentConfigChoice> = avail
                .iter()
                .filter_map(|m| {
                    let v = m
                        .get("modelId")
                        .or_else(|| m.get("id"))
                        .and_then(Value::as_str)?
                        .to_string();
                    let name = m
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&v)
                        .to_string();
                    let desc = m
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    Some(AgentConfigChoice {
                        value: v,
                        name,
                        description: desc,
                    })
                })
                .collect();
            if !choices.is_empty() {
                parsed_opts.push(AgentConfigOption {
                    id: "model".into(),
                    name: "Model".into(),
                    category: "model".into(),
                    current_value: if cur.is_empty() {
                        choices[0].value.clone()
                    } else {
                        cur
                    },
                    options: choices,
                });
            }
        }
        if !parsed_opts.iter().any(|c| c.id == "mode" || c.category == "mode")
            && let Some(modes_obj) = result.get("modes")
            && let Some(avail) = modes_obj
                .get("availableModes")
                .and_then(Value::as_array)
        {
            let cur = modes_obj
                .get("currentModeId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let choices: Vec<AgentConfigChoice> = avail
                .iter()
                .filter_map(|m| {
                    let v = m.get("id").and_then(Value::as_str)?.to_string();
                    let name = m
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&v)
                        .to_string();
                    let desc = m
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    Some(AgentConfigChoice {
                        value: v,
                        name,
                        description: desc,
                    })
                })
                .collect();
            if !choices.is_empty() {
                parsed_opts.push(AgentConfigOption {
                    id: "mode".into(),
                    name: "Mode".into(),
                    category: "mode".into(),
                    current_value: if cur.is_empty() {
                        choices[0].value.clone()
                    } else {
                        cur
                    },
                    options: choices,
                });
            }
        }

        let next_prompt = wire.pending_prompts.pop_front();
        {
            let mut st = state_lock.lock();
            st.replaying_history = false;
            if let Some(s) = sid.clone() {
                st.session_id = Some(s);
            }
            if wire.tried_load_session {
                st.compact_all_expanded_skill_users();
                if st.agent_kind == AgentKind::Omp && !st.subagents.is_empty() {
                    reconcile_omp_subagents_on_disk(&mut st);
                }
            }
            if !meta_windows.is_empty() {
                st.model_context_windows.extend(meta_windows);
            }
            if !parsed_opts.is_empty() {
                for opt in &parsed_opts {
                    if opt.id == "model" || opt.category == "model" {
                        for c in &opt.options {
                            if !st.model_context_windows.contains_key(&c.value)
                                && let Some(cw) = infer_known_context_window(&c.value)
                            {
                                st.model_context_windows.insert(c.value.clone(), cw);
                            }
                        }
                    }
                }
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
        if let (Some(sid), Some((prompt, images))) = (sid, next_prompt) {
            let _ = wire.send_prompt(&sid, &prompt, &images);
        }
        return;
    }

    if wire.active_prompt_id == Some(resp_id) || wire.cancelling_prompt_id == Some(resp_id) {
        let was_cancelled = wire.cancelling_prompt_id == Some(resp_id);
        if wire.active_prompt_id == Some(resp_id) {
            wire.active_prompt_id = None;
        }
        if wire.cancelling_prompt_id == Some(resp_id) {
            wire.cancelling_prompt_id = None;
        }
        let sent_payload = if was_cancelled {
            wire.active_prompt_payload = None;
            None
        } else {
            wire.active_prompt_payload.take()
        };
        let mut st = state_lock.lock();
        st.finalize_trailing_thinking();
        let agent_name = st.agent_kind.display_name();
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
            if st.usage.context_tokens == 0 && turn_in > 0 {
                st.usage.context_tokens = turn_in + turn_out;
            }
        }
        st.usage.turn_started_ms = None;
        st.retry = None;

        if let Some(err) = json.get("error") {
            let msg = extract_rpc_error(err);
            if was_cancelled {
                // Expected cancellation response: clear cancelling flag and fall through to
                // drain any prompt queued while cancellation was unwinding.
                st.cancelling_turn = false;
                wire.cancel_retry_attempts = 0;
            } else if is_prompt_cancelling_rpc_error(&msg) && wire.cancel_retry_attempts < 10 {
                // Server is still finishing cancellation of an earlier prompt: roll back the
                // optimistic user bubble, queue it at the front of chat, and auto-drain cleanly.
                if let Some(payload) = sent_payload {
                    if let Some(pos) = st.items.iter().rposition(|it| {
                        matches!(it, AgentTranscriptItem::User { id, .. } if id == &payload.local_user_id)
                    }) {
                        st.items.remove(pos);
                    }
                    if st.last_local_user_msg_id.as_deref() == Some(payload.local_user_id.as_str()) {
                        st.last_local_user_msg_id = None;
                    }
                    let distinct_wire =
                        (payload.wire_text != payload.display_text).then_some(payload.wire_text);
                    st.queued_messages.insert(
                        0,
                        AgentQueuedMessage {
                            id: payload.local_user_id,
                            text: payload.display_text,
                            wire_text: distinct_wire,
                            images: payload.images,
                            is_steering: false,
                        },
                    );
                }
                wire.cancel_retry_attempts = wire.cancel_retry_attempts.saturating_add(1);
                let retry_attempt = wire.cancel_retry_attempts;
                st.cancelling_turn = true;
                st.status = AgentRunStatus::Idle;
                st.bump();
                let should_spawn = !wire.cancel_retry_active;
                if should_spawn {
                    wire.cancel_retry_active = true;
                }
                drop(st);
                drop(guard);
                if should_spawn {
                    spawn_acp_cancel_drain_retry(
                        Arc::clone(state_lock),
                        Arc::clone(backend_lock),
                        retry_attempt,
                    );
                }
                return;
            } else {
                st.cancelling_turn = false;
                wire.cancel_retry_attempts = 0;
                st.queued_messages.retain(|q| !q.is_steering);
                st.items.push(AgentTranscriptItem::Notice {
                    id: Uuid::new_v4().to_string(),
                    text: msg.clone(),
                    is_error: true,
                });
                st.status = AgentRunStatus::Idle;
                st.pending_alert = Some(AgentPendingAlert {
                    title: format!("{agent_name} error"),
                    body: msg,
                    needs_input: false,
                });
                st.bump();
                return;
            }
        } else {
            st.cancelling_turn = false;
            wire.cancel_retry_attempts = 0;
        }

        let next_queued = st.take_next_queued_after_turn();
        if let (Some(next), Some(sid)) = (next_queued, st.session_id.clone()) {
            let wire_text = next.wire_payload().to_string();
            let local_id = next.id;
            let display_text = next.text.clone();
            let next_images = next.images.clone();
            st.items.push(AgentTranscriptItem::User {
                id: local_id.clone(),
                text: display_text.clone(),
                images: next_images.clone(),
                timestamp_ms: now_unix_ms(),
            });
            st.last_local_user_msg_id = Some(local_id.clone());
            st.echo_suppress_msg_id = None;
            st.ensure_session_title_from_prompt(&display_text);
            st.status = AgentRunStatus::Streaming;
            st.usage.turn_started_ms = Some(now_unix_ms());
            st.compaction = None;
            st.retry = None;
            st.bump();
            drop(st);
            wire.active_prompt_payload = Some(AcpInFlightPrompt {
                local_user_id: local_id,
                display_text,
                wire_text: wire_text.clone(),
                images: next_images.clone(),
            });
            if !wire.send_prompt(&sid, &wire_text, &next_images) {
                wire.active_prompt_payload = None;
                let mut st_err = state_lock.lock();
                st_err.status = AgentRunStatus::Error(format!(
                    "Failed to write prompt to {agent_name} ACP"
                ));
                st_err.bump();
            }
            return;
        }

        st.status = AgentRunStatus::Idle;
        if !was_cancelled {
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
                title: format!("{agent_name} finished"),
                body: preview,
                needs_input: false,
            });
        }
        st.bump();
        return;
    }

    if let Some(cfg_key) = wire.pending_config_reqs.remove(&resp_id) {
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
        let (parsed, meta_windows) = parse_config_options_with_windows(Some(opts_val));
        if !parsed.is_empty() {
            let mut st = state_lock.lock();
            if !meta_windows.is_empty() {
                st.model_context_windows.extend(meta_windows);
            }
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
    let _ = apply_acp_method_checked(st, method, params, rpc_id);
}

fn apply_acp_method_checked(
    st: &mut AgentTranscriptState,
    method: &str,
    params: &Value,
    rpc_id: Option<&Value>,
) -> bool {
    match method {
        "_emu/usage" => {
            if let Ok(u) = serde_json::from_value::<emu_protocol::emu_ext::EmuUsageNotification>(
                params.clone(),
            ) {
                let c = &u.cumulative;
                st.usage.input_tokens = c.input_tokens;
                st.usage.output_tokens = c.output_tokens;
                st.usage.cache_read_tokens = c.cache_read_tokens;
                st.usage.cache_write_tokens = c.cache_write_tokens;
                st.usage.reasoning_tokens = c.reasoning_tokens;
                if c.context_tokens > 0 {
                    st.usage.context_tokens = c.context_tokens;
                }
                if c.context_window > 0 {
                    st.usage.context_window = c.context_window;
                }
                st.usage.cost_usd = c.cost_usd;
                st.bump();
            }
            return true;
        }
        "_emu/subagent/progress" => {
            if let Ok(p) = serde_json::from_value::<
                emu_protocol::emu_ext::SubagentProgressNotification,
            >(params.clone())
            {
                let status = match p.status {
                    emu_protocol::emu_ext::SubagentStatus::Queued
                    | emu_protocol::emu_ext::SubagentStatus::Running => AgentToolStatus::Running,
                    emu_protocol::emu_ext::SubagentStatus::Completed => AgentToolStatus::Completed,
                    emu_protocol::emu_ext::SubagentStatus::Failed
                    | emu_protocol::emu_ext::SubagentStatus::Cancelled => AgentToolStatus::Failed,
                };
                let recent_tools: Vec<WorkerRecentTool> = p
                    .recent_steps
                    .iter()
                    .map(|s| WorkerRecentTool {
                        tool: s.tool_name.clone(),
                        args: s.label.clone(),
                        end_ms: s.duration_ms.unwrap_or(0),
                    })
                    .collect();
                let recent_output: Vec<String> = p
                    .output_preview
                    .as_deref()
                    .map(|t| {
                        let mut v: Vec<String> =
                            t.lines().rev().take(8).map(str::to_string).collect();
                        v.reverse();
                        v
                    })
                    .unwrap_or_default();
                let tool_count = recent_tools.len() as u32;
                let final_output = if matches!(status, AgentToolStatus::Completed) {
                    p.output_preview.clone()
                } else {
                    None
                };
                if let Some(existing) = st.subagents.iter_mut().find(|w| w.id == p.subagent_id) {
                    existing.status = status;
                    existing.resolved_model = Some(p.model);
                    existing.current_tool = p.current_tool;
                    existing.recent_tools = recent_tools;
                    existing.recent_output = recent_output;
                    if final_output.is_some() {
                        existing.final_output = final_output;
                    }
                    existing.error = p.error;
                    existing.tool_count = existing.tool_count.max(tool_count);
                    existing.tokens = p.usage.total_tokens;
                    existing.context_tokens = p.usage.context_tokens;
                    existing.context_window = p.usage.context_window;
                    existing.cost_usd = p.usage.cost_usd;
                } else {
                    st.subagents.push(AgentSubagentWorker {
                        id: p.subagent_id,
                        parent_call_id: p.parent_tool_call_id.unwrap_or_default(),
                        agent_role: p.role,
                        status,
                        description: p.title,
                        task_prompt: String::new(),
                        resolved_model: Some(p.model),
                        resolved_thinking: None,
                        stage: p.worktree_path,
                        completion_percent: None,
                        last_intent: None,
                        current_tool: p.current_tool,
                        current_tool_args: None,
                        recent_tools,
                        recent_output,
                        final_output,
                        error: p.error,
                        tool_count,
                        requests: 1,
                        tokens: p.usage.total_tokens,
                        context_tokens: p.usage.context_tokens,
                        context_window: p.usage.context_window,
                        cost_usd: p.usage.cost_usd,
                        duration_ms: 0,
                        is_async: p.is_background,
                    });
                }
                st.bump();
            }
            return true;
        }
        "_emu/irc" => {
            if let Ok(pkt) = serde_json::from_value::<emu_protocol::emu_ext::IrcPacketNotification>(
                params.clone(),
            ) {
                let direction = if pkt.to.eq_ignore_ascii_case("parent")
                    || pkt.to.eq_ignore_ascii_case("coordinator")
                {
                    AgentIrcDirection::PushForwardToMain
                } else {
                    AgentIrcDirection::PushbackToAgent
                };
                st.items.push(AgentTranscriptItem::Irc {
                    id: pkt.message_id,
                    direction,
                    from: pkt.from,
                    to: pkt.to,
                    body: pkt.body,
                    status: pkt.channel,
                    timestamp_ms: pkt.timestamp_ms,
                });
                st.bump();
            }
            return true;
        }
        "_emu/checkpoint/recorded" => {
            if let Ok(cp) = serde_json::from_value::<
                emu_protocol::emu_ext::CheckpointRecordedNotification,
            >(params.clone())
                && !cp.files.is_empty()
            {
                st.bump();
            }
            return true;
        }
        "_emu/startup/notice" => {
            if let Ok(n) = serde_json::from_value::<
                emu_protocol::emu_ext::StartupNoticeNotification,
            >(params.clone())
            {
                let is_err = matches!(n.severity, emu_protocol::emu_ext::NoticeSeverity::Error);
                if n.source.eq_ignore_ascii_case("mcp") && !is_err {
                    let msg = n.message.trim().to_string();
                    if !msg.is_empty() && !st.startup_warnings.contains(&msg) {
                        st.startup_warnings.push(msg);
                    }
                } else {
                    st.items.push(AgentTranscriptItem::Notice {
                        id: Uuid::new_v4().to_string(),
                        text: format!("[{}] {}", n.source, n.message),
                        is_error: is_err,
                    });
                }
                st.bump();
            }
            return true;
        }
        "_omp/compaction/start" | "_emu/compaction/start" => {
            let tokens_before = params
                .get("tokensBefore")
                .and_then(Value::as_u64)
                .or_else(|| (st.usage.context_tokens > 0).then_some(st.usage.context_tokens));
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
                tokens_before,
                tokens_after: None,
                error: None,
            });
            st.bump();
            true
        }
        "_omp/compaction/end" | "_emu/compaction/end" => {
            let tokens_before = params
                .get("tokensBefore")
                .or_else(|| params.pointer("/result/tokensBefore"))
                .and_then(Value::as_u64)
                .or_else(|| st.compaction.as_ref().and_then(|c| c.tokens_before))
                .or_else(|| (st.usage.context_tokens > 0).then_some(st.usage.context_tokens));
            let tokens_after = params
                .get("tokensAfter")
                .or_else(|| params.get("afterTokens"))
                .or_else(|| params.get("estimatedTokens"))
                .or_else(|| params.pointer("/result/tokensAfter"))
                .or_else(|| params.pointer("/result/afterTokens"))
                .or_else(|| params.pointer("/result/estimatedTokens"))
                .and_then(Value::as_u64);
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
                tokens_after,
                error: error.clone(),
            });
            st.items.push(AgentTranscriptItem::Compaction {
                id: Uuid::new_v4().to_string(),
                tokens_before,
                tokens_after,
                error,
            });
            st.bump();
            true
        }
        "_omp/retry/start" | "_emu/retry/start" => {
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
            true
        }
        "_omp/retry/end" | "_emu/retry/end" => {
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
            true
        }
        "elicitation/create" => {
            let agent_name = st.agent_kind.display_name();
            let prompt = parse_elicitation_prompt_for_agent(
                params,
                rpc_id,
                &st.plan_draft,
                &st.cwd,
                st.agent_kind,
            );
            let (alert_title, preview) = if let Some(meta) = &prompt.plan_review {
                (format!("{agent_name} proposed a plan"), meta.title.clone())
            } else {
                (format!("{agent_name} has a question"), prompt.message.clone())
            };
            st.finalize_trailing_thinking();
            st.items.push(AgentTranscriptItem::Elicitation(prompt));
            st.status = AgentRunStatus::WaitingApproval;
            st.pending_alert = Some(AgentPendingAlert {
                title: alert_title,
                body: preview,
                needs_input: true,
            });
            st.bump();
            true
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
            let agent_name = st.agent_kind.display_name();
            st.finalize_trailing_thinking();
            st.items.push(AgentTranscriptItem::Permission(prompt));
            st.status = AgentRunStatus::WaitingApproval;
            st.pending_alert = Some(AgentPendingAlert {
                title: format!("{agent_name} needs approval"),
                body: summary,
                needs_input: true,
            });
            st.bump();
            true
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
                return true;
            };
            let kind = update
                .get("sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "user_message_chunk" => {
                    let msg_id = update.get("messageId").and_then(Value::as_str);
                    if let Some(text) = extract_chunk_text(update) {
                        let (cleaned, blocks) = extract_irc_and_task_results(&text);
                        if !blocks.is_empty() {
                            if !cleaned.is_empty() {
                                st.append_user_replay_with_id(&cleaned, msg_id);
                            }
                            st.apply_parsed_irc_blocks(blocks);
                        } else {
                            st.append_user_replay_with_id(&text, msg_id);
                            if (text.contains("</task-result>") || text.contains("</irc>"))
                                && let Some(AgentTranscriptItem::User { text: last_text, .. }) =
                                    st.items.last_mut()
                            {
                                let (c2, b2) = extract_irc_and_task_results(last_text);
                                if !b2.is_empty() {
                                    if c2.is_empty() {
                                        st.items.pop();
                                    } else {
                                        *last_text = c2;
                                    }
                                    st.apply_parsed_irc_blocks(b2);
                                }
                            }
                        }
                    } else if let Some(img) = extract_chunk_image(update) {
                        st.append_user_image_replay(img, msg_id);
                    }
                }
                "agent_thought_chunk" => {
                    if let Some(text) = extract_chunk_text(update) {
                        st.append_thinking(&text);
                    }
                }
                "agent_message_chunk" => {
                    if let Some(text) = extract_chunk_text(update) {
                        let (cleaned, blocks) = extract_irc_and_task_results(&text);
                        if !blocks.is_empty() {
                            if !cleaned.is_empty() {
                                st.append_assistant_text(&cleaned);
                            }
                            st.apply_parsed_irc_blocks(blocks);
                        } else {
                            st.append_assistant_text(&text);
                            if (text.contains("</task-result>") || text.contains("</irc>"))
                                && let Some(AgentTranscriptItem::Assistant {
                                    text: last_text, ..
                                }) = st.items.last_mut()
                            {
                                let (c2, b2) = extract_irc_and_task_results(last_text);
                                if !b2.is_empty() {
                                    if c2.is_empty() {
                                        st.items.pop();
                                    } else {
                                        *last_text = c2;
                                    }
                                    st.apply_parsed_irc_blocks(b2);
                                }
                            }
                        }
                    }
                }
                "usage_update" => {
                    if let Some(size) = update.get("size").and_then(Value::as_u64) {
                        st.usage.context_window = size;
                    }
                    if let Some(used) = update.get("used").and_then(Value::as_u64) {
                        st.usage.context_tokens = used;
                        // Backfill tokens_after on the most recent inline compaction divider
                        // when OMP's _omp/compaction/end payload didn't carry tokensAfter.
                        if used > 0 {
                            if let Some(AgentTranscriptItem::Compaction {
                                tokens_after,
                                error: None,
                                ..
                            }) = st.items.iter_mut().rev().find(|it| {
                                matches!(it, AgentTranscriptItem::Compaction { .. })
                            }) && tokens_after.is_none()
                            {
                                *tokens_after = Some(used);
                                if let Some(c) = st.compaction.as_mut()
                                    && !c.active
                                    && c.tokens_after.is_none()
                                {
                                    c.tokens_after = Some(used);
                                }
                            }
                        }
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
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !is_generic_agent_title(s))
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
                    let mut category = if mcp_server.is_some() {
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

                    let language = raw_input
                        .get("language")
                        .or_else(|| raw_input.get("lang"))
                        .and_then(Value::as_str)
                        .map(crate::rich_content::normalize_code_language)
                        .filter(|s| !s.is_empty() && s != "text")
                        .or_else(|| match raw_name.to_ascii_lowercase().as_str() {
                            "python" | "python3" => Some("python".to_string()),
                            "bash" | "ssh" | "shell" => Some("bash".to_string()),
                            "eval" => Some("python".to_string()),
                            _ => None,
                        });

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
                    // Capture drafted plan markdown/path for interactive ACP plan review cards.
                    update_plan_draft_from_tool(
                        &mut st.plan_draft,
                        &mut st.items,
                        &raw_name,
                        file_path.as_deref(),
                        &raw_input,
                        raw_output,
                        update,
                    );

                    let irc_tool_id = format!("irc-tool-{call_id}");
                    let is_write_tool = raw_name.trim().eq_ignore_ascii_case("write");
                    let raw_input_path = raw_input
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let is_send_op = raw_output
                        .and_then(|o| {
                            o.pointer("/details/message/op")
                                .or_else(|| o.pointer("/details/op"))
                                .and_then(Value::as_str)
                        })
                        .is_some_and(|op| op.eq_ignore_ascii_case("send"));
                    let has_existing_irc_tool = st.items.iter().any(|it| {
                        matches!(it, AgentTranscriptItem::Irc { id, .. } if id == &irc_tool_id)
                    });
                    let is_agent_uri_write = (is_write_tool
                        && raw_input_path.is_some_and(|p| p.starts_with("agent://")))
                        || is_send_op
                        || (is_write_tool && has_existing_irc_tool);
                    let is_proc_uri_write = is_write_tool
                        && (raw_input_path.is_some_and(|p| p.starts_with("proc://"))
                            || raw_output.and_then(|o| o.pointer("/details/proc")).is_some());
                    if is_agent_uri_write || is_proc_uri_write {
                        category = AgentToolCategory::Other;
                        if let Some(AgentTranscriptItem::Tool(existing)) =
                            st.items.iter_mut().find(|it| {
                                matches!(it, AgentTranscriptItem::Tool(tc) if tc.call_id == call_id)
                            })
                        {
                            existing.category = AgentToolCategory::Other;
                        }
                    }

                    let irc_to = raw_input_path
                        .and_then(|p| p.strip_prefix("agent://"))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| {
                            raw_output.and_then(|o| {
                                o.pointer("/details/message/to")
                                    .or_else(|| o.pointer("/details/message/receipts/0/to"))
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(|s| {
                                        s.strip_prefix("agent://")
                                            .unwrap_or(s)
                                            .trim()
                                            .to_string()
                                    })
                            })
                        })
                        .or_else(|| {
                            is_agent_uri_write.then(|| {
                                raw_output.and_then(|o| {
                                    o.pointer("/details/path")
                                        .and_then(Value::as_str)
                                        .map(|s| s.trim().strip_prefix("agent://").unwrap_or(s.trim()))
                                        .or_else(|| {
                                            o.pointer("/details/target")
                                                .or_else(|| o.pointer("/details/to"))
                                                .or_else(|| o.pointer("/details/id"))
                                                .and_then(Value::as_str)
                                                .map(str::trim)
                                        })
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string)
                                })
                            }).flatten()
                        });
                    let irc_body = raw_input
                        .get("content")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            raw_output.and_then(|o| {
                                o.pointer("/details/message")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                            })
                        })
                        .unwrap_or("")
                        .to_string();
                    let irc_status = raw_output
                        .and_then(|o| {
                            o.pointer("/details/message/receipts/0/outcome")
                                .or_else(|| o.pointer("/details/status"))
                                .or_else(|| o.pointer("/details/outcome"))
                                .or_else(|| o.pointer("/details/receipt"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                        .map(str::to_string)
                        .or_else(|| {
                            Some(
                                match status {
                                    AgentToolStatus::Completed => "delivered",
                                    AgentToolStatus::Failed => "failed",
                                    AgentToolStatus::Running => "sending",
                                }
                                .to_string(),
                            )
                        });
                    let emit_irc_pushback = is_agent_uri_write && irc_to.is_some();

                    let output_has_irc = output_text.contains("<task-result")
                        || output_text.contains("<irc");
                    let output_for_irc = if output_has_irc {
                        Some(output_text.clone())
                    } else {
                        None
                    };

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

                    apply_job_snapshots_from_raw_output(st, raw_output);
                    if let Some(irc_out) = output_for_irc {
                        let (_, blocks) = extract_irc_and_task_results(&irc_out);
                        if !blocks.is_empty() {
                            st.apply_parsed_irc_blocks(blocks);
                        }
                    }

                    if emit_irc_pushback && let Some(to) = irc_to {
                        st.upsert_irc_item(
                            irc_tool_id,
                            AgentIrcDirection::PushbackToAgent,
                            "Main".to_string(),
                            to,
                            irc_body,
                            irc_status,
                            now_unix_ms(),
                        );
                    } else if let Some(AgentTranscriptItem::Irc {
                        to: existing_to,
                        status: existing_status,
                        ..
                    }) = st.items.iter_mut().find(|it| {
                        matches!(it, AgentTranscriptItem::Irc { id, .. } if id == &irc_tool_id)
                    }) {
                        let mut updated = false;
                        if let Some(to) = irc_to.filter(|t| !t.is_empty())
                            && *existing_to != to
                        {
                            *existing_to = to;
                            updated = true;
                        }
                        if irc_status.is_some() && *existing_status != irc_status {
                            *existing_status = irc_status;
                            updated = true;
                        }
                        if updated {
                            st.bump();
                        }
                    }
                }
                _ => {}
            }
            true
        }
        _ => false,
    }
}

pub(crate) fn parse_elicitation_prompt_for_agent(
    params: &Value,
    rpc_id: Option<&Value>,
    plan_draft: &AgentPlanDraft,
    cwd: &Path,
    agent_kind: AgentKind,
) -> AgentElicitationPrompt {
    let default_msg = format!("{} needs your input", agent_kind.display_name());
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or(default_msg);

    let required_set: HashSet<String> = params
        .pointer("/requestedSchema/required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    fn parse_schema_options(node: &Value) -> Vec<AgentElicitationOption> {
        let mut out = Vec::new();
        if let Some(arr) = node.get("oneOf").or_else(|| node.get("anyOf")).and_then(Value::as_array) {
            for item in arr {
                if let Some(val_v) = item.get("const") {
                    let value = val_v
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| val_v.as_bool().map(|b| b.to_string()))
                        .or_else(|| val_v.as_i64().map(|n| n.to_string()))
                        .or_else(|| val_v.as_f64().map(|n| n.to_string()))
                        .unwrap_or_default();
                    if value.is_empty() {
                        continue;
                    }
                    let label = item
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| value.clone());
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    out.push(AgentElicitationOption {
                        value,
                        label,
                        description,
                    });
                } else if let Some(arr_enum) = item.get("enum").and_then(Value::as_array) {
                    for v in arr_enum {
                        if let Some(s) = v.as_str() {
                            out.push(AgentElicitationOption {
                                value: s.to_string(),
                                label: s.to_string(),
                                description: None,
                            });
                        }
                    }
                }
            }
        }
        if out.is_empty()
            && let Some(arr) = node.get("enum").and_then(Value::as_array)
        {
            let enum_names = node.get("enumNames").and_then(Value::as_array);
            for (idx, v) in arr.iter().enumerate() {
                if let Some(s) = v.as_str() {
                    let label = enum_names
                        .and_then(|ns| ns.get(idx))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .unwrap_or(s);
                    out.push(AgentElicitationOption {
                        value: s.to_string(),
                        label: label.to_string(),
                        description: None,
                    });
                }
            }
        }
        out
    }

    fn value_to_string_opt(v: &Value) -> Option<String> {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_bool().map(|b| b.to_string()))
            .or_else(|| v.as_i64().map(|n| n.to_string()))
            .or_else(|| v.as_u64().map(|n| n.to_string()))
            .or_else(|| v.as_f64().map(|n| n.to_string()))
    }

    let mut fields = Vec::new();
    if let Some(props) = params
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object)
    {
        for (key, schema) in props {
            let title = schema
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(key)
                .to_string();
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let schema_type = schema.get("type").and_then(Value::as_str);

            let (kind, options) = match schema_type {
                Some("array") => {
                    let opts = schema
                        .get("items")
                        .map(parse_schema_options)
                        .unwrap_or_else(|| parse_schema_options(schema));
                    (AgentElicitationFieldKind::MultiSelect, opts)
                }
                Some("boolean") => (AgentElicitationFieldKind::Boolean, Vec::new()),
                Some("number") | Some("integer") => (AgentElicitationFieldKind::Number, Vec::new()),
                _ => {
                    let opts = parse_schema_options(schema);
                    if !opts.is_empty() {
                        (AgentElicitationFieldKind::SingleSelect, opts)
                    } else {
                        (AgentElicitationFieldKind::Text, Vec::new())
                    }
                }
            };

            let default_values: Vec<String> = match schema.get("default") {
                Some(Value::Array(arr)) => arr.iter().filter_map(value_to_string_opt).collect(),
                Some(v) => value_to_string_opt(v).into_iter().collect(),
                None => Vec::new(),
            };

            let explicit_other = schema
                .get("x-allow-other")
                .and_then(Value::as_bool);
            let allow_other = explicit_other.unwrap_or_else(|| {
                matches!(
                    kind,
                    AgentElicitationFieldKind::SingleSelect
                        | AgentElicitationFieldKind::MultiSelect
                ) && !options.is_empty()
            });

            fields.push(AgentElicitationField {
                key: key.clone(),
                title,
                description,
                kind,
                options,
                required: required_set.contains(key),
                default_values,
                allow_other,
            });
        }
    }

    let plan_review = detect_plan_review_meta(params, &message, &fields, plan_draft, cwd);

    AgentElicitationPrompt {
        id: Uuid::new_v4().to_string(),
        rpc_id: rpc_id.cloned(),
        message,
        fields,
        resolved: None,
        plan_review,
    }
}

/// Returns `true` when `raw_path` refers to a plan markdown artifact such as `local://PLAN.md`,
/// `PLAN.md`, `FOO_PLAN.md`, or a markdown file inside a `plans/` directory.
pub fn is_plan_file_path(raw_path: &str) -> bool {
    let trimmed = raw_path.trim().to_ascii_lowercase().replace('\\', "/");
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("local://") {
        return rest.ends_with(".md");
    }
    let basename = trimmed.rsplit('/').next().unwrap_or(&trimmed);
    if !basename.ends_with(".md") {
        return false;
    }
    basename == "plan.md"
        || basename.ends_with("_plan.md")
        || basename.ends_with("-plan.md")
        || trimmed.contains("/.omp/plans/")
        || trimmed.contains("/plans/")
}

/// Resolves a plan path to a real host filesystem path, returning `None` for virtual `local://`
/// URIs and empty strings.
pub fn resolve_plan_disk_path(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("local://") {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return dirs::home_dir().map(|h| h.join(rest));
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(cwd.join(path))
    }
}

/// Converts a plan title into an uppercase snake-case `_PLAN.md` filename matching OMP's
/// autosave slug convention.
pub fn plan_filename_for_title(title: &str) -> String {
    const MAX_LEN: usize = 48;
    let mut slug = String::new();
    let mut prev_underscore = true;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            for up in ch.to_uppercase() {
                slug.push(up);
            }
            prev_underscore = false;
        } else if !prev_underscore {
            slug.push('_');
            prev_underscore = true;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.len() > MAX_LEN {
        let cut = slug[..MAX_LEN]
            .rfind('_')
            .filter(|&idx| idx > 0)
            .unwrap_or(MAX_LEN);
        slug.truncate(cut);
        while slug.ends_with('_') {
            slug.pop();
        }
    }
    if slug.is_empty() || slug == "PLAN" {
        "PLAN.md".to_string()
    } else if slug.ends_with("_PLAN") {
        format!("{slug}.md")
    } else {
        format!("{slug}_PLAN.md")
    }
}

/// Returns the default workspace save path under `<cwd>/.omp/plans/`, appending `-1`, `-2`, ...
/// if a file with that name already exists so auto-saves do not overwrite earlier plans.
pub fn default_plan_save_path(cwd: &Path, title: &str) -> PathBuf {
    let dir = cwd.join(".omp").join("plans");
    let filename = plan_filename_for_title(title);
    let candidate = dir.join(&filename);
    if !candidate.exists() {
        return candidate;
    }
    let stem = filename.strip_suffix(".md").unwrap_or(&filename);
    for n in 1..10_000 {
        let next = dir.join(format!("{stem}-{n}.md"));
        if !next.exists() {
            return next;
        }
    }
    candidate
}

/// Writes `content` to `custom_path` (when provided and non-empty, resolved relative to `cwd`)
/// or to `default_plan_save_path(cwd, title)`. Creates parent directories automatically.
pub fn save_plan_markdown(
    cwd: &Path,
    title: &str,
    content: &str,
    custom_path: Option<&str>,
) -> Result<PathBuf> {
    let target = match custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => resolve_plan_disk_path(cwd, raw)
            .ok_or_else(|| anyhow::anyhow!("Cannot save plan to virtual URI `{raw}`"))?,
        None => default_plan_save_path(cwd, title),
    };
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let mut normalized = content.to_string();
    if !normalized.is_empty() && !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    std::fs::write(&target, normalized)
        .with_context(|| format!("failed to write plan file {}", target.display()))?;
    Ok(target)
}

fn extract_markdown_plan_title(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
        if !trimmed.is_empty() {
            break;
        }
    }
    None
}

fn update_plan_draft_from_tool(
    draft: &mut AgentPlanDraft,
    items: &mut [AgentTranscriptItem],
    raw_name: &str,
    file_path: Option<&str>,
    raw_input: &Value,
    raw_output: Option<&Value>,
    update: &Value,
) {
    // Backfill path/title/content from plan-tool result details (e.g. `exit_plan_mode`).
    if let Some(details) = raw_output.and_then(|o| o.get("details")) {
        let det_path = details
            .get("planFilePath")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let det_title = details
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let det_content = details
            .get("planContent")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());

        if det_path.is_some() || det_title.is_some() || det_content.is_some() {
            if let Some(p) = det_path {
                draft.plan_path = Some(p.to_string());
            }
            if let Some(t) = det_title {
                draft.title = Some(t.to_string());
            }
            if let Some(c) = det_content {
                draft.content = Some(c.to_string());
            }
            if let Some(AgentTranscriptItem::Elicitation(el)) = items.iter_mut().rev().find(|it| {
                matches!(it, AgentTranscriptItem::Elicitation(e) if e.plan_review.is_some())
            }) && let Some(meta) = el.plan_review.as_mut()
            {
                if let Some(p) = det_path {
                    let cur_virtual = meta
                        .plan_path
                        .as_deref()
                        .is_none_or(|cur| cur.to_ascii_lowercase().starts_with("local://"));
                    if cur_virtual || !p.to_ascii_lowercase().starts_with("local://") {
                        meta.plan_path = Some(p.to_string());
                    }
                }
                if let Some(t) = det_title
                    && (meta.title.is_empty() || meta.title == "Implementation plan")
                {
                    meta.title = t.to_string();
                }
                if let Some(c) = det_content {
                    meta.content = c.to_string();
                    meta.is_truncated_preview = false;
                }
            }
        }
    }

    let tool_lower = raw_name.trim().to_ascii_lowercase();
    let is_write_or_edit = matches!(
        tool_lower.as_str(),
        "write" | "edit" | "ast_edit" | "create" | "apply_patch"
    );
    if !is_write_or_edit {
        return;
    }

    let candidate_path = file_path
        .or_else(|| {
            raw_input
                .get("path")
                .or_else(|| raw_input.get("file_path"))
                .or_else(|| raw_input.get("file"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(path_str) = candidate_path else {
        return;
    };
    if !is_plan_file_path(path_str) {
        return;
    }

    draft.plan_path = Some(path_str.to_string());

    // 1. Direct full-file write content in `rawInput`.
    if let Some(full) = raw_input
        .get("content")
        .or_else(|| raw_input.get("text"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        draft.content = Some(full.to_string());
        if let Some(title) = extract_markdown_plan_title(full) {
            draft.title = Some(title);
        }
        return;
    }

    // 2. ACP `content: [{ type: "diff", newText }]` carries full resulting file text.
    if let Some(new_text) = update
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|item| item.get("type").and_then(Value::as_str) == Some("diff"))
                .and_then(|item| item.get("newText").and_then(Value::as_str))
        })
        .filter(|s| !s.trim().is_empty())
    {
        draft.content = Some(new_text.to_string());
        if let Some(title) = extract_markdown_plan_title(new_text) {
            draft.title = Some(title);
        }
        return;
    }

    // 3. Fallback partial `old_text`/`new_text` edit against previously captured plan draft.
    if let Some(old_text) = raw_input
        .get("old_text")
        .or_else(|| raw_input.get("oldText"))
        .and_then(Value::as_str)
        && let Some(new_text) = raw_input
            .get("new_text")
            .or_else(|| raw_input.get("newText"))
            .and_then(Value::as_str)
        && let Some(existing) = draft.content.as_mut()
        && existing.contains(old_text)
    {
        *existing = existing.replacen(old_text, new_text, 1);
        if let Some(title) = extract_markdown_plan_title(existing) {
            draft.title = Some(title);
        }
    }
}

fn detect_plan_review_meta(
    params: &Value,
    message: &str,
    fields: &[AgentElicitationField],
    plan_draft: &AgentPlanDraft,
    cwd: &Path,
) -> Option<AgentPlanReviewMeta> {
    let mut matched_field = None;
    for f in fields {
        let approve = f.options.iter().find(|o| {
            o.value.eq_ignore_ascii_case("Approve and execute")
                || o.label.eq_ignore_ascii_case("Approve and execute")
        });
        let refine = f.options.iter().find(|o| {
            o.value.eq_ignore_ascii_case("Refine plan")
                || o.label.eq_ignore_ascii_case("Refine plan")
        });
        if let (Some(a), Some(r)) = (approve, refine) {
            matched_field = Some((f.key.clone(), a.value.clone(), r.value.clone()));
            break;
        }
    }
    let (field_key, approve_option, refine_option) = matched_field?;

    let (msg_title, msg_body, msg_truncated) = parse_acp_plan_message(message);

    let explicit_path = params
        .get("planFilePath")
        .or_else(|| params.pointer("/_meta/planFilePath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let plan_path = explicit_path.or_else(|| plan_draft.plan_path.clone());

    let explicit_content = params
        .get("planContent")
        .or_else(|| params.pointer("/_meta/planContent"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);

    let disk_content = if explicit_content.is_none() && plan_draft.content.is_none() {
        plan_path
            .as_deref()
            .and_then(|p| resolve_plan_disk_path(cwd, p))
            .filter(|p| p.is_file())
            .and_then(|p| std::fs::read_to_string(p).ok())
            .filter(|s| !s.trim().is_empty())
    } else {
        None
    };

    let (content, is_truncated_preview) = if let Some(c) = explicit_content {
        (c, false)
    } else if let Some(c) = plan_draft.content.clone().filter(|s| !s.trim().is_empty()) {
        (c, false)
    } else if let Some(c) = disk_content {
        (c, false)
    } else {
        (msg_body, msg_truncated)
    };

    let title = msg_title
        .or_else(|| plan_draft.title.clone())
        .or_else(|| extract_markdown_plan_title(&content))
        .unwrap_or_else(|| "Implementation plan".to_string());

    Some(AgentPlanReviewMeta {
        title,
        content,
        plan_path,
        field_key,
        approve_option,
        refine_option,
        is_truncated_preview,
    })
}

fn parse_acp_plan_message(message: &str) -> (Option<String>, String, bool) {
    let trimmed = message.trim();
    let (title, body_raw) = if let Some(rest) = trimmed.strip_prefix("Approve plan \"")
        && let Some((t, after)) = rest.split_once("\" and start implementation?")
    {
        let title = (!t.trim().is_empty()).then(|| t.trim().to_string());
        (title, after.trim())
    } else if let Some((_, after)) = trimmed.split_once("\n\n") {
        (None, after.trim())
    } else {
        (None, trimmed)
    };

    let mut is_truncated = false;
    let body = if let Some(stripped) = body_raw.strip_suffix('\u{2026}') {
        is_truncated = true;
        stripped.trim_end().to_string()
    } else if let Some(stripped) = body_raw.strip_suffix("\n...") {
        is_truncated = true;
        stripped.trim_end().to_string()
    } else {
        body_raw.to_string()
    };

    (title, body, is_truncated)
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

fn extract_subagent_workers_from_jobs_array(jobs: &[Value]) -> Vec<AgentSubagentWorker> {
    let mut workers = Vec::new();
    for job in jobs {
        let is_task_job = job
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("task"));
        if !is_task_job {
            continue;
        }
        let job_id = job
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let job_label = job
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if job_id.is_empty() && job_label.is_empty() {
            continue;
        }
        let id = if !job_id.is_empty() {
            job_id.to_string()
        } else {
            job_label.to_string()
        };
        let description = if !job_label.is_empty() {
            job_label.to_string()
        } else {
            id.clone()
        };
        let status_str = job
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let status = match status_str.as_str() {
            "completed" | "done" | "ok" | "succeeded" => AgentToolStatus::Completed,
            "failed" | "error" | "aborted" | "cancelled" | "canceled" => AgentToolStatus::Failed,
            _ => AgentToolStatus::Running,
        };
        let stage = match status_str.as_str() {
            "completed" | "done" | "ok" | "succeeded" => Some("Done".to_string()),
            "cancelled" | "canceled" | "aborted" => Some("Cancelled".to_string()),
            "failed" | "error" => Some("Failed".to_string()),
            _ => None,
        };
        workers.push(AgentSubagentWorker {
            id,
            parent_call_id: String::new(),
            agent_role: "task".to_string(),
            status,
            description,
            task_prompt: String::new(),
            resolved_model: job
                .get("resolvedModel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            resolved_thinking: job
                .get("resolvedThinkingLevel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            stage,
            completion_percent: (status == AgentToolStatus::Completed).then_some(100),
            last_intent: None,
            current_tool: None,
            current_tool_args: None,
            recent_tools: Vec::new(),
            recent_output: Vec::new(),
            final_output: None,
            error: None,
            tool_count: 0,
            requests: job.get("requests").and_then(Value::as_u64).unwrap_or(0) as u32,
            tokens: 0,
            context_tokens: job
                .get("contextTokens")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            context_window: job
                .get("contextWindow")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            cost_usd: job.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
            duration_ms: job.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
            is_async: true,
        });
    }
    workers
}

fn apply_job_snapshots_from_raw_output(
    st: &mut AgentTranscriptState,
    raw_output: Option<&Value>,
) {
    let Some(out) = raw_output else {
        return;
    };
    let mut changed = false;
    for ptr in ["/details/meta/jobs", "/details/proc/meta/jobs"] {
        let Some(jobs) = out.pointer(ptr).and_then(Value::as_array) else {
            continue;
        };
        for job in jobs {
            let job_id = job
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let job_label = job
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if job_id.is_empty() && job_label.is_empty() {
                continue;
            }
            let is_task_job = job
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| t.eq_ignore_ascii_case("task"));
            let existing_idx = st.subagents.iter().position(|w| {
                (!job_id.is_empty() && (w.id == job_id || w.description == job_id))
                    || (!job_label.is_empty() && (w.id == job_label || w.description == job_label))
            });
            if !is_task_job && existing_idx.is_none() {
                continue;
            }

            let status_str = job
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let mapped_status = match status_str.as_str() {
                "completed" | "done" | "ok" | "succeeded" => AgentToolStatus::Completed,
                "failed" | "error" | "aborted" | "cancelled" | "canceled" => {
                    AgentToolStatus::Failed
                }
                _ => AgentToolStatus::Running,
            };
            let mapped_stage = match status_str.as_str() {
                "completed" | "done" | "ok" | "succeeded" => Some("Done".to_string()),
                "cancelled" | "canceled" | "aborted" => Some("Cancelled".to_string()),
                "failed" | "error" => Some("Failed".to_string()),
                _ => None,
            };
            let duration_ms = job.get("durationMs").and_then(Value::as_u64);
            let resolved_model = job
                .get("resolvedModel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let resolved_thinking = job
                .get("resolvedThinkingLevel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let requests = job
                .get("requests")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let cost_usd = job.get("cost").and_then(Value::as_f64);
            let context_tokens = job.get("contextTokens").and_then(Value::as_u64);
            let context_window = job.get("contextWindow").and_then(Value::as_u64);

            if let Some(idx) = existing_idx {
                let w = &mut st.subagents[idx];
                let was_terminal = w.status != AgentToolStatus::Running;
                if (!was_terminal || mapped_status != AgentToolStatus::Running)
                    && w.status != mapped_status
                {
                    w.status = mapped_status;
                    changed = true;
                }
                if w.status != AgentToolStatus::Running
                    && (w.current_tool.is_some() || w.current_tool_args.is_some())
                {
                    w.current_tool = None;
                    w.current_tool_args = None;
                    changed = true;
                }
                if w.status == AgentToolStatus::Completed && w.completion_percent != Some(100) {
                    w.completion_percent = Some(100);
                    changed = true;
                }
                if let Some(stage) = mapped_stage
                    && w.stage.as_deref() != Some(stage.as_str())
                {
                    w.stage = Some(stage);
                    changed = true;
                }
                if let Some(d) = duration_ms
                    && d > w.duration_ms
                {
                    w.duration_ms = d;
                    changed = true;
                }
                if let Some(m) = resolved_model
                    && w.resolved_model.as_deref() != Some(m.as_str())
                {
                    w.resolved_model = Some(m);
                    changed = true;
                }
                if let Some(t) = resolved_thinking
                    && w.resolved_thinking.as_deref() != Some(t.as_str())
                {
                    w.resolved_thinking = Some(t);
                    changed = true;
                }
                if let Some(r) = requests
                    && r > w.requests
                {
                    w.requests = r;
                    changed = true;
                }
                if let Some(c) = cost_usd
                    && c > w.cost_usd
                {
                    w.cost_usd = c;
                    changed = true;
                }
                if let Some(ct) = context_tokens
                    && ct > w.context_tokens
                {
                    w.context_tokens = ct;
                    changed = true;
                }
                if let Some(cw) = context_window
                    && cw > w.context_window
                {
                    w.context_window = cw;
                    changed = true;
                }
            } else {
                let id = if !job_id.is_empty() {
                    job_id.to_string()
                } else {
                    job_label.to_string()
                };
                let description = if !job_label.is_empty() {
                    job_label.to_string()
                } else {
                    id.clone()
                };
                st.subagents.push(AgentSubagentWorker {
                    id,
                    parent_call_id: String::new(),
                    agent_role: "task".to_string(),
                    status: mapped_status,
                    description,
                    task_prompt: String::new(),
                    resolved_model,
                    resolved_thinking,
                    stage: mapped_stage,
                    completion_percent: (mapped_status == AgentToolStatus::Completed)
                        .then_some(100),
                    last_intent: None,
                    current_tool: None,
                    current_tool_args: None,
                    recent_tools: Vec::new(),
                    recent_output: Vec::new(),
                    final_output: None,
                    error: None,
                    tool_count: 0,
                    requests: requests.unwrap_or(0),
                    tokens: 0,
                    context_tokens: context_tokens.unwrap_or(0),
                    context_window: context_window.unwrap_or(0),
                    cost_usd: cost_usd.unwrap_or(0.0),
                    duration_ms: duration_ms.unwrap_or(0),
                    is_async: true,
                });
                changed = true;
            }
        }
    }
    if changed {
        st.bump();
    }
}

pub fn extract_subagent_workers(
    parent_call_id: &str,
    raw_input: &Value,
    raw_output: Option<&Value>,
) -> Vec<AgentSubagentWorker> {
    let mut workers = Vec::new();
    let details = raw_output.and_then(|o| o.get("details"));
    let explicit_async = details
        .and_then(|d| d.get("async"))
        .is_some_and(|a| !a.is_null());
    let has_pending_progress = details
        .and_then(|d| d.get("progress"))
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|item| {
                item.get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|s| {
                        matches!(s.to_ascii_lowercase().as_str(), "pending" | "queued")
                    })
            })
        });
    let has_completed_results = details
        .and_then(|d| d.get("results"))
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());
    let is_async = explicit_async || (has_pending_progress && !has_completed_results);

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
                "completed" | "done" | "ok" | "succeeded" => AgentToolStatus::Completed,
                "failed" | "error" | "aborted" | "cancelled" | "canceled" => {
                    AgentToolStatus::Failed
                }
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
            let output = item
                .get("output")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let item_status_str = item
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let status = if exit_code != 0
                || aborted
                || error.is_some()
                || matches!(
                    item_status_str.as_str(),
                    "failed" | "error" | "aborted" | "cancelled" | "canceled"
                )
            {
                AgentToolStatus::Failed
            } else if matches!(
                item_status_str.as_str(),
                "pending" | "running" | "in_progress" | "queued"
            ) || (is_async && output.is_none() && item.get("exitCode").is_none())
            {
                AgentToolStatus::Running
            } else {
                AgentToolStatus::Completed
            };

            let tool_count = item.get("toolCount").and_then(Value::as_u64).unwrap_or(0) as u32;
            let last_intent = item
                .get("lastIntent")
                .or_else(|| item.get("summary"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let recent_output: Vec<String> = item
                .get("recentOutput")
                .and_then(Value::as_array)
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();

            if let Some(existing) = workers.iter_mut().find(|w| w.id == id) {
                existing.status = status;
                existing.final_output = output;
                existing.error = error;
                if tool_count > 0 {
                    existing.tool_count = existing.tool_count.max(tool_count);
                }
                if last_intent.is_some() {
                    existing.last_intent = last_intent;
                }
                if !recent_output.is_empty() {
                    existing.recent_output = recent_output;
                }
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
                        .or_else(|| item.get("name"))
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
                    last_intent,
                    current_tool: None,
                    current_tool_args: None,
                    recent_tools: Vec::new(),
                    recent_output,
                    final_output: output,
                    error,
                    tool_count,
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
        let default_role = raw_input
            .get("agent")
            .and_then(Value::as_str)
            .unwrap_or("task")
            .to_string();
        for (idx, t) in tasks.iter().enumerate() {
            let id = t
                .get("id")
                .or_else(|| t.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("task-{}", idx + 1));
            let description = t
                .get("description")
                .or_else(|| t.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let assignment = t
                .get("assignment")
                .or_else(|| t.get("task"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let task_role = t
                .get("agent")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| default_role.clone());
            workers.push(AgentSubagentWorker {
                id,
                parent_call_id: parent_call_id.to_string(),
                agent_role: task_role,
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

pub(crate) fn summarize_tool_input_label(raw_name: &str, raw_input: &Value) -> Option<String> {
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
    if let Some(title) = get_s("title") {
        return Some(title.to_string());
    }
    if let Some(cmd) = get_s("command").or_else(|| get_s("cmd")) {
        return Some(cmd.lines().next().unwrap_or(cmd).to_string());
    }
    if let Some(code) = get_s("code") {
        let first = code
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(code);
        return Some(first.chars().take(72).collect());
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

fn extract_chunk_image(update: &Value) -> Option<AgentImageAttachment> {
    let content = update.get("content")?;
    if content.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let data = content.get("data").and_then(Value::as_str)?;
    let mime = content
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    let bytes = decode_base64_bytes(data)?;
    if bytes.is_empty() {
        return None;
    }
    let ext = match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    };
    Some(AgentImageAttachment {
        id: Uuid::new_v4().to_string(),
        name: format!("image.{ext}"),
        mime_type: mime.to_string(),
        bytes,
        data_base64: data.to_string(),
    })
}

fn parse_config_options(val: Option<&Value>) -> Vec<AgentConfigOption> {
    parse_config_options_with_windows(val).0
}

fn parse_config_options_with_windows(
    val: Option<&Value>,
) -> (Vec<AgentConfigOption>, HashMap<String, u64>) {
    let mut windows = HashMap::new();
    let Some(arr) = val.and_then(Value::as_array) else {
        return (Vec::new(), windows);
    };
    let opts = arr
        .iter()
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
                            if let Some(cw) = o
                                .pointer("/_meta/contextWindow")
                                .and_then(Value::as_u64)
                                .filter(|&w| w > 0)
                            {
                                windows.insert(value.clone(), cw);
                            }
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
        .collect();
    (opts, windows)
}

/// Resolves exact MCP server & tool names from OMP's `rawOutput.details.serverName`
/// (most reliable) or OMP's `mcp__<server>_<tool>` / `mcp__<server>__<tool>` convention.
pub(crate) fn detect_mcp_server_and_tool(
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

/// Dispatches tool categories across all 5 coding agents (OMP, Claude Code, Antigravity,
/// Codex, Pi) by normalized tool `name`, falling back to ACP `kind` and title hints.
pub(crate) fn classify_tool_category(
    kind: Option<&str>,
    name: &str,
    title: &str,
) -> AgentToolCategory {
    let exact = name.trim().to_ascii_lowercase();
    match exact.as_str() {
        "read" | "read_file" | "view_file" | "view_file_outline" | "view_code_item"
        | "list_dir" | "ls" => return AgentToolCategory::Read,
        "edit" | "write" | "write_file" | "write_to_file" | "replace_file_content"
        | "multi_replace_file_content" | "multiedit" | "notebook" | "notebookedit"
        | "ast_edit" | "apply_patch" => return AgentToolCategory::Edit,
        "bash" | "python" | "ssh" | "eval" | "shell" | "run_command" | "command_status"
        | "send_command_input" => return AgentToolCategory::Shell,
        "grep" | "find" | "glob" | "ast_grep" | "search_tool_bm25" | "grep_search"
        | "find_by_name" | "codebase_search" => return AgentToolCategory::Search,
        "web_search" | "websearch" | "fetch" | "webfetch" | "read_url_content"
        | "search_web" | "web" => return AgentToolCategory::Web,
        "lsp" => return AgentToolCategory::Lsp,
        "debug" => return AgentToolCategory::Debug,
        "todo" | "todos" | "todo_write" | "todowrite" | "todo_read" | "todoread"
        | "exit_plan_mode" | "exitplanmode" | "enterplanmode" | "plan" => {
            return AgentToolCategory::Todo;
        }
        "ask" | "askuserquestion" => return AgentToolCategory::Ask,
        "github" | "gitlab" => return AgentToolCategory::GitHub,
        "checkpoint" | "rewind" => return AgentToolCategory::Checkpoint,
        "retain" | "recall" | "reflect" | "memory_edit" | "learn" | "manage_skill"
        | "load_skill" | "skill" => return AgentToolCategory::Memory,
        "security_scan" => return AgentToolCategory::Security,
        "browser" | "browser_subagent" | "computer" | "render_mermaid" | "generate_image"
        | "inspect_image" => return AgentToolCategory::Browser,
        "task" | "agent" | "wait" | "subagent" => return AgentToolCategory::Subagent,
        _ => {}
    }

    let k = kind.unwrap_or("").to_ascii_lowercase();
    let n = format!("{} {}", exact, title.to_ascii_lowercase());
    if k.contains("edit") || k.contains("write") || n.contains("edit ") || n.contains("write ") {
        AgentToolCategory::Edit
    } else if k.contains("read") || n.starts_with("read") {
        AgentToolCategory::Read
    } else if k.contains("execute")
        || k.contains("bash")
        || n.contains("bash")
        || n.contains("shell")
    {
        AgentToolCategory::Shell
    } else if k.contains("fetch") || n.contains("web_search") || n.contains("fetch ") {
        AgentToolCategory::Web
    } else if k.contains("search")
        || n.contains("grep")
        || n.contains("glob")
        || n.contains("find")
    {
        AgentToolCategory::Search
    } else if k.contains("subagent") || n.contains("subagent") || n.starts_with("task") {
        AgentToolCategory::Subagent
    } else {
        AgentToolCategory::Other
    }
}

pub(crate) fn extract_inline_diffs(update: &Value, raw_input: &Value) -> Vec<AgentInlineDiff> {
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
    if diffs.is_empty() {
        let path = raw_input
            .get("path")
            .or_else(|| raw_input.get("file_path"))
            .or_else(|| raw_input.get("TargetFile"))
            .and_then(Value::as_str)
            .unwrap_or("file")
            .to_string();

        // Single-edit shape: OMP (`old_text`/`new_text`), Claude Code (`old_string`/`new_string`),
        // Antigravity (`TargetContent`/`ReplacementContent`).
        if let Some(old_text) = raw_input
            .get("old_text")
            .or_else(|| raw_input.get("oldText"))
            .or_else(|| raw_input.get("old_string"))
            .or_else(|| raw_input.get("TargetContent"))
            .and_then(Value::as_str)
            && let Some(new_text) = raw_input
                .get("new_text")
                .or_else(|| raw_input.get("newText"))
                .or_else(|| raw_input.get("new_string"))
                .or_else(|| raw_input.get("ReplacementContent"))
                .and_then(Value::as_str)
        {
            diffs.push(AgentInlineDiff {
                path: path.clone(),
                old_text: old_text.to_string(),
                new_text: new_text.to_string(),
            });
        } else if let Some(edits) = raw_input
            .get("edits")
            .or_else(|| raw_input.get("ReplacementChunks"))
            .and_then(Value::as_array)
        {
            for ed in edits {
                if let Some(old_text) = ed
                    .get("old_string")
                    .or_else(|| ed.get("old_text"))
                    .or_else(|| ed.get("TargetContent"))
                    .and_then(Value::as_str)
                    && let Some(new_text) = ed
                        .get("new_string")
                        .or_else(|| ed.get("new_text"))
                        .or_else(|| ed.get("ReplacementContent"))
                        .and_then(Value::as_str)
                {
                    diffs.push(AgentInlineDiff {
                        path: path.clone(),
                        old_text: old_text.to_string(),
                        new_text: new_text.to_string(),
                    });
                }
            }
        }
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
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, HashMap<String, u64>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = cache.lock().get(omp_bin) {
        return cached.clone();
    }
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
    let parsed = parse_omp_models_context_windows(&raw);
    if !parsed.is_empty() {
        cache.lock().insert(omp_bin.to_path_buf(), parsed.clone());
    }
    parsed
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

pub(crate) fn handle_session_load_error(st: &mut AgentTranscriptState, err_msg: &str) {
    let clean = err_msg.trim();
    let text = if clean.is_empty() {
        "Failed to load saved session. Started a new session instead.".to_string()
    } else {
        format!("Failed to load saved session: {clean}. Started a new session instead.")
    };
    st.replaying_history = false;
    st.session_id = None;
    st.session_title = None;
    st.items.push(AgentTranscriptItem::Notice {
        id: Uuid::new_v4().to_string(),
        text,
        is_error: true,
    });
    st.bump();
}

/// Summary metadata for a persisted OMP session `.jsonl` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmpSessionSummary {
    pub session_id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    pub model: Option<String>,
    pub user_turns: usize,
    pub message_count: usize,
    pub updated_at_ms: u64,
    pub file_size: u64,
    pub jsonl_path: PathBuf,
}

impl OmpSessionSummary {
    pub fn display_title(&self) -> String {
        if let Some(raw) = self.title.as_deref() {
            let stripped = strip_leading_pua_prefix(raw.trim()).trim();
            if !stripped.is_empty() {
                return stripped.to_string();
            }
        }
        if let Some(raw) = self.first_user_prompt.as_deref() {
            let cleaned = clean_session_prompt_preview(raw);
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
        "Untitled session".to_string()
    }

    pub fn workspace_label(&self) -> String {
        let name = self
            .cwd
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty());
        match name {
            Some(n) => n.to_string(),
            None => {
                let s = self.cwd.to_string_lossy();
                if s.is_empty() {
                    "workspace".to_string()
                } else {
                    s.into_owned()
                }
            }
        }
    }

    pub fn matches_workspace(&self, workspace: &Path) -> bool {
        if self.cwd == workspace {
            return true;
        }
        if let (Ok(a), Ok(b)) = (fs::canonicalize(&self.cwd), fs::canonicalize(workspace)) {
            return a == b;
        }
        self.cwd.to_string_lossy().trim_end_matches('/')
            == workspace.to_string_lossy().trim_end_matches('/')
    }
}

fn is_pua_char(c: char) -> bool {
    matches!(
        c,
        '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}'
    )
}

fn strip_leading_pua_prefix(raw: &str) -> &str {
    let mut s = raw.trim_start();
    let mut stripped_any = false;
    while let Some(c) = s.chars().next() {
        if is_pua_char(c) {
            stripped_any = true;
            s = s[c.len_utf8()..].trim_start();
        } else if stripped_any && matches!(c, '·' | '|' | '-' | '—' | ':') {
            s = s[c.len_utf8()..].trim_start();
            break;
        } else {
            break;
        }
    }
    s
}

fn strip_system_reminder_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + OPEN.len()..];
        if let Some(end) = after_open.find(CLOSE) {
            rest = &after_open[end + CLOSE.len()..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

/// Returns `true` if `title` is a generic agent placeholder (e.g. `"OMP Agent"`, `"Claude Agent"`,
/// `"Claude Code"`, `"Codex"`, `"Pi"`, `"Antigravity"`, `"Agent"`, `"Untitled session"`),
/// rather than a meaningful session topic or user-chosen tab name.
pub fn is_generic_agent_title(title: &str) -> bool {
    let normalized = title.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return true;
    }
    if matches!(
        normalized.as_str(),
        "agent"
            | "untitled"
            | "untitled session"
            | "new session"
            | "omp"
            | "omp agent"
            | "claude"
            | "claude code"
            | "claude agent"
            | "claude code agent"
            | "codex"
            | "codex agent"
            | "antigravity"
            | "antigravity agent"
            | "agy"
            | "agy agent"
            | "pi"
            | "pi agent"
    ) {
        return true;
    }
    // Catch any generic "<X> Agent" placeholder (e.g. "Gemini Agent", "AI Agent").
    let mut parts = normalized.split_whitespace();
    if let (Some(first), Some(second), None) = (parts.next(), parts.next(), parts.next())
        && second == "agent"
        && first.len() <= 20
        && first.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return true;
    }
    false
}

/// Derives a concise, sidebar-friendly session topic title from a user prompt.
pub fn derive_session_title_from_prompt(raw: &str) -> String {
    let preview = clean_session_prompt_preview(raw);
    let mut s = preview.trim();

    // Unwrap leading slash-skill invocations (`/skill:foo bar` or `/skill foo bar`) so the
    // sidebar shows what the session is actually about.
    if let Some(rest) = s
        .strip_prefix("/skill:")
        .or_else(|| s.strip_prefix("/SKILL:"))
    {
        let mut split = rest.splitn(2, char::is_whitespace);
        let skill_name = split.next().unwrap_or("").trim();
        let after = split.next().unwrap_or("").trim();
        s = if !after.is_empty() { after } else { skill_name };
    } else if let Some(rest) = s
        .strip_prefix("/skill ")
        .or_else(|| s.strip_prefix("/SKILL "))
    {
        let mut split = rest.trim_start().splitn(2, char::is_whitespace);
        let skill_name = split.next().unwrap_or("").trim();
        let after = split.next().unwrap_or("").trim();
        s = if !after.is_empty() { after } else { skill_name };
    }

    // Trim leading markdown heading / quote / bullet decoration.
    loop {
        let next = s
            .trim_start_matches('#')
            .trim_start_matches('>')
            .trim_start();
        if let Some(bullet) = next.strip_prefix("- ").or_else(|| next.strip_prefix("* ")) {
            s = bullet.trim_start();
        } else if next.len() != s.len() {
            s = next;
        } else {
            break;
        }
    }

    const MAX_LEN: usize = 56;
    if s.chars().count() <= MAX_LEN {
        return s.to_string();
    }
    // Prefer truncating cleanly on a word boundary so sidebar labels never split mid-word.
    let mut taken: String = s.chars().take(MAX_LEN - 1).collect();
    if let Some(space_idx) = taken.rfind(' ')
        && space_idx >= 24
    {
        taken.truncate(space_idx);
    }
    let trimmed = taken.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-'));
    format!("{trimmed}…")
}

fn clean_session_prompt_preview(raw: &str) -> String {
    let sanitized = sanitize_user_message_for_display(raw);
    let without_reminders = strip_system_reminder_blocks(&sanitized);
    let stripped = strip_leading_pua_prefix(&without_reminders);
    let mut collapsed = String::with_capacity(stripped.len().min(160));
    let mut prev_ws = false;
    for ch in stripped.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !collapsed.is_empty() {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
        if collapsed.chars().count() >= 96 {
            break;
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.chars().count() > 88 {
        let mut s: String = trimmed.chars().take(87).collect();
        s.push('…');
        s
    } else {
        trimmed.to_string()
    }
}

fn extract_json_str_field_fast(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = line.find(&needle)?;
    let rest = line[pos + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        hex.push(chars.next()?);
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    }
                }
                other => out.push(other),
            },
            '"' => return Some(out),
            other => out.push(other),
        }
    }
    None
}

fn extract_user_message_text(msg: &Value) -> Option<String> {
    if let Some(s) = msg.get("content").and_then(Value::as_str) {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(arr) = msg.get("content").and_then(Value::as_array) {
        for block in arr {
            if let Some(s) = block.get("text").and_then(Value::as_str) {
                let cleaned = strip_system_reminder_blocks(s);
                if !cleaned.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            }
        }
        for block in arr {
            if let Some(s) = block.get("text").and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                return Some(s.trim().to_string());
            }
        }
    }
    None
}

fn parse_timestamp_ms(val: &Value) -> Option<u64> {
    if let Some(s) = val.as_str() {
        return parse_iso8601_unix_secs(s).and_then(|sec| u64::try_from(sec).ok()).map(|sec| sec * 1000);
    }
    val.as_u64().map(|n| if n < 10_000_000_000 { n * 1000 } else { n })
}

fn session_id_from_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    if let Some((_, sid)) = stem.rsplit_once('_')
        && !sid.is_empty()
    {
        return Some(sid.to_string());
    }
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Summarizes a single OMP session `.jsonl` file using fast line-by-line pre-filtering
/// so multi-megabyte tool output lines are skipped without JSON parsing.
pub fn summarize_omp_session_jsonl(path: &Path) -> Option<OmpSessionSummary> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let file_size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let file = fs::File::open(path).ok()?;
    let reader = BufReader::with_capacity(64 * 1024, file);

    let mut session_id = session_id_from_filename(path).unwrap_or_default();
    let mut cwd = PathBuf::new();
    let mut title: Option<String> = None;
    let mut first_user_prompt: Option<String> = None;
    let mut model: Option<String> = None;
    let mut user_turns = 0usize;
    let mut message_count = 0usize;
    let mut updated_at_ms = mtime_ms;

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Fast substring pre-filters keep large toolResult/assistant payloads unparsed.
        let is_session_hdr =
            trimmed.contains("\"type\":\"session\"") || trimmed.contains("\"type\": \"session\"");
        let is_session_info = trimmed.contains("\"type\":\"session_info\"")
            || trimmed.contains("\"type\": \"session_info\"");
        let is_model_change = trimmed.contains("\"type\":\"model_change\"")
            || trimmed.contains("\"type\": \"model_change\"");
        let is_message =
            trimmed.contains("\"type\":\"message\"") || trimmed.contains("\"type\": \"message\"");
        let is_skill_custom = (trimmed.contains("\"type\":\"custom_message\"")
            || trimmed.contains("\"type\": \"custom_message\""))
            && (trimmed.contains("\"customType\":\"skill-prompt\"")
                || trimmed.contains("\"customType\": \"skill-prompt\""));

        if is_session_hdr {
            if let Ok(obj) = serde_json::from_str::<Value>(trimmed) {
                if let Some(id) = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    session_id = id.to_string();
                }
                if let Some(c) = obj.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    cwd = PathBuf::from(c);
                }
                if let Some(t) = obj
                    .get("title")
                    .or_else(|| obj.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    title = Some(t.to_string());
                }
                if let Some(ts) = obj.get("timestamp").and_then(parse_timestamp_ms) {
                    updated_at_ms = updated_at_ms.max(ts);
                }
            }
            continue;
        }

        if is_session_info {
            if let Ok(obj) = serde_json::from_str::<Value>(trimmed) {
                if let Some(t) = obj
                    .get("title")
                    .or_else(|| obj.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    title = Some(t.to_string());
                }
                if let Some(ts) = obj.get("timestamp").and_then(parse_timestamp_ms) {
                    updated_at_ms = updated_at_ms.max(ts);
                }
            }
            continue;
        }

        if is_model_change {
            if let Ok(obj) = serde_json::from_str::<Value>(trimmed)
                && let Some(m) = obj
                    .get("modelId")
                    .or_else(|| obj.get("model"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                model = Some(m.to_string());
            }
            continue;
        }

        if is_skill_custom {
            user_turns += 1;
            message_count += 1;
            if first_user_prompt.is_none()
                && trimmed.len() <= 256 * 1024
                && let Ok(obj) = serde_json::from_str::<Value>(trimmed)
            {
                if let Some(ts) = obj.get("timestamp").and_then(parse_timestamp_ms) {
                    updated_at_ms = updated_at_ms.max(ts);
                }
                let prompt_opt = obj
                    .pointer("/details/prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        extract_user_message_text(&obj)
                            .map(|t| sanitize_user_message_for_display(&t).into_owned())
                    });
                if let Some(text) = prompt_opt
                    && !clean_session_prompt_preview(&text).is_empty()
                {
                    first_user_prompt = Some(text);
                }
            }
            continue;
        }

        if !is_message {
            continue;
        }

        let is_tool_result = trimmed.contains("\"role\":\"toolResult\"")
            || trimmed.contains("\"role\": \"toolResult\"");
        if is_tool_result {
            message_count += 1;
            continue;
        }

        let is_user =
            trimmed.contains("\"role\":\"user\"") || trimmed.contains("\"role\": \"user\"");
        if is_user {
            user_turns += 1;
            message_count += 1;
            if first_user_prompt.is_none()
                && trimmed.len() <= 256 * 1024
                && let Ok(obj) = serde_json::from_str::<Value>(trimmed)
            {
                if let Some(ts) = obj.get("timestamp").and_then(parse_timestamp_ms) {
                    updated_at_ms = updated_at_ms.max(ts);
                }
                if let Some(msg) = obj.get("message")
                    && let Some(text) = extract_user_message_text(msg)
                    && !clean_session_prompt_preview(&text).is_empty()
                {
                    first_user_prompt = Some(text);
                }
            }
            continue;
        }

        let is_assistant = trimmed.contains("\"role\":\"assistant\"")
            || trimmed.contains("\"role\": \"assistant\"");
        if is_assistant {
            message_count += 1;
            if let Some(m) = extract_json_str_field_fast(trimmed, "model")
                && !m.trim().is_empty()
            {
                model = Some(m);
            }
            if let Some(ts_str) = extract_json_str_field_fast(trimmed, "timestamp")
                && let Some(sec) = parse_iso8601_unix_secs(&ts_str)
                && let Ok(sec_u) = u64::try_from(sec)
            {
                updated_at_ms = updated_at_ms.max(sec_u * 1000);
            }
        }
    }

    if session_id.is_empty() {
        return None;
    }

    Some(OmpSessionSummary {
        session_id,
        cwd,
        title,
        first_user_prompt,
        model,
        user_turns,
        message_count,
        updated_at_ms,
        file_size,
        jsonl_path: path.to_path_buf(),
    })
}

/// Lists persisted Emu SQLite sessions via `emu session list --json`, sorted newest-first.
pub fn list_emu_sessions(
    override_path: Option<&str>,
    workspace_filter: Option<&Path>,
    limit: usize,
) -> Vec<OmpSessionSummary> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(emu_bin) = resolve_agent_binary(AgentKind::Emu, override_path) else {
        return Vec::new();
    };
    let mut cmd = Command::new(&emu_bin);
    cmd.args(["session", "list", "--json", "--limit", &limit.to_string()]);
    if let Some(cwd) = workspace_filter {
        cmd.args(["--cwd", &cwd.to_string_lossy()]);
    }
    let Ok(output) = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(arr) = serde_json::from_slice::<Vec<Value>>(&output.stdout) else {
        return Vec::new();
    };
    let db_path = dirs::home_dir()
        .map(|h| h.join(".emu").join("emu.db"))
        .unwrap_or_else(|| PathBuf::from("~/.emu/emu.db"));
    arr.into_iter()
        .filter_map(|v| {
            let session_id = v.get("sessionId").and_then(Value::as_str)?.to_string();
            let cwd = PathBuf::from(v.get("cwd").and_then(Value::as_str).unwrap_or("."));
            let title = v
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let model = v.get("model").and_then(Value::as_str).map(str::to_string);
            let message_count = v.get("messageCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            let updated_at_ms = v.get("updatedAtMs").and_then(Value::as_u64).unwrap_or(0);
            Some(OmpSessionSummary {
                session_id,
                cwd,
                title,
                first_user_prompt: None,
                model,
                user_turns: message_count / 2,
                message_count,
                updated_at_ms,
                file_size: 0,
                jsonl_path: db_path.clone(),
            })
        })
        .collect()
}

/// Lists persisted OMP sessions from the default sessions directory, sorted newest-first.
pub fn list_omp_sessions(
    workspace_filter: Option<&Path>,
    include_empty: bool,
    limit: usize,
) -> Vec<OmpSessionSummary> {
    list_omp_sessions_in_dir(&resolve_omp_sessions_dir(), workspace_filter, include_empty, limit)
}

/// Lists persisted OMP sessions under `root`, sorted newest-first.
pub fn list_omp_sessions_in_dir(
    root: &Path,
    workspace_filter: Option<&Path>,
    include_empty: bool,
    limit: usize,
) -> Vec<OmpSessionSummary> {
    if !root.is_dir() || limit == 0 {
        return Vec::new();
    }

    // Collect candidate JSONL files with mtimes first so we can avoid deeply scanning
    // stale archives when there are hundreds of files and no workspace filter.
    let mut candidates: Vec<(u64, PathBuf)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                let mtime_ms = fs::metadata(&p)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                candidates.push((mtime_ms, p));
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let mut out = Vec::new();
    for (_mtime, path) in candidates {
        let Some(summary) = summarize_omp_session_jsonl(&path) else {
            continue;
        };
        if !include_empty && summary.user_turns == 0 && summary.title.is_none() {
            continue;
        }
        if let Some(ws) = workspace_filter
            && !summary.matches_workspace(ws)
        {
            continue;
        }
        out.push(summary);
        if out.len() >= limit {
            break;
        }
    }
    out.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
    out.truncate(limit);
    out
}

pub fn find_omp_session_jsonl(session_id: &str) -> Option<PathBuf> {
    let sessions_root = resolve_omp_sessions_dir();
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

/// Fast disk-only lookup for a persisted agent session's topic title (used to hydrate
/// sidebar names for inactive restored tabs without spawning their agent subprocesses).
pub fn lookup_agent_session_title(agent: AgentKind, session_id: &str) -> Option<String> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return None;
    }
    match agent {
        AgentKind::Omp => {
            let path = find_omp_session_jsonl(sid)?;
            let summary = summarize_omp_session_jsonl(&path)?;
            let raw = summary
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !is_generic_agent_title(s))
                .map(str::to_string)
                .or_else(|| {
                    summary
                        .first_user_prompt
                        .as_deref()
                        .map(derive_session_title_from_prompt)
                        .filter(|s| !s.is_empty() && !is_generic_agent_title(s))
                })?;
            Some(raw)
        }
        _ => None,
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn short_irc_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn parse_timestamp_ms_precise(val: &Value) -> Option<u64> {
    if let Some(s) = val.as_str() {
        let base_secs = parse_iso8601_unix_secs(s)?;
        let base_ms = u64::try_from(base_secs).ok()? * 1000;
        let sub_ms = s
            .get(19..)
            .and_then(|rest| rest.strip_prefix('.'))
            .map(|frac| {
                let digits: String = frac.chars().take_while(|c| c.is_ascii_digit()).collect();
                match digits.len() {
                    0 => 0,
                    1 => digits.parse::<u64>().unwrap_or(0) * 100,
                    2 => digits.parse::<u64>().unwrap_or(0) * 10,
                    _ => digits[..3].parse::<u64>().unwrap_or(0),
                }
            })
            .unwrap_or(0);
        return Some(base_ms + sub_ms);
    }
    parse_timestamp_ms(val)
}

fn extract_thinking_intent(raw: &str) -> Option<String> {
    if let Some(start) = raw.find("**")
        && let Some(end_rel) = raw[start + 2..].find("**")
    {
        let heading = raw[start + 2..start + 2 + end_rel].trim();
        if !heading.is_empty() {
            return Some(truncate_chars(heading, 140));
        }
    }
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| truncate_chars(l, 140))
}

fn summarize_subagent_tool_args(tool_name: &str, args: Option<&Value>) -> Option<String> {
    let raw = args?;
    if raw.is_null() {
        return None;
    }
    let parsed_owned;
    let obj = if let Some(s) = raw.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed)
            && v.is_object()
        {
            parsed_owned = v;
            &parsed_owned
        } else {
            let first = trimmed
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or(trimmed);
            return Some(truncate_chars(first, 72));
        }
    } else {
        raw
    };

    if let Some(label) = summarize_tool_input_label(tool_name, obj) {
        return Some(truncate_chars(&label, 72));
    }
    for key in ["input", "url", "target", "description", "action", "id"] {
        if let Some(val) = obj.get(key).and_then(Value::as_str) {
            let first = val
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("");
            if !first.is_empty() {
                return Some(truncate_chars(first, 72));
            }
        }
    }
    None
}

fn extract_message_plain_text(msg: &Value) -> String {
    match msg.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => {
            let mut buf = String::new();
            for item in arr {
                if item.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(t) = item.get("text").and_then(Value::as_str)
                {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(t);
                }
            }
            buf
        }
        _ => String::new(),
    }
}

fn parse_omp_subagent_jsonl_with_stop_reason(raw: &str) -> (SubagentLiveActivity, Option<String>) {
    let mut out = SubagentLiveActivity::default();
    let mut last_ts_ms: Option<u64> = None;
    let mut last_stop_reason: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let entry_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match entry_type {
            "session" => {
                if out.started_ms.is_none() {
                    out.started_ms = obj.get("timestamp").and_then(parse_timestamp_ms_precise);
                }
            }
            "custom" => {
                if obj.get("customType").and_then(Value::as_str) == Some("session_exit") {
                    if let Some(ts) = obj.get("timestamp").and_then(parse_timestamp_ms_precise) {
                        last_ts_ms = Some(last_ts_ms.map_or(ts, |prev| prev.max(ts)));
                    }
                    let data = obj.get("data");
                    let reason = data
                        .and_then(|d| d.get("reason"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let kind = data
                        .and_then(|d| d.get("kind"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let reason_lower = reason.as_deref().unwrap_or("").to_ascii_lowercase();
                    let kind_lower = kind.as_deref().unwrap_or("").to_ascii_lowercase();
                    let stop_is_failed = matches!(
                        last_stop_reason.as_deref(),
                        Some("aborted" | "error")
                    );
                    let exit_is_failed = reason_lower.contains("abort")
                        || reason_lower.contains("error")
                        || reason_lower.contains("cancel")
                        || kind_lower.contains("abort")
                        || kind_lower.contains("error")
                        || kind_lower.contains("cancel");
                    if stop_is_failed || exit_is_failed {
                        out.finished_status = Some(AgentToolStatus::Failed);
                        out.finish_reason = Some(
                            if reason_lower.contains("cancel")
                                || reason_lower.contains("abort")
                                || last_stop_reason.as_deref() == Some("aborted")
                            {
                                "Cancelled".to_string()
                            } else {
                                reason.or(kind).unwrap_or_else(|| "Failed".to_string())
                            },
                        );
                    } else {
                        out.finished_status = Some(AgentToolStatus::Completed);
                        out.finish_reason = reason.or(kind).or_else(|| Some("Done".to_string()));
                    }
                    out.current_tool = None;
                    out.current_tool_args = None;
                }
            }
            "message" => {
                let Some(msg) = obj.get("message") else {
                    continue;
                };
                let ts_ms = obj
                    .get("timestamp")
                    .or_else(|| msg.get("timestamp"))
                    .and_then(parse_timestamp_ms_precise);
                if out.started_ms.is_none() {
                    out.started_ms = ts_ms;
                }
                if let Some(ts) = ts_ms {
                    last_ts_ms = Some(last_ts_ms.map_or(ts, |prev| prev.max(ts)));
                }
                let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                match role {
                    "assistant" => {
                        if let Some(sr) = msg
                            .get("stopReason")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            last_stop_reason = Some(sr.to_ascii_lowercase());
                        }
                        let Some(content) = msg.get("content").and_then(Value::as_array) else {
                            continue;
                        };
                        for block in content {
                            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                                "toolCall" => {
                                    out.tool_count = out.tool_count.saturating_add(1);
                                    let name = block
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tool")
                                        .trim()
                                        .to_string();
                                    let args_val = block.get("arguments");
                                    if name.eq_ignore_ascii_case("write")
                                        && let Some(raw_args) = args_val
                                    {
                                        let parsed_owned;
                                        let args_obj = if let Some(s) = raw_args.as_str() {
                                            if let Ok(v) = serde_json::from_str::<Value>(s.trim()) {
                                                parsed_owned = v;
                                                Some(&parsed_owned)
                                            } else {
                                                None
                                            }
                                        } else if raw_args.is_object() {
                                            Some(raw_args)
                                        } else {
                                            None
                                        };
                                        if let Some(aobj) = args_obj
                                            && let Some(raw_path) =
                                                aobj.get("path").and_then(Value::as_str)
                                            && let Some(target) =
                                                raw_path.trim().strip_prefix("agent://")
                                        {
                                            let target = target.trim();
                                            let body = aobj
                                                .get("content")
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .trim()
                                                .to_string();
                                            if !target.is_empty() && !body.is_empty() {
                                                out.irc_messages.push(ParsedIrcBlock {
                                                    from: String::new(),
                                                    to: target.to_string(),
                                                    agent_role: None,
                                                    body,
                                                    status: Some("sent".to_string()),
                                                    is_task_result: false,
                                                    model: None,
                                                    duration_ms: None,
                                                });
                                            }
                                        }
                                    }
                                    let short_arg = summarize_subagent_tool_args(&name, args_val);
                                    out.recent_tools.push(WorkerRecentTool {
                                        tool: name.clone(),
                                        args: short_arg.clone().unwrap_or_default(),
                                        end_ms: ts_ms.unwrap_or(0),
                                    });
                                    if out.recent_tools.len() > 16 {
                                        let excess = out.recent_tools.len() - 16;
                                        out.recent_tools.drain(0..excess);
                                    }
                                    out.current_tool = Some(name);
                                    out.current_tool_args = short_arg;
                                }
                                "thinking" => {
                                    if let Some(thinking) = block
                                        .get("thinking")
                                        .or_else(|| block.get("text"))
                                        .and_then(Value::as_str)
                                        && let Some(intent) = extract_thinking_intent(thinking)
                                    {
                                        out.last_intent = Some(intent);
                                    }
                                }
                                "text" => {
                                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                                        let t = text.trim();
                                        if !t.is_empty() {
                                            out.latest_text = Some(truncate_chars(t, 1000));
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "toolResult" => {
                        out.current_tool = None;
                        out.current_tool_args = None;
                        if msg.get("isError").and_then(Value::as_bool).unwrap_or(false) {
                            out.has_error = true;
                            let err_text = extract_message_plain_text(msg);
                            let trimmed_err = err_text.trim();
                            if !trimmed_err.is_empty() {
                                out.last_error = Some(truncate_chars(trimmed_err, 240));
                            }
                        }
                    }
                    "user" => {
                        let text = extract_message_plain_text(msg);
                        if text.contains("<irc") || text.contains("<task-result") {
                            let (_, blocks) = extract_irc_and_task_results(&text);
                            out.irc_messages.extend(blocks);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if let (Some(start), Some(end)) = (out.started_ms, last_ts_ms)
        && end >= start
    {
        out.duration_ms = end - start;
    }

    (out, last_stop_reason)
}

/// Parses an OMP subagent `<worker_id>.jsonl` transcript into live tool/thinking/text activity.
pub fn parse_omp_subagent_jsonl_str(raw: &str) -> SubagentLiveActivity {
    parse_omp_subagent_jsonl_with_stop_reason(raw).0
}

fn read_omp_subagent_live_activity_in_dir(
    subagent_dir: &Path,
    worker_id: &str,
    last_jsonl_len: u64,
    last_md_len: u64,
    last_has_tombstone: bool,
) -> Option<(u64, u64, bool, SubagentLiveActivity)> {
    if worker_id.is_empty()
        || worker_id.contains('/')
        || worker_id.contains('\\')
        || worker_id.contains("..")
    {
        return None;
    }
    let worker_jsonl = subagent_dir.join(format!("{worker_id}.jsonl"));
    let worker_md = subagent_dir.join(format!("{worker_id}.md"));
    let worker_tombstone = subagent_dir.join(format!("{worker_id}.jsonl.tombstone"));

    let jsonl_len = fs::metadata(&worker_jsonl).ok().map(|m| m.len()).unwrap_or(0);
    let md_len = fs::metadata(&worker_md).ok().map(|m| m.len()).unwrap_or(0);
    let has_tombstone = worker_tombstone.exists();

    if jsonl_len == 0 && md_len == 0 && !has_tombstone {
        return None;
    }
    if jsonl_len == last_jsonl_len
        && md_len == last_md_len
        && has_tombstone == last_has_tombstone
    {
        return None;
    }

    let (mut activity, last_stop_reason) = if jsonl_len > 0
        && let Ok(raw) = fs::read_to_string(&worker_jsonl)
    {
        parse_omp_subagent_jsonl_with_stop_reason(&raw)
    } else {
        (SubagentLiveActivity::default(), None)
    };

    for msg in &mut activity.irc_messages {
        if msg.from.is_empty() {
            msg.from = worker_id.to_string();
        }
    }

    if has_tombstone {
        activity.finished_status = Some(AgentToolStatus::Failed);
        activity.finish_reason = Some("Cancelled".to_string());
        activity.current_tool = None;
        activity.current_tool_args = None;
    } else {
        let md_content = if md_len > 0 {
            fs::read_to_string(&worker_md)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        if let Some(md) = md_content
            && (activity.finished_status.is_some()
                || (last_stop_reason.as_deref() == Some("stop")
                    && activity.current_tool.is_none()))
        {
            if activity.finished_status != Some(AgentToolStatus::Failed) {
                activity.finished_status = Some(AgentToolStatus::Completed);
                if activity.finish_reason.is_none() {
                    activity.finish_reason = Some("Done".to_string());
                }
            }
            activity.final_output = Some(md);
            activity.current_tool = None;
            activity.current_tool_args = None;
        } else if activity.finished_status == Some(AgentToolStatus::Completed)
            && activity.final_output.is_none()
        {
            activity.final_output = activity.latest_text.clone();
        }
    }

    Some((jsonl_len, md_len, has_tombstone, activity))
}

/// Reads `<parent_session_stem>/<worker_id>.jsonl`, `<worker_id>.md`, and
/// `<worker_id>.jsonl.tombstone`, returning `None` only when all three match cached values.
pub fn read_omp_subagent_live_activity(
    session_id: &str,
    worker_id: &str,
    last_jsonl_len: u64,
    last_md_len: u64,
    last_has_tombstone: bool,
) -> Option<(u64, u64, bool, SubagentLiveActivity)> {
    let parent = find_omp_session_jsonl(session_id)?;
    let stem = parent.file_stem()?.to_str()?;
    let subagent_dir = parent.parent()?.join(stem);
    read_omp_subagent_live_activity_in_dir(
        &subagent_dir,
        worker_id,
        last_jsonl_len,
        last_md_len,
        last_has_tombstone,
    )
}

fn read_new_complete_lines(path: &Path, cursor: &mut u64) -> Option<String> {
    let file_len = fs::metadata(path).ok()?.len();
    if file_len < *cursor {
        *cursor = 0;
    }
    if file_len <= *cursor {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(*cursor)).ok()?;
    let to_read = usize::try_from(file_len - *cursor).ok()?;
    let mut buf = vec![0u8; to_read];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    let last_nl = buf.iter().rposition(|&b| b == b'\n')?;
    let complete_len = last_nl + 1;
    *cursor += complete_len as u64;
    Some(String::from_utf8_lossy(&buf[..complete_len]).into_owned())
}

/// Parses OMP parent session JSONL lines for background subagent completions and IRC results
/// (`job_result_data`, `async-result`, and `wait`/`write` toolResult job snapshots).
pub fn parse_omp_parent_jsonl_subagent_updates(
    chunk: &str,
) -> (Vec<AgentSubagentWorker>, Vec<ParsedIrcBlock>) {
    let mut workers = Vec::new();
    let mut blocks = Vec::new();

    for line in chunk.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let entry_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
        match entry_type {
            "custom" => {
                if obj.get("customType").and_then(Value::as_str) == Some("job_result_data")
                    && let Some(data) = obj.get("data")
                    && data
                        .get("toolName")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.eq_ignore_ascii_case("task"))
                    && let Some(details) = data.get("details")
                {
                    let details_wrapper = json!({ "details": details });
                    workers.extend(extract_subagent_workers(
                        "",
                        &Value::Null,
                        Some(&details_wrapper),
                    ));
                }
            }
            "custom_message" => {
                if obj.get("customType").and_then(Value::as_str) == Some("async-result") {
                    let text = extract_message_plain_text(&obj);
                    if text.contains("<task-result") || text.contains("<irc") {
                        let (_, parsed) = extract_irc_and_task_results(&text);
                        blocks.extend(parsed);
                    }
                }
            }
            "message" => {
                let Some(msg) = obj.get("message") else {
                    continue;
                };
                if msg.get("role").and_then(Value::as_str) != Some("toolResult") {
                    continue;
                }
                let tool_name = msg.get("toolName").and_then(Value::as_str).unwrap_or("");
                if tool_name.eq_ignore_ascii_case("wait") || tool_name.eq_ignore_ascii_case("write")
                {
                    for ptr in ["/details/meta/jobs", "/details/proc/meta/jobs"] {
                        if let Some(jobs) = msg.pointer(ptr).and_then(Value::as_array) {
                            workers.extend(extract_subagent_workers_from_jobs_array(jobs));
                        }
                    }
                    let text = extract_message_plain_text(msg);
                    if text.contains("<task-result") || text.contains("<irc") {
                        let (_, parsed) = extract_irc_and_task_results(&text);
                        blocks.extend(parsed);
                    }
                }
            }
            _ => {}
        }
    }

    (workers, blocks)
}

fn apply_subagent_live_activity(
    st: &mut AgentTranscriptState,
    worker_id: &str,
    activity: SubagentLiveActivity,
) -> bool {
    let mut changed = false;
    let mut synthesized_result: Option<ParsedIrcBlock> = None;

    if let Some(w) = st.subagents.iter_mut().find(|w| w.id == worker_id) {
        if activity.tool_count > w.tool_count {
            w.tool_count = activity.tool_count;
            changed = true;
        }
        if !activity.recent_tools.is_empty() && w.recent_tools != activity.recent_tools {
            w.recent_tools = activity.recent_tools;
            changed = true;
        }
        if w.status == AgentToolStatus::Running
            && activity.finished_status.is_none()
            && (w.current_tool != activity.current_tool
                || w.current_tool_args != activity.current_tool_args)
        {
            w.current_tool = activity.current_tool;
            w.current_tool_args = activity.current_tool_args;
            changed = true;
        }
        if let Some(intent) = activity.last_intent
            && w.last_intent.as_deref() != Some(intent.as_str())
        {
            w.last_intent = Some(intent);
            changed = true;
        }
        if activity.duration_ms > w.duration_ms {
            w.duration_ms = activity.duration_ms;
            changed = true;
        }
        if w.final_output.is_none()
            && let Some(fin_out) = &activity.final_output
            && !fin_out.is_empty()
        {
            w.final_output = Some(fin_out.clone());
            changed = true;
        }
        if w.final_output.is_none()
            && let Some(text) = &activity.latest_text
            && !text.is_empty()
        {
            let preview_lines: Vec<String> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .map(str::to_string)
                .collect();
            if !preview_lines.is_empty() && w.recent_output != preview_lines {
                w.recent_output = preview_lines;
                changed = true;
            }
        }

        if let Some(fin_status) = activity.finished_status
            && w.status == AgentToolStatus::Running
        {
            w.status = fin_status;
            w.current_tool = None;
            w.current_tool_args = None;
            if fin_status == AgentToolStatus::Completed {
                w.completion_percent = Some(100);
                w.stage = Some("Done".to_string());
            } else {
                let r = activity.finish_reason.as_deref().unwrap_or("");
                let r_lower = r.to_ascii_lowercase();
                w.stage = if r_lower.contains("cancel") || r_lower.contains("abort") {
                    Some("Cancelled".to_string())
                } else if !r.is_empty() {
                    Some(r.to_string())
                } else {
                    Some("Failed".to_string())
                };
            }
            if w.final_output.is_none() {
                w.final_output = activity
                    .final_output
                    .clone()
                    .or_else(|| activity.latest_text.clone());
            }
            if fin_status == AgentToolStatus::Failed && w.error.is_none() {
                w.error = activity
                    .last_error
                    .clone()
                    .or_else(|| activity.finish_reason.clone())
                    .or_else(|| w.final_output.clone());
            }
            let status_str = if fin_status == AgentToolStatus::Completed {
                "completed"
            } else if w.stage.as_deref() == Some("Cancelled") {
                "cancelled"
            } else {
                "failed"
            };
            let body = w
                .final_output
                .clone()
                .or_else(|| w.error.clone())
                .unwrap_or_default();
            synthesized_result = Some(ParsedIrcBlock {
                from: w.id.clone(),
                to: "Main".to_string(),
                agent_role: (!w.agent_role.is_empty()).then(|| w.agent_role.clone()),
                body,
                status: Some(status_str.to_string()),
                is_task_result: true,
                model: w.resolved_model.clone(),
                duration_ms: (w.duration_ms > 0).then_some(w.duration_ms),
            });
            changed = true;
        }
    }

    if let Some(res_block) = synthesized_result {
        let expected_id = format!("irc-result-{worker_id}");
        let already_exists = st.items.iter().any(|it| {
            matches!(it, AgentTranscriptItem::Irc { id, .. } if id == &expected_id)
        });
        if !already_exists {
            st.apply_parsed_irc_blocks(vec![res_block]);
        }
    }

    let child_irc: Vec<ParsedIrcBlock> = activity
        .irc_messages
        .into_iter()
        .filter(|b| {
            !b.from.is_empty()
                && !b.from.eq_ignore_ascii_case("parent")
                && !b.from.eq_ignore_ascii_case("main")
        })
        .collect();
    if !child_irc.is_empty() {
        st.apply_parsed_irc_blocks(child_irc);
    }

    changed
}

fn reconcile_omp_subagents_on_disk(st: &mut AgentTranscriptState) {
    let Some(sid) = st.session_id.clone() else {
        return;
    };
    let Some(parent_path) = find_omp_session_jsonl(&sid) else {
        return;
    };

    if let Ok(raw) = fs::read_to_string(&parent_path) {
        let (parent_workers, parent_irc_blocks) = parse_omp_parent_jsonl_subagent_updates(&raw);
        if !parent_workers.is_empty() {
            st.upsert_subagents(parent_workers);
        }
        if !parent_irc_blocks.is_empty() {
            st.apply_parsed_irc_blocks(parent_irc_blocks);
        }
    }

    let worker_ids: Vec<String> = st
        .subagents
        .iter()
        .filter(|w| w.status == AgentToolStatus::Running || w.tool_count == 0)
        .map(|w| w.id.clone())
        .collect();
    if worker_ids.is_empty() {
        return;
    }

    let Some(stem) = parent_path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    let Some(parent_dir) = parent_path.parent() else {
        return;
    };
    let subagent_dir = parent_dir.join(stem);

    let mut changed = false;
    for worker_id in worker_ids {
        if let Some((_, _, _, activity)) =
            read_omp_subagent_live_activity_in_dir(&subagent_dir, &worker_id, 0, 0, false)
            && apply_subagent_live_activity(st, &worker_id, activity)
        {
            changed = true;
        }
    }
    if changed {
        st.bump();
    }
}

fn parse_compact_duration_ms(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut total_ms = 0.0f64;
    let mut parsed_any = false;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let num_start = i;
        let mut saw_dot = false;
        while i < bytes.len()
            && (bytes[i].is_ascii_digit() || (!saw_dot && bytes[i] == b'.'))
        {
            if bytes[i] == b'.' {
                saw_dot = true;
            }
            i += 1;
        }
        if i == num_start {
            return None;
        }
        let val: f64 = s[num_start..i].parse().ok()?;
        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i == unit_start {
            return None;
        }
        let mult = match &s[unit_start..i].to_ascii_lowercase()[..] {
            "ms" => 1.0,
            "s" => 1_000.0,
            "m" => 60_000.0,
            "h" => 3_600_000.0,
            "d" => 86_400_000.0,
            _ => return None,
        };
        total_ms += val * mult;
        parsed_any = true;
    }

    if !parsed_any || !total_ms.is_finite() || total_ms < 0.0 {
        return None;
    }
    Some(total_ms.round() as u64)
}

fn parse_xml_attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let eq_pos = rest.find('=')?;
        let key = rest[..eq_pos].trim();
        let after_eq = rest[eq_pos + 1..].trim_start();
        let (val, remainder) = if let Some(quoted) = after_eq.strip_prefix('"') {
            let end = quoted.find('"')?;
            (&quoted[..end], &quoted[end + 1..])
        } else if let Some(quoted) = after_eq.strip_prefix('\'') {
            let end = quoted.find('\'')?;
            (&quoted[..end], &quoted[end + 1..])
        } else {
            let end = after_eq
                .find(|c: char| c.is_whitespace())
                .unwrap_or(after_eq.len());
            (&after_eq[..end], &after_eq[end..])
        };
        if key.eq_ignore_ascii_case(name) {
            let trimmed = val.trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
        rest = remainder;
    }
    None
}

fn extract_inner_xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let inner = body[start..end].trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

/// Extracts `<task-result ...>...</task-result>` and `<irc ...>...</irc>` blocks from a text
/// chunk, returning the stripped remaining text and all parsed IRC blocks in source order.
pub fn extract_irc_and_task_results(text: &str) -> (String, Vec<ParsedIrcBlock>) {
    if !text.contains("<task-result") && !text.contains("<irc") {
        return (text.to_string(), Vec::new());
    }

    let mut remaining = String::with_capacity(text.len());
    let mut blocks = Vec::new();
    let mut cursor = 0usize;

    while cursor < text.len() {
        let tail = &text[cursor..];
        let next_tr = tail.find("<task-result");
        let next_irc = tail.find("<irc");
        let (rel_start, tag_name) = match (next_tr, next_irc) {
            (Some(a), Some(b)) if a <= b => (a, "task-result"),
            (Some(_), Some(b)) => (b, "irc"),
            (Some(a), None) => (a, "task-result"),
            (None, Some(b)) => (b, "irc"),
            (None, None) => {
                remaining.push_str(tail);
                break;
            }
        };

        let abs_start = cursor + rel_start;
        let after_name = abs_start + 1 + tag_name.len();
        let valid_boundary = text[after_name..]
            .chars()
            .next()
            .is_some_and(|c| c == '>' || c.is_whitespace());
        if !valid_boundary {
            remaining.push_str(&text[cursor..after_name]);
            cursor = after_name;
            continue;
        }

        let Some(open_end_rel) = text[after_name..].find('>') else {
            // Incomplete opening tag (streaming chunk): preserve verbatim.
            remaining.push_str(&text[cursor..]);
            break;
        };
        let open_end = after_name + open_end_rel;
        let attrs = &text[after_name..open_end];
        let close_tag = format!("</{tag_name}>");
        let content_start = open_end + 1;
        let Some(close_rel) = text[content_start..].find(&close_tag) else {
            // Incomplete block (streaming chunk): preserve verbatim.
            remaining.push_str(&text[cursor..]);
            break;
        };
        let content_end = content_start + close_rel;
        let inner = &text[content_start..content_end];

        remaining.push_str(&text[cursor..abs_start]);
        if tag_name == "task-result" {
            let id = parse_xml_attr(attrs, "id")
                .or_else(|| parse_xml_attr(attrs, "from"))
                .or_else(|| parse_xml_attr(attrs, "agent"))
                .unwrap_or_else(|| "subagent".to_string());
            let agent_role = parse_xml_attr(attrs, "agent");
            let to = parse_xml_attr(attrs, "to").unwrap_or_else(|| "Main".to_string());
            let status = parse_xml_attr(attrs, "status");
            let model = parse_xml_attr(attrs, "model");
            let duration_ms = parse_xml_attr(attrs, "duration")
                .and_then(|d| parse_compact_duration_ms(&d));
            let body = extract_inner_xml_tag(inner, "output")
                .or_else(|| extract_inner_xml_tag(inner, "error"))
                .unwrap_or_else(|| inner.trim().to_string());
            blocks.push(ParsedIrcBlock {
                from: id,
                to,
                agent_role,
                body,
                status,
                is_task_result: true,
                model,
                duration_ms,
            });
        } else {
            let from = parse_xml_attr(attrs, "from")
                .or_else(|| parse_xml_attr(attrs, "id"))
                .or_else(|| parse_xml_attr(attrs, "sender"))
                .unwrap_or_else(|| "subagent".to_string());
            let to = parse_xml_attr(attrs, "to").unwrap_or_else(|| "Main".to_string());
            let status = parse_xml_attr(attrs, "status");
            let model = parse_xml_attr(attrs, "model");
            let duration_ms = parse_xml_attr(attrs, "duration")
                .and_then(|d| parse_compact_duration_ms(&d));
            blocks.push(ParsedIrcBlock {
                from,
                to,
                agent_role: parse_xml_attr(attrs, "agent"),
                body: inner.trim().to_string(),
                status,
                is_task_result: false,
                model,
                duration_ms,
            });
        }

        cursor = content_end + close_tag.len();
    }

    (remaining.trim().to_string(), blocks)
}

pub fn parse_omp_session_jsonl_usage(path: &Path) -> Option<AgentUsageMetrics> {
    let raw = fs::read_to_string(path).ok()?;
    Some(parse_omp_session_jsonl_usage_str(&raw))
}

pub fn parse_omp_session_jsonl_usage_str(raw: &str) -> AgentUsageMetrics {
    let mut out = AgentUsageMetrics::default();
    parse_omp_session_jsonl_usage_into(raw, &mut out);
    out
}

fn parse_omp_session_jsonl_usage_into(raw: &str, out: &mut AgentUsageMetrics) {
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Fast pre-filter skips huge user/toolResult lines without invoking serde_json.
        if !trimmed.contains("\"usage\"") && !trimmed.contains("\"compaction\"") {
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
            AgentTranscriptItem::Irc { body, .. } => {
                raw_conv_chars = raw_conv_chars.saturating_add(body.len() as u64);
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

fn extract_skill_name_and_prompt(raw: &str) -> Option<(String, String)> {
    if let Some(inv) = parse_skill_invocation_message(raw) {
        return Some((inv.name, inv.user_prompt.trim().to_string()));
    }
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('/') {
        let split_idx = rest
            .char_indices()
            .find_map(|(i, ch)| ch.is_whitespace().then_some(i))
            .unwrap_or(rest.len());
        let token = &rest[..split_idx];
        let name = token.strip_prefix("skill:").unwrap_or(token);
        if is_valid_skill_name(name) {
            let prompt = rest[split_idx..].trim().to_string();
            return Some((name.to_string(), prompt));
        }
    }
    None
}

/// Returns true when two user message payloads represent the same user prompt (either
/// verbatim after trimming, or both representing the same skill invocation + user prompt,
/// e.g. `/council review X` vs `/skill:council review X` vs an expanded OMP `skill-prompt`).
fn user_messages_represent_same_prompt(a: &str, b: &str) -> bool {
    let ta = a.trim();
    let tb = b.trim();
    if ta.is_empty() || tb.is_empty() {
        return false;
    }
    if ta == tb {
        return true;
    }
    if let (Some((na, pa)), Some((nb, pb))) = (
        extract_skill_name_and_prompt(ta),
        extract_skill_name_and_prompt(tb),
    ) {
        return na.eq_ignore_ascii_case(&nb) && pa == pb;
    }
    false
}

/// Returns true when an incoming live `user_message_chunk` during `Streaming` is echoing the
/// local `User` bubble TermEmu just pushed for the current turn.
fn is_live_user_echo(local_text: &str, incoming_delta: &str) -> bool {
    if user_messages_represent_same_prompt(local_text, incoming_delta) {
        return true;
    }
    let inc = incoming_delta.trim_start();
    if inc.is_empty() {
        return false;
    }
    // OMP expands `/skill:<name>` or `/<name>` into an `[IMPORTANT: User invoked the "<name>" skill...]`
    // or `<skill name="<name>">` custom_message chunk right after `session/prompt`.
    if let Some((local_skill_name, _)) = extract_skill_name_and_prompt(local_text) {
        if inc.starts_with("[IMPORTANT: User invoked the \"") || inc.starts_with("<skill ") {
            let lower_inc = inc.to_ascii_lowercase();
            let quoted_name = format!("\"{}\"", local_skill_name.to_ascii_lowercase());
            if lower_inc.contains(&quoted_name) {
                return true;
            }
        }
    }
    false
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
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), Vec::new());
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
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), Vec::new());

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

        // Final results[] update without progress[] must preserve prior tool_count & metadata.
        let task_done = json!({
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-task-1",
                "toolName": "task",
                "kind": "other",
                "status": "completed",
                "rawOutput": {
                    "details": {
                        "results": [{
                            "id": "audit-1",
                            "agent": "scout",
                            "exitCode": 0,
                            "output": "Audit complete and structured engineering report sent.",
                            "durationMs": 8500
                        }]
                    }
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &task_done, None);
        assert_eq!(st.subagents.len(), 1);
        assert_eq!(st.subagents[0].status, AgentToolStatus::Completed);
        assert_eq!(st.subagents[0].tool_count, 4);
        assert_eq!(st.subagents[0].duration_ms, 8500);
        assert_eq!(st.subagents[0].current_tool, None);
        assert_eq!(
            st.subagents[0].final_output.as_deref(),
            Some("Audit complete and structured engineering report sent.")
        );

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
        apply_acp_method(
            &mut st,
            "_omp/compaction/end",
            &json!({ "tokensBefore": 64000, "action": "compact" }),
            None,
        );
        assert!(matches!(
            st.items.last(),
            Some(AgentTranscriptItem::Compaction {
                tokens_before: Some(64000),
                tokens_after: None,
                error: None,
                ..
            })
        ));
        let post_usage = json!({
            "update": {
                "sessionUpdate": "usage_update",
                "size": 200000,
                "used": 14200
            }
        });
        apply_acp_method(&mut st, "session/update", &post_usage, None);
        assert!(matches!(
            st.items.last(),
            Some(AgentTranscriptItem::Compaction {
                tokens_before: Some(64000),
                tokens_after: Some(14200),
                error: None,
                ..
            })
        ));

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

        // Multi-edit line uses LCS on trimmed middle so shared interior stays unchanged
        let (old_m, new_m) = compute_word_diff("fn calc(a: i32, b: i32) -> i32", "fn calc(a: u32, b: u64) -> i32");
        assert!(old_m.iter().any(|s| !s.changed && s.text == ", b: "));
        assert!(old_m.iter().any(|s| s.changed && s.text == "i32"));
        assert!(new_m.iter().any(|s| s.changed && s.text == "u32"));
        assert!(new_m.iter().any(|s| s.changed && s.text == "u64"));
    }

    #[test]
    fn computes_word_level_diff_respects_max_bytes_blank_and_noise_cutoff() {
        // 1. Over 1000-byte cutoff bails immediately with unemphasized spans
        let long_a = format!("let x = \"{}\";", "a".repeat(EMPHASIS_MAX_BYTES));
        let long_b = format!("let x = \"{}\";", "b".repeat(EMPHASIS_MAX_BYTES));
        let (old_l, new_l) = compute_word_diff(&long_a, &long_b);
        assert!(old_l.iter().all(|s| !s.changed));
        assert!(new_l.iter().all(|s| !s.changed));
        assert_eq!(old_l.iter().map(|s| s.text.as_str()).collect::<String>(), long_a);
        assert_eq!(new_l.iter().map(|s| s.text.as_str()).collect::<String>(), long_b);

        // 2. Blank lines return unemphasized spans
        let (old_b, new_b) = compute_word_diff("   ", "let x = 1;");
        assert!(old_b.iter().all(|s| !s.changed));
        assert!(new_b.iter().all(|s| !s.changed));

        // 3. Noisy rewrite (< 1/3 preserved word bytes) suppresses word emphasis
        let (old_n, new_n) = compute_word_diff(
            "        return alpha_one(beta, gamma);",
            "        let delta = epsilon_two();",
        );
        assert!(old_n.iter().all(|s| !s.changed), "expected noisy rewrite suppressed: {old_n:?}");
        assert!(new_n.iter().all(|s| !s.changed), "expected noisy rewrite suppressed: {new_n:?}");

        // 4. Tiny inline edit on a long (<= 1000 B) line hits prefix/suffix fast path cleanly
        let pad = "a".repeat(400);
        let spaced_a = format!("{pad} old {pad}");
        let spaced_b = format!("{pad} new {pad}");
        assert!(spaced_a.len() <= EMPHASIS_MAX_BYTES);
        let (old_f, new_f) = compute_word_diff(&spaced_a, &spaced_b);
        assert_eq!(old_f.len(), 3);
        assert_eq!(new_f.len(), 3);
        assert!(old_f[1].changed && old_f[1].text == "old");
        assert!(new_f[1].changed && new_f[1].text == "new");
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
    fn parses_all_five_agent_shell_invocations_and_ignores_cli_utilities() {
        // OMP
        assert_eq!(
            parse_agent_shell_invocation("omp"),
            Some(AgentShellLaunch {
                agent: AgentKind::Omp,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("  omp --resume sess-42 "),
            Some(AgentShellLaunch {
                agent: AgentKind::Omp,
                initial_prompt: None,
                resume_session_id: Some("sess-42".into()),
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("omp \"explain this repo\""),
            Some(AgentShellLaunch {
                agent: AgentKind::Omp,
                initial_prompt: Some("explain this repo".into()),
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(parse_agent_shell_invocation("omp --help"), None);
        assert_eq!(parse_agent_shell_invocation("omp --mode acp"), None);
        assert_eq!(parse_agent_shell_invocation("omp agents unpack"), None);
        assert_eq!(parse_agent_shell_invocation("omp | cat"), None);
        assert_eq!(parse_agent_shell_invocation("which omp"), None);

        // Claude Code
        assert_eq!(
            parse_agent_shell_invocation("claude"),
            Some(AgentShellLaunch {
                agent: AgentKind::ClaudeCode,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("claude -c"),
            Some(AgentShellLaunch {
                agent: AgentKind::ClaudeCode,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: true,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("claude --resume abc-123 \"fix tests\""),
            Some(AgentShellLaunch {
                agent: AgentKind::ClaudeCode,
                initial_prompt: Some("fix tests".into()),
                resume_session_id: Some("abc-123".into()),
                continue_latest: false,
            })
        );
        assert_eq!(parse_agent_shell_invocation("claude -p 'hello'"), None);
        assert_eq!(parse_agent_shell_invocation("claude mcp list"), None);
        assert_eq!(parse_agent_shell_invocation("claude doctor"), None);

        // Antigravity (`agy` and `antigravity`)
        assert_eq!(
            parse_agent_shell_invocation("agy"),
            Some(AgentShellLaunch {
                agent: AgentKind::Antigravity,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("antigravity --conversation conv-7"),
            Some(AgentShellLaunch {
                agent: AgentKind::Antigravity,
                initial_prompt: None,
                resume_session_id: Some("conv-7".into()),
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("agy -i 'audit auth'"),
            Some(AgentShellLaunch {
                agent: AgentKind::Antigravity,
                initial_prompt: Some("audit auth".into()),
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(parse_agent_shell_invocation("agy acp"), None);
        assert_eq!(parse_agent_shell_invocation("agy models"), None);
        assert_eq!(parse_agent_shell_invocation("agy --version"), None);

        // Codex
        assert_eq!(
            parse_agent_shell_invocation("codex"),
            Some(AgentShellLaunch {
                agent: AgentKind::Codex,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("codex resume thread-99"),
            Some(AgentShellLaunch {
                agent: AgentKind::Codex,
                initial_prompt: None,
                resume_session_id: Some("thread-99".into()),
                continue_latest: false,
            })
        );
        assert_eq!(parse_agent_shell_invocation("codex exec 'ls'"), None);
        assert_eq!(parse_agent_shell_invocation("codex app-server"), None);
        assert_eq!(parse_agent_shell_invocation("codex -c model=o3"), None);

        // Pi
        assert_eq!(
            parse_agent_shell_invocation("pi"),
            Some(AgentShellLaunch {
                agent: AgentKind::Pi,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: false,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("pi --continue"),
            Some(AgentShellLaunch {
                agent: AgentKind::Pi,
                initial_prompt: None,
                resume_session_id: None,
                continue_latest: true,
            })
        );
        assert_eq!(
            parse_agent_shell_invocation("pi --session /tmp/s.jsonl \"refactor\""),
            Some(AgentShellLaunch {
                agent: AgentKind::Pi,
                initial_prompt: Some("refactor".into()),
                resume_session_id: Some("/tmp/s.jsonl".into()),
                continue_latest: false,
            })
        );
        assert_eq!(parse_agent_shell_invocation("pi --mode rpc"), None);
        assert_eq!(parse_agent_shell_invocation("pi install pkg"), None);
        assert_eq!(parse_agent_shell_invocation("pi --list-models"), None);
    }

    #[test]
    fn builds_cli_handoff_commands_for_all_five_agents() {
        assert_eq!(
            build_agent_cli_command(AgentKind::Omp, None, Some("s-omp")),
            "omp --resume s-omp"
        );
        assert_eq!(
            build_agent_cli_command(AgentKind::ClaudeCode, None, Some("s-claude")),
            "claude --resume s-claude"
        );
        assert_eq!(
            build_agent_cli_command(AgentKind::Antigravity, None, Some("s-agy")),
            "agy --resume s-agy"
        );
        assert_eq!(
            build_agent_cli_command(AgentKind::Codex, None, Some("thr-1")),
            "codex resume thr-1"
        );
        assert_eq!(
            build_agent_cli_command(AgentKind::Pi, None, Some("s-pi")),
            "pi --session s-pi"
        );
    }

    #[test]
    fn decodes_claude_codex_and_pi_protocol_streams_into_unified_transcript() {
        // 1. Claude Code stream-json
        let mut st_claude = AgentTranscriptState::new(
            AgentKind::ClaudeCode,
            PathBuf::from("/tmp/repo"),
            Vec::new(),
        );
        let mut s_txt = false;
        let mut s_thk = false;
        let mut cur_msg = None;
        let mut controls = HashMap::new();
        let mut efforts = HashMap::new();

        apply_claude_stream_json_line(
            &mut st_claude,
            r#"{"type":"system","subtype":"init","session_id":"cl-1","claude_code_version":"2.1.0","model":"claude-sonnet-4-6","permissionMode":"acceptEdits","slash_commands":["compact","review"]}"#,
            &mut s_txt,
            &mut s_thk,
            &mut cur_msg,
            &mut controls,
            &mut efforts,
            None,
        );
        assert_eq!(st_claude.session_id.as_deref(), Some("cl-1"));
        assert_eq!(st_claude.agent_version.as_deref(), Some("2.1.0"));
        assert_eq!(st_claude.usage.context_window, 200_000);
        assert_eq!(st_claude.slash_commands.len(), 2);

        apply_claude_stream_json_line(
            &mut st_claude,
            r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"tu-1","name":"Edit","input":{"file_path":"src/lib.rs","old_string":"old()","new_string":"new()"}}]}}"#,
            &mut s_txt,
            &mut s_thk,
            &mut cur_msg,
            &mut controls,
            &mut efforts,
            None,
        );
        let has_edit_diff = st_claude.items.iter().any(|it| match it {
            AgentTranscriptItem::Tool(tc) => {
                tc.category == AgentToolCategory::Edit
                    && tc.diff.as_ref().is_some_and(|d| d.old_text == "old()" && d.new_text == "new()")
            }
            _ => false,
        });
        assert!(has_edit_diff);

        apply_claude_stream_json_line(
            &mut st_claude,
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo test"}}}"#,
            &mut s_txt,
            &mut s_thk,
            &mut cur_msg,
            &mut controls,
            &mut efforts,
            None,
        );
        assert_eq!(st_claude.status, AgentRunStatus::WaitingApproval);
        assert_eq!(controls.len(), 1);

        // 2. Codex app-server notifications
        let mut st_codex = AgentTranscriptState::new(
            AgentKind::Codex,
            PathBuf::from("/tmp/repo"),
            Vec::new(),
        );
        let mut turn_id = None;
        let mut streamed_ids = HashSet::new();
        let mut codex_reqs = HashMap::new();
        apply_codex_notification(
            &mut st_codex,
            "turn/started",
            &json!({ "turn": { "id": "turn-1" } }),
            None,
            &mut turn_id,
            &mut streamed_ids,
            &mut codex_reqs,
        );
        assert_eq!(turn_id.as_deref(), Some("turn-1"));
        apply_codex_notification(
            &mut st_codex,
            "item/completed",
            &json!({
                "item": {
                    "type": "fileChange",
                    "id": "fc-1",
                    "status": "completed",
                    "changes": [{
                        "path": "src/main.rs",
                        "diff": "@@ -1 +1 @@\n-fn a() {}\n+fn b() {}\n"
                    }]
                }
            }),
            None,
            &mut turn_id,
            &mut streamed_ids,
            &mut codex_reqs,
        );
        let has_codex_diff = st_codex.items.iter().any(|it| match it {
            AgentTranscriptItem::Tool(tc) => {
                tc.diff
                    .as_ref()
                    .is_some_and(|d| d.path == "src/main.rs" && d.old_text == "fn a() {}" && d.new_text == "fn b() {}")
            }
            _ => false,
        });
        assert!(has_codex_diff);
        let finished = apply_codex_notification(
            &mut st_codex,
            "turn/completed",
            &json!({ "turn": { "id": "turn-1", "status": "completed" } }),
            None,
            &mut turn_id,
            &mut streamed_ids,
            &mut codex_reqs,
        );
        assert!(finished);
        assert_eq!(st_codex.status, AgentRunStatus::Idle);

        // 3. Pi RPC stream
        let mut st_pi = AgentTranscriptState::new(
            AgentKind::Pi,
            PathBuf::from("/tmp/repo"),
            Vec::new(),
        );
        let mut pi_ui = HashMap::new();
        let eff = apply_pi_rpc_line(
            &mut st_pi,
            r#"{"id":"pi-init-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"pi-s1","thinkingLevel":"high","isStreaming":false,"model":{"provider":"anthropic","id":"claude-sonnet-4-6","name":"Claude Sonnet 4.6","contextWindow":200000}}}"#,
            &mut pi_ui,
        );
        assert!(eff.became_ready);
        assert_eq!(st_pi.session_id.as_deref(), Some("pi-s1"));
        assert_eq!(st_pi.usage.context_window, 200_000);
        assert_eq!(
            st_pi.config_option("model").map(|c| c.current_value.as_str()),
            Some("anthropic/claude-sonnet-4-6")
        );

        let settled = apply_pi_rpc_line(
            &mut st_pi,
            r#"{"type":"agent_settled","aborted":false}"#,
            &mut pi_ui,
        );
        assert!(settled.turn_settled);
        assert!(settled.request_stats);
        assert_eq!(st_pi.status, AgentRunStatus::Idle);
    }

    #[test]
    fn decodes_antigravity_acp_tools_diffs_and_mcp_capability_filtering() {
        let mut st = AgentTranscriptState::new(
            AgentKind::Antigravity,
            PathBuf::from("/tmp/repo"),
            Vec::new(),
        );
        let edit_call = json!({
            "sessionId": "agy-1",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "agy-tc-1",
                "toolName": "replace_file_content",
                "title": "Edit src/app.rs",
                "status": "completed",
                "rawInput": {
                    "TargetFile": "src/app.rs",
                    "TargetContent": "let x = 1;",
                    "ReplacementContent": "let x = 2;"
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &edit_call, None);
        let Some(AgentTranscriptItem::Tool(tc)) = st.items.last() else {
            panic!("expected tool item");
        };
        assert_eq!(tc.category, AgentToolCategory::Edit);
        assert_eq!(tc.diff.as_ref().map(|d| d.path.as_str()), Some("src/app.rs"));
        assert_eq!(tc.diff.as_ref().map(|d| d.old_text.as_str()), Some("let x = 1;"));
        assert_eq!(tc.diff.as_ref().map(|d| d.new_text.as_str()), Some("let x = 2;"));

        // Antigravity advertises HTTP MCP (no SSE) — verify filtered encoding drops SSE only.
        let servers = vec![
            McpServerEntry {
                name: "fs".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["fs-mcp".into()],
                },
                source: "test".into(),
                scope: McpConfigScope::Custom,
                enabled: true,
            },
            McpServerEntry {
                name: "remote-http".into(),
                transport: McpTransport::Http {
                    url: "https://example.com/mcp".into(),
                },
                source: "test".into(),
                scope: McpConfigScope::Custom,
                enabled: true,
            },
            McpServerEntry {
                name: "legacy-sse".into(),
                transport: McpTransport::Sse {
                    url: "https://example.com/sse".into(),
                },
                source: "test".into(),
                scope: McpConfigScope::Custom,
                enabled: true,
            },
        ];
        let encoded = encode_acp_mcp_servers_filtered(&servers, true, false);
        assert_eq!(encoded.len(), 2);
        assert_eq!(encoded[0]["name"], "fs");
        assert_eq!(encoded[1]["name"], "remote-http");

        // Alert titles use the active agent's display name, not hardcoded OMP.
        apply_acp_method(
            &mut st,
            "session/request_permission",
            &json!({
                "toolCall": { "toolName": "run_command", "title": "cargo check" },
                "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }]
            }),
            Some(&json!(9)),
        );
        assert_eq!(
            st.pending_alert.as_ref().map(|a| a.title.as_str()),
            Some("Antigravity needs approval")
        );
    }

    #[test]
    fn computes_stacked_context_breakdown_with_auto_compact_headroom() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());
        st.usage.context_window = 1_000_000;
        st.usage.context_tokens = 120_000;
        st.usage.cache_read_tokens = 40_000;
        st.usage.reasoning_tokens = 15_000;
        st.items.push(AgentTranscriptItem::User {
            id: "u1".into(),
            text: "Explain the architecture of this crate.".into(),
            images: Vec::new(),
            timestamp_ms: 1,
        });
        st.items.push(AgentTranscriptItem::Assistant {
            id: "a1".into(),
            text: "Here is a complete overview of the crate modules.".repeat(80),
            started_ms: None,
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
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());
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

    #[test]
    fn queues_promotes_removes_and_drains_messages_in_order() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());
        let id1 = st.enqueue_pending_message("first follow-up");
        let id2 = st.enqueue_pending_message("urgent double-enter");
        let id3 = st.enqueue_pending_message("second follow-up");
        assert_eq!(st.pending_queued_count(), 3);
        assert!(st.queued_messages.iter().all(|q| !q.is_steering));

        // Double-Enter targeting the just-queued item promotes only that item to steering.
        let promoted = st.promote_pending_message(Some(&id2));
        assert_eq!(promoted, Some((id2.clone(), "urgent double-enter".to_string())));
        assert_eq!(st.pending_queued_count(), 2);
        assert!(st.queued_messages.iter().any(|q| q.id == id2 && q.is_steering));

        // Both pending and already-sent steering items can be removed cleanly by ID.
        assert_eq!(
            st.remove_pending_message(&id2),
            Some("urgent double-enter".to_string())
        );
        assert_eq!(st.remove_pending_message(&id3), Some("second follow-up".to_string()));
        assert_eq!(st.pending_queued_count(), 1);

        // Turn completion clears consumed steering items and pops the oldest pending item FIFO.
        let next = st.take_next_queued_after_turn();
        assert_eq!(next.as_ref().map(|q| q.id.as_str()), Some(id1.as_str()));
        assert_eq!(next.as_ref().map(|q| q.text.as_str()), Some("first follow-up"));
        assert!(st.queued_messages.is_empty());
        assert_eq!(st.take_next_queued_after_turn(), None);
    }

    #[test]
    fn steering_message_can_be_taken_into_session_or_removed() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), Vec::new());
        let id1 = st.enqueue_pending_message("first steer");
        let id2 = st.enqueue_pending_message("second queued");
        assert!(st.promote_pending_message(Some(&id1)).is_some());
        assert!(st.queued_messages.iter().any(|q| q.id == id1 && q.is_steering));

        // Taking into session pops steering message first while preserving remaining queued items
        let taken = st.take_message_for_session(None).expect("takes steering item");
        assert_eq!(taken.id, id1);
        assert_eq!(st.queued_messages.len(), 1);
        assert_eq!(st.queued_messages[0].id, id2);

        // Removing any item by id also works cleanly
        assert_eq!(st.remove_pending_message(&id2).as_deref(), Some("second queued"));
        assert!(st.queued_messages.is_empty());
    }

    #[test]
    fn recognizes_plan_paths_and_builds_omp_style_filenames() {
        assert!(is_plan_file_path("local://PLAN.md"));
        assert!(is_plan_file_path("local://AUTH_PLAN.md"));
        assert!(is_plan_file_path("/tmp/repo/.omp/plans/refactor.md"));
        assert!(is_plan_file_path("docs/plans/migration.md"));
        assert!(is_plan_file_path("PLAN.md"));
        assert!(is_plan_file_path("feature_plan.md"));
        assert!(!is_plan_file_path("README.md"));
        assert!(!is_plan_file_path("local://notes.txt"));
        assert!(!is_plan_file_path("src/planner.rs"));

        assert_eq!(plan_filename_for_title("Refactor Auth"), "REFACTOR_AUTH_PLAN.md");
        assert_eq!(plan_filename_for_title("Plan"), "PLAN.md");
        assert_eq!(plan_filename_for_title("Release Plan"), "RELEASE_PLAN.md");
        assert_eq!(plan_filename_for_title("   "), "PLAN.md");

        assert_eq!(resolve_plan_disk_path(Path::new("/repo"), "local://PLAN.md"), None);
        assert_eq!(
            resolve_plan_disk_path(Path::new("/repo"), "docs/PLAN.md"),
            Some(PathBuf::from("/repo/docs/PLAN.md"))
        );
    }

    #[test]
    fn captures_full_plan_draft_edits_and_backfills_result_path() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());

        // 1. Agent writes `local://PLAN.md` (>12 lines) in plan mode.
        let full_plan = (1..=16)
            .map(|i| {
                if i == 1 {
                    "# Interactive Plan Mode".to_string()
                } else {
                    format!("- Step {i}: wire component")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let write_tc = json!({
            "sessionId": "s-plan",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-w1",
                "toolName": "write",
                "title": "Write local://PLAN.md",
                "status": "completed",
                "rawInput": {
                    "path": "local://PLAN.md",
                    "content": full_plan
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &write_tc, None);
        assert_eq!(st.plan_draft.plan_path.as_deref(), Some("local://PLAN.md"));
        assert_eq!(st.plan_draft.title.as_deref(), Some("Interactive Plan Mode"));

        // 2. Agent refines a line using partial `old_text` / `new_text` edit.
        let edit_tc = json!({
            "sessionId": "s-plan",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-e1",
                "toolName": "edit",
                "title": "Edit local://PLAN.md",
                "status": "completed",
                "rawInput": {
                    "path": "local://PLAN.md",
                    "old_text": "Step 2: wire component",
                    "new_text": "Step 2: add AgentPlanReviewMeta"
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &edit_tc, None);
        assert!(
            st.plan_draft
                .content
                .as_deref()
                .is_some_and(|c| c.contains("AgentPlanReviewMeta"))
        );

        // 3. ACP sends truncated 12-line `elicitation/create`. TermEmu promotes full draft!
        let elicit = json!({
            "message": "Approve plan \"Interactive Plan Mode\" and start implementation?\n\n# Interactive Plan Mode\n- Step 2\n…",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "value": {
                        "type": "string",
                        "enum": ["Approve and execute", "Refine plan"]
                    }
                },
                "required": ["value"]
            }
        });
        apply_acp_method(&mut st, "elicitation/create", &elicit, Some(&json!(42)));
        assert_eq!(st.status, AgentRunStatus::WaitingApproval);
        assert_eq!(
            st.pending_alert.as_ref().map(|a| a.title.as_str()),
            Some("OMP proposed a plan")
        );
        let Some(AgentTranscriptItem::Elicitation(el)) = st.items.last() else {
            panic!("expected elicitation item");
        };
        let meta = el.plan_review.as_ref().expect("expected plan_review meta");
        assert_eq!(meta.title, "Interactive Plan Mode");
        assert_eq!(meta.plan_path.as_deref(), Some("local://PLAN.md"));
        assert!(!meta.is_truncated_preview);
        assert!(meta.content.contains("Step 16: wire component"));
        assert!(meta.content.contains("AgentPlanReviewMeta"));
        assert_eq!(meta.approve_option, "Approve and execute");
        assert_eq!(meta.refine_option, "Refine plan");

        // 4. After elicitation resolves, `exit_plan_mode` details backfill the real disk path.
        let exit_tc = json!({
            "sessionId": "s-plan",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-exit",
                "toolName": "exit_plan_mode",
                "status": "completed",
                "rawOutput": {
                    "details": {
                        "planFilePath": "/tmp/demo/.omp/plans/INTERACTIVE_PLAN_MODE_PLAN.md",
                        "title": "Interactive Plan Mode",
                        "planExists": true
                    }
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &exit_tc, None);
        let el_after = st
            .items
            .iter()
            .rev()
            .find_map(|item| match item {
                AgentTranscriptItem::Elicitation(el) => Some(el),
                _ => None,
            })
            .expect("expected elicitation item");
        assert_eq!(
            el_after.plan_review.as_ref().and_then(|m| m.plan_path.as_deref()),
            Some("/tmp/demo/.omp/plans/INTERACTIVE_PLAN_MODE_PLAN.md")
        );
    }

    #[test]
    fn falls_back_to_truncated_preview_and_leaves_regular_elicitations_plain() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());

        let plan_elicit = json!({
            "message": "Approve plan \"Ship It\" and start implementation?\n\n# Ship It\n- One\n…",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "value": {
                        "type": "string",
                        "oneOf": [
                            { "const": "Approve and execute", "title": "Approve and execute" },
                            { "const": "Refine plan", "title": "Refine plan" }
                        ]
                    }
                },
                "required": ["value"]
            }
        });
        apply_acp_method(&mut st, "elicitation/create", &plan_elicit, Some(&json!(7)));
        let Some(AgentTranscriptItem::Elicitation(el)) = st.items.last() else {
            panic!("expected plan elicitation");
        };
        let meta = el.plan_review.as_ref().expect("expected plan_review meta");
        assert!(meta.is_truncated_preview);
        assert_eq!(meta.content, "# Ship It\n- One");

        let plain_elicit = json!({
            "message": "Pick a format",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "fmt": { "type": "string", "enum": ["JSON", "TOML"] }
                }
            }
        });
        apply_acp_method(&mut st, "elicitation/create", &plain_elicit, Some(&json!(8)));
        let Some(AgentTranscriptItem::Elicitation(plain)) = st.items.last() else {
            panic!("expected plain elicitation");
        };
        assert!(plain.plan_review.is_none());
    }

    #[test]
    fn saves_plan_markdown_with_collision_suffix_and_custom_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p1 = save_plan_markdown(dir.path(), "Cache Layer", "# Cache Layer\n- Add LRU", None)
            .expect("save first plan");
        assert_eq!(
            p1,
            dir.path().join(".omp/plans/CACHE_LAYER_PLAN.md")
        );
        assert_eq!(
            std::fs::read_to_string(&p1).expect("read p1"),
            "# Cache Layer\n- Add LRU\n"
        );

        let p2 = save_plan_markdown(dir.path(), "Cache Layer", "# Cache Layer v2", None)
            .expect("save colliding plan");
        assert_eq!(
            p2,
            dir.path().join(".omp/plans/CACHE_LAYER_PLAN-1.md")
        );

        let custom = save_plan_markdown(
            dir.path(),
            "Cache Layer",
            "# Custom",
            Some("docs/custom-plan.md"),
        )
        .expect("save custom path");
        assert_eq!(custom, dir.path().join("docs/custom-plan.md"));
        assert!(
            save_plan_markdown(dir.path(), "Cache Layer", "# Bad", Some("local://PLAN.md"))
                .is_err()
        );
    }

    #[test]
    fn encodes_decodes_base64_and_builds_acp_image_prompt_blocks() {
        let png_bytes: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
        ];
        let b64 = encode_base64(&png_bytes);
        assert_eq!(decode_base64_bytes(&b64), Some(png_bytes.clone()));
        assert_eq!(detect_image_mime_type(&png_bytes, None), Some("image/png"));

        let att = image_attachment_from_bytes("shot.png".into(), None, png_bytes.clone())
            .expect("valid png attachment");
        assert_eq!(att.mime_type, "image/png");
        assert_eq!(att.data_base64, b64);

        // Text + image
        let blocks = build_acp_prompt_blocks("What is in this screenshot?", &[att.clone()]);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0], json!({ "type": "text", "text": "What is in this screenshot?" }));
        assert_eq!(
            blocks[1],
            json!({ "type": "image", "data": b64, "mimeType": "image/png" })
        );

        // Image-only prompt (empty text)
        let img_only = build_acp_prompt_blocks("   ", &[att.clone()]);
        assert_eq!(img_only.len(), 1);
        assert_eq!(img_only[0]["type"], "image");

        // Replay user_message_chunk with image content
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), Vec::new());
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "sessionId": "s-img",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "Look at this" }
                }
            }),
            None,
        );
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "sessionId": "s-img",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "image", "data": att.data_base64, "mimeType": "image/png" }
                }
            }),
            None,
        );
        let Some(AgentTranscriptItem::User { text, images, .. }) = st.items.last() else {
            panic!("expected replayed user message");
        };
        assert_eq!(text, "Look at this");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].bytes, png_bytes);
        assert_eq!(images[0].mime_type, "image/png");
    }

    #[test]
    fn loads_image_attachment_from_disk_and_rejects_non_images() {
        let dir = tempfile::tempdir().expect("tempdir");
        let png_path = dir.path().join("screen.png");
        let png_bytes: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
        ];
        std::fs::write(&png_path, &png_bytes).expect("write png");
        let att = load_image_attachment_from_path(&png_path).expect("load png");
        assert_eq!(att.name, "screen.png");
        assert_eq!(att.mime_type, "image/png");
        assert_eq!(att.bytes, png_bytes);

        let txt_path = dir.path().join("notes.txt");
        std::fs::write(&txt_path, b"hello world").expect("write txt");
        assert!(load_image_attachment_from_path(&txt_path).is_err());
    }

    #[test]
    fn extracts_eval_python_language_and_title_metadata() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        let call = json!({
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "eval-1",
                "toolName": "eval",
                "title": "eval",
                "status": "running",
                "rawInput": {
                    "language": "py",
                    "title": "Compute crate LOC",
                    "code": "import os\nprint('ok')"
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &call, None);
        let Some(AgentTranscriptItem::Tool(tc)) = st.items.last() else {
            panic!("expected tool item");
        };
        assert_eq!(tc.category, AgentToolCategory::Shell);
        assert_eq!(tc.language.as_deref(), Some("python"));
        assert_eq!(tc.intent.as_deref(), Some("Compute crate LOC"));
    }

    #[test]
    fn cli_command_restricts_mcp_discovery_to_enabled_servers() {
        assert_eq!(
            build_omp_cli_command_with_mcp(None, None, Some(&[])),
            "omp --only-mcp __none__"
        );
        assert_eq!(
            build_omp_cli_command_with_mcp(
                None,
                Some("sid-1"),
                Some(&["github".to_string(), "linear".to_string()])
            ),
            "omp --only-mcp 'github,linear' --resume sid-1"
        );
    }

    #[test]
    fn summarize_and_list_omp_sessions_filters_and_cleans_previews() {
        let dir = tempfile::tempdir().expect("tempdir");
        let proj_a = dir.path().join("proj-a");
        let proj_b = dir.path().join("proj-b");
        fs::create_dir_all(&proj_a).expect("mkdir proj-a");
        fs::create_dir_all(&proj_b).expect("mkdir proj-b");

        let ws_a = dir.path().join("ws-a");
        let ws_b = dir.path().join("ws-b");
        fs::create_dir_all(&ws_a).expect("mkdir ws-a");
        fs::create_dir_all(&ws_b).expect("mkdir ws-b");

        let p_empty = proj_a.join("2026-01-01_empty123.jsonl");
        fs::write(
            &p_empty,
            format!(
                "{{\"type\":\"session\",\"id\":\"empty123\",\"cwd\":\"{}\",\"timestamp\":\"2026-01-01T01:00:00Z\"}}\n",
                ws_a.display()
            ),
        )
        .expect("write empty");

        let p_old = proj_a.join("2026-01-02_old123.jsonl");
        let huge_tool = "x".repeat(120_000);
        fs::write(
            &p_old,
            format!(
                "{{\"type\":\"session\",\"id\":\"old123\",\"cwd\":\"{}\",\"timestamp\":\"2026-01-02T01:00:00Z\"}}\n\
                 {{\"type\":\"message\",\"timestamp\":\"2026-01-02T01:01:00Z\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"<system-reminder>ignore me</system-reminder>\\nFix split pane popover\"}}]}}}}\n\
                 {{\"type\":\"message\",\"timestamp\":\"2026-01-02T01:02:00Z\",\"message\":{{\"role\":\"toolResult\",\"content\":\"{huge_tool}\"}}}}\n\
                 {{\"type\":\"message\",\"timestamp\":\"2026-01-02T01:03:00Z\",\"message\":{{\"role\":\"assistant\",\"model\":\"anthropic/claude-sonnet-4\",\"content\":\"Done\"}}}}\n",
                ws_a.display()
            ),
        )
        .expect("write old");

        let p_new = proj_b.join("2026-01-03_new456.jsonl");
        fs::write(
            &p_new,
            format!(
                "{{\"type\":\"session\",\"id\":\"new456\",\"cwd\":\"{}\",\"timestamp\":\"2026-01-03T01:00:00Z\"}}\n\
                 {{\"type\":\"session_info\",\"title\":\"\u{F0123} Add History Drawer\",\"timestamp\":\"2026-01-03T02:00:00Z\"}}\n\
                 {{\"type\":\"message\",\"timestamp\":\"2026-01-03T01:05:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"hello\"}}}}\n",
                ws_b.display()
            ),
        )
        .expect("write new");

        let summary_old = summarize_omp_session_jsonl(&p_old).expect("old summary");
        assert_eq!(summary_old.session_id, "old123");
        assert_eq!(summary_old.user_turns, 1);
        assert_eq!(summary_old.message_count, 3);
        assert_eq!(summary_old.model.as_deref(), Some("anthropic/claude-sonnet-4"));
        assert_eq!(summary_old.display_title(), "Fix split pane popover");
        assert_eq!(summary_old.workspace_label(), "ws-a");
        assert!(summary_old.matches_workspace(&ws_a));
        assert!(!summary_old.matches_workspace(&ws_b));

        let summary_new = summarize_omp_session_jsonl(&p_new).expect("new summary");
        assert_eq!(summary_new.display_title(), "Add History Drawer");

        // Empty ghost session excluded by default, newest-first order
        let all = list_omp_sessions_in_dir(dir.path(), None, false, 10);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].session_id, "new456");
        assert_eq!(all[1].session_id, "old123");

        // include_empty includes the ghost session
        let with_empty = list_omp_sessions_in_dir(dir.path(), None, true, 10);
        assert_eq!(with_empty.len(), 3);

        // workspace filter restricts to ws-a
        let only_a = list_omp_sessions_in_dir(dir.path(), Some(&ws_a), false, 10);
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a[0].session_id, "old123");
    }

    #[test]
    fn append_user_replay_separates_message_ids_and_derives_title() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), vec![]);
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "sessionId": "s-replay",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "messageId": "m-1",
                    "content": { "type": "text", "text": "<system-reminder>sys</system-reminder> First " }
                }
            }),
            None,
        );
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "sessionId": "s-replay",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "messageId": "m-1",
                    "content": { "type": "text", "text": "turn" }
                }
            }),
            None,
        );
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "sessionId": "s-replay",
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "messageId": "m-2",
                    "content": { "type": "text", "text": "Second turn" }
                }
            }),
            None,
        );
        assert_eq!(st.items.len(), 2);
        match (&st.items[0], &st.items[1]) {
            (
                AgentTranscriptItem::User { id: id1, text: t1, .. },
                AgentTranscriptItem::User { id: id2, text: t2, .. },
            ) => {
                assert_eq!(id1, "m-1");
                assert_eq!(t1, "<system-reminder>sys</system-reminder> First turn");
                assert_eq!(id2, "m-2");
                assert_eq!(t2, "Second turn");
            }
            _ => panic!("expected two distinct user items"),
        }
        assert_eq!(st.session_title.as_deref(), Some("First"));
    }

    #[test]
    fn failed_session_load_pushes_error_notice() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp/demo"), vec![]);
        st.session_id = Some("missing-sid".into());
        st.session_title = Some("Old title".into());
        handle_session_load_error(&mut st, "session not found");
        assert!(st.session_id.is_none());
        assert!(st.session_title.is_none());
        match st.items.last() {
            Some(AgentTranscriptItem::Notice { text, is_error, .. }) => {
                assert!(*is_error);
                assert!(text.contains("session not found"));
            }
            _ => panic!("expected error notice"),
        }
    }

    #[test]
    fn parse_omp_subagent_jsonl_extracts_activity_and_clears_current_tool() {
        let jsonl = [
            json!({
                "type": "session",
                "timestamp": "2026-12-27T10:00:00.000Z"
            }),
            json!({
                "type": "message",
                "timestamp": "2026-12-27T10:00:02.500Z",
                "message": {
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "**Inspecting agent parser**\nChecking ACP handlers" },
                        { "type": "toolCall", "name": "read", "arguments": { "path": "crates/term_core/src/agent.rs" } }
                    ]
                }
            }),
            json!({
                "type": "message",
                "timestamp": "2026-12-27T10:00:03.000Z",
                "message": {
                    "role": "toolResult",
                    "isError": false,
                    "content": [{ "type": "text", "text": "ok" }]
                }
            }),
            json!({
                "type": "message",
                "timestamp": "2026-12-27T10:00:05.250Z",
                "message": {
                    "role": "assistant",
                    "content": [
                        { "type": "toolCall", "name": "grep", "arguments": { "pattern": "AgentTranscriptItem" } },
                        { "type": "text", "text": "Found enum definition." }
                    ]
                }
            }),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");

        let activity = parse_omp_subagent_jsonl_str(&jsonl);
        assert_eq!(activity.tool_count, 2);
        assert_eq!(activity.recent_tools.len(), 2);
        assert_eq!(activity.recent_tools[0].tool, "read");
        assert_eq!(activity.recent_tools[0].args, "crates/term_core/src/agent.rs");
        assert_eq!(activity.recent_tools[1].tool, "grep");
        assert_eq!(activity.recent_tools[1].args, "AgentTranscriptItem");
        assert_eq!(activity.current_tool.as_deref(), Some("grep"));
        assert_eq!(
            activity.current_tool_args.as_deref(),
            Some("AgentTranscriptItem")
        );
        assert_eq!(
            activity.last_intent.as_deref(),
            Some("Inspecting agent parser")
        );
        assert_eq!(
            activity.latest_text.as_deref(),
            Some("Found enum definition.")
        );
        assert_eq!(activity.duration_ms, 5250);

        // Trailing toolResult clears current_tool / current_tool_args and records isError.
        let with_result = format!(
            "{jsonl}\n{}",
            json!({
                "type": "message",
                "timestamp": "2026-12-27T10:00:06.000Z",
                "message": {
                    "role": "toolResult",
                    "isError": true,
                    "content": [{ "type": "text", "text": "permission denied" }]
                }
            })
        );
        let after = parse_omp_subagent_jsonl_str(&with_result);
        assert_eq!(after.tool_count, 2);
        assert_eq!(after.current_tool, None);
        assert_eq!(after.current_tool_args, None);
        assert!(after.has_error);
        assert_eq!(after.last_error.as_deref(), Some("permission denied"));
        assert_eq!(after.duration_ms, 6000);
    }

    #[test]
    fn irc_pushback_write_agent_uri_upserts_idempotently() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call-irc-1",
                    "toolName": "write",
                    "kind": "edit",
                    "status": "in_progress",
                    "rawInput": {
                        "path": "agent://BuildHistoryAndContextPopover",
                        "content": "Focus on the popover layout only."
                    }
                }
            }),
            None,
        );
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-irc-1",
                    "toolName": "write",
                    "status": "completed",
                    "rawOutput": {
                        "details": {
                            "op": "send",
                            "status": "delivered",
                            "message": "Focus on the popover layout only."
                        }
                    }
                }
            }),
            None,
        );

        let irc_items: Vec<_> = st
            .items
            .iter()
            .filter_map(|it| match it {
                AgentTranscriptItem::Irc {
                    id,
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } => Some((id, direction, from, to, body, status)),
                _ => None,
            })
            .collect();
        assert_eq!(irc_items.len(), 1);
        let (id, direction, from, to, body, status) = irc_items[0];
        assert_eq!(id, "irc-tool-call-irc-1");
        assert_eq!(*direction, AgentIrcDirection::PushbackToAgent);
        assert_eq!(from, "Main");
        assert_eq!(to, "BuildHistoryAndContextPopover");
        assert_eq!(body, "Focus on the popover layout only.");
        assert_eq!(status.as_deref(), Some("delivered"));
    }

    #[test]
    fn irc_push_forward_extracts_task_result_and_irc_blocks_and_completes_worker() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        // Seed a running async worker via extract_subagent_workers and verify pending stays Running.
        let async_workers = extract_subagent_workers(
            "call-task-async",
            &json!({}),
            Some(&json!({
                "details": {
                    "async": { "jobId": "job-1" },
                    "results": [{
                        "id": "WorkerA",
                        "agent": "task",
                        "status": "pending"
                    }]
                }
            })),
        );
        assert_eq!(async_workers.len(), 1);
        assert_eq!(async_workers[0].status, AgentToolStatus::Running);
        assert!(async_workers[0].is_async);
        st.upsert_subagents(async_workers);

        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "user_message_chunk",
                    "messageId": "m-irc-1",
                    "content": {
                        "type": "text",
                        "text": "<task-result id=\"WorkerA\" agent=\"task\" status=\"completed\"><output>Done!</output></task-result>\n<irc from=\"WorkerA\">Need clarification</irc>"
                    }
                }
            }),
            None,
        );

        assert_eq!(st.subagents[0].status, AgentToolStatus::Completed);
        assert_eq!(st.subagents[0].final_output.as_deref(), Some("Done!"));
        assert_eq!(st.subagents[0].completion_percent, Some(100));

        let irc_items: Vec<_> = st
            .items
            .iter()
            .filter_map(|it| match it {
                AgentTranscriptItem::Irc {
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } => Some((direction, from, to, body, status)),
                _ => None,
            })
            .collect();
        assert_eq!(irc_items.len(), 2);
        assert_eq!(*irc_items[0].0, AgentIrcDirection::PushForwardToMain);
        assert_eq!(irc_items[0].1, "WorkerA (task)");
        assert_eq!(irc_items[0].2, "Main");
        assert_eq!(irc_items[0].3, "Done!");
        assert_eq!(irc_items[0].4.as_deref(), Some("completed"));

        assert_eq!(*irc_items[1].0, AgentIrcDirection::PushForwardToMain);
        assert_eq!(irc_items[1].1, "WorkerA");
        assert_eq!(irc_items[1].2, "Main");
        assert_eq!(irc_items[1].3, "Need clarification");
        assert_eq!(irc_items[1].4.as_deref(), None);

        // No empty User item left behind when chunk contained only IRC/task-result tags.
        assert!(!st
            .items
            .iter()
            .any(|it| matches!(it, AgentTranscriptItem::User { .. })));
    }

    #[test]
    fn should_respawn_for_workspace_change_covers_sandbox_and_backends() {
        let a = Path::new("/tmp/repo-a");
        let b = Path::new("/tmp/repo-b");

        // Any cwd change while sandboxed requires respawn so Seatbelt profile updates.
        assert!(should_respawn_for_workspace_change(AgentKind::Omp, a, b, true));
        assert!(should_respawn_for_workspace_change(AgentKind::Antigravity, a, b, true));
        assert!(should_respawn_for_workspace_change(AgentKind::Codex, a, b, true));
        assert!(should_respawn_for_workspace_change(AgentKind::Pi, a, b, true));
        assert!(should_respawn_for_workspace_change(AgentKind::ClaudeCode, a, b, true));

        // Same cwd only forces respawn for ClaudeCode.
        assert!(!should_respawn_for_workspace_change(AgentKind::Omp, a, a, true));
        assert!(!should_respawn_for_workspace_change(AgentKind::Antigravity, a, a, true));
        assert!(!should_respawn_for_workspace_change(AgentKind::Codex, a, a, true));
        assert!(!should_respawn_for_workspace_change(AgentKind::Pi, a, a, true));
        assert!(should_respawn_for_workspace_change(AgentKind::ClaudeCode, a, a, true));

        // Unsandboxed cwd change reuses ACP/Codex, respawns Pi/ClaudeCode.
        assert!(!should_respawn_for_workspace_change(AgentKind::Omp, a, b, false));
        assert!(!should_respawn_for_workspace_change(AgentKind::Antigravity, a, b, false));
        assert!(!should_respawn_for_workspace_change(AgentKind::Codex, a, b, false));
        assert!(should_respawn_for_workspace_change(AgentKind::Pi, a, b, false));
        assert!(should_respawn_for_workspace_change(AgentKind::ClaudeCode, a, b, false));
    }

    #[test]
    fn spawn_local_bash_captures_output_exit_code_and_context_flag() {
        let state = Arc::new(Mutex::new(AgentTranscriptState::new(
            AgentKind::Omp,
            std::env::temp_dir(),
            Vec::new(),
        )));
        let cancel = Arc::new(AtomicBool::new(false));
        let h1 = spawn_local_bash_into_state(
            Arc::clone(&state),
            Arc::clone(&cancel),
            "echo hello-termemu".to_string(),
            "!echo hello-termemu".to_string(),
            true,
        );
        h1.join().expect("local bash thread joined");

        {
            let st = state.lock();
            assert_eq!(st.pending_bash_context.len(), 1);
            assert!(st.pending_bash_context[0].contains("hello-termemu"));
            let tool = st
                .items
                .iter()
                .rev()
                .find_map(|it| match it {
                    AgentTranscriptItem::Tool(tc) => Some(tc),
                    _ => None,
                })
                .expect("tool item recorded");
            assert_eq!(tool.status, AgentToolStatus::Completed);
            assert_eq!(tool.exit_code, Some(0));
            assert!(tool.terminal_output.contains("hello-termemu"));
        }

        // `!!cmd` (include_in_context = false) should not append to pending_bash_context.
        let h2 = spawn_local_bash_into_state(
            Arc::clone(&state),
            Arc::clone(&cancel),
            "echo local-only".to_string(),
            "!!echo local-only".to_string(),
            false,
        );
        h2.join().expect("local-only bash thread joined");
        assert_eq!(state.lock().pending_bash_context.len(), 1);
    }

    #[test]
    fn incremental_sync_preserves_prefix_and_fires_wakeup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let mut live = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), Vec::new());
        live.wakeup = WakeupHook(Some(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::Relaxed);
        })));
        live.items.push(AgentTranscriptItem::User {
            id: "u1".to_string(),
            timestamp_ms: 1,
            text: "first prompt".to_string(),
            images: Vec::new(),
        });
        live.append_assistant_text("hello ");
        assert!(wakes.load(Ordering::Relaxed) >= 1);

        let mut ui = live.clone();
        let before_ptr = match &ui.items[0] {
            AgentTranscriptItem::User { text, .. } => text.as_ptr(),
            _ => unreachable!(),
        };

        // Append streaming delta to tail item only.
        live.append_assistant_text("world");
        sync_transcript_state_incremental(&live, &mut ui);

        // Unchanged historical item was NOT re-allocated!
        let after_ptr = match &ui.items[0] {
            AgentTranscriptItem::User { text, .. } => text.as_ptr(),
            _ => unreachable!(),
        };
        assert_eq!(before_ptr, after_ptr);
        assert_eq!(ui.revision, live.revision);
        match &ui.items[1] {
            AgentTranscriptItem::Assistant { text, .. } => assert_eq!(text, "hello world"),
            other => panic!("unexpected item: {other:?}"),
        }
    }

    #[test]
    fn generic_agent_titles_and_prompt_title_derivation() {
        assert!(is_generic_agent_title("OMP Agent"));
        assert!(is_generic_agent_title("omp agent"));
        assert!(is_generic_agent_title("Claude Code"));
        assert!(is_generic_agent_title("Claude Agent"));
        assert!(is_generic_agent_title("Codex Agent"));
        assert!(is_generic_agent_title("Pi Agent"));
        assert!(is_generic_agent_title("Antigravity"));
        assert!(is_generic_agent_title("Custom Agent"));
        assert!(is_generic_agent_title("Untitled session"));
        assert!(!is_generic_agent_title("Fix sidebar transparency"));
        assert!(!is_generic_agent_title("AIR-1590 · Ask Aira"));
        assert!(!is_generic_agent_title("Refactor agent routing pipeline"));

        assert_eq!(
            derive_session_title_from_prompt("  ## Fix the zoom shortcut in terminal  "),
            "Fix the zoom shortcut in terminal"
        );
        assert_eq!(
            derive_session_title_from_prompt("/skill:ponytail simplify the sidebar layout"),
            "simplify the sidebar layout"
        );
        assert_eq!(derive_session_title_from_prompt("/skill:ponytail"), "ponytail");
        let long = derive_session_title_from_prompt(
            "We need to optimize this application because it is draining the battery on very long chat transcripts",
        );
        assert!(long.ends_with('…'));
        assert!(long.chars().count() <= 56);

        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), Vec::new());
        st.ensure_session_title_from_prompt("Fix sidebar colors over white windows");
        assert_eq!(
            st.session_title.as_deref(),
            Some("Fix sidebar colors over white windows")
        );
        // Subsequent prompts must not overwrite an established session topic.
        st.ensure_session_title_from_prompt("Follow up question");
        assert_eq!(
            st.session_title.as_deref(),
            Some("Fix sidebar colors over white windows")
        );
    }

    #[test]
    fn parse_elicitation_supports_array_multiselect_anyof_oneof_defaults_and_numbers() {
        let params = json!({
            "message": "Choose options for the audit",
            "requestedSchema": {
                "type": "object",
                "required": ["pillars", "backend"],
                "properties": {
                    "pillars": {
                        "type": "array",
                        "title": "Capability pillars",
                        "description": "Pick one or more pillars",
                        "default": ["git", "checkpoints"],
                        "items": {
                            "anyOf": [
                                { "const": "git", "title": "Git Panel", "description": "Staging and diffs" },
                                { "const": "checkpoints", "title": "Checkpoints", "description": "Per-turn rewind" }
                            ]
                        }
                    },
                    "backend": {
                        "type": "string",
                        "title": "Git backend",
                        "default": "cli",
                        "oneOf": [
                            { "const": "cli", "title": "Batched Git CLI" },
                            { "const": "git2", "title": "libgit2 crate" }
                        ]
                    },
                    "include_tests": {
                        "type": "boolean",
                        "title": "Include integration tests",
                        "default": true
                    },
                    "max_turns": {
                        "type": "integer",
                        "title": "Max checkpoints",
                        "default": 50
                    },
                    "notes": {
                        "type": "string",
                        "title": "Extra notes"
                    }
                }
            }
        });

        let prompt = parse_elicitation_prompt_for_agent(
            &params,
            Some(&json!(42)),
            &AgentPlanDraft::default(),
            Path::new("/tmp"),
            AgentKind::Omp,
        );
        let find = |k: &str| {
            prompt
                .fields
                .iter()
                .find(|f| f.key == k)
                .unwrap_or_else(|| panic!("missing field {k}"))
        };

        let pillars = find("pillars");
        assert_eq!(pillars.kind, AgentElicitationFieldKind::MultiSelect);
        assert!(pillars.required);
        assert_eq!(pillars.default_values, vec!["git", "checkpoints"]);
        assert_eq!(pillars.options.len(), 2);
        assert_eq!(pillars.options[0].value, "git");
        assert_eq!(pillars.options[0].label, "Git Panel");
        assert_eq!(
            pillars.options[0].description.as_deref(),
            Some("Staging and diffs")
        );

        let backend = find("backend");
        assert_eq!(backend.kind, AgentElicitationFieldKind::SingleSelect);
        assert_eq!(backend.default_values, vec!["cli"]);
        assert_eq!(backend.options[0].label, "Batched Git CLI");

        let include_tests = find("include_tests");
        assert_eq!(include_tests.kind, AgentElicitationFieldKind::Boolean);
        assert_eq!(include_tests.default_values, vec!["true"]);

        let max_turns = find("max_turns");
        assert_eq!(max_turns.kind, AgentElicitationFieldKind::Number);
        assert_eq!(max_turns.default_values, vec!["50"]);

        let notes = find("notes");
        assert_eq!(notes.kind, AgentElicitationFieldKind::Text);
        assert!(!notes.required);
        assert!(notes.options.is_empty());
    }

    #[test]
    fn wait_tool_call_update_completes_worker_with_meta_jobs_and_task_result_idempotently() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        // OMP 19.8.15 `task` spawn: omits `details.async`, returns empty `results` + `pending` progress.
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-task-1",
                    "toolName": "task",
                    "status": "completed",
                    "rawOutput": {
                        "details": {
                            "projectAgentsDir": null,
                            "results": [],
                            "totalDurationMs": 1,
                            "progress": [{
                                "index": 0,
                                "id": "AgentPaneScrollFix",
                                "agent": "task",
                                "status": "pending",
                                "task": "Fix scroll in agent pane"
                            }]
                        }
                    }
                }
            }),
            None,
        );
        assert_eq!(st.subagents.len(), 1);
        assert_eq!(st.subagents[0].status, AgentToolStatus::Running);
        assert!(st.subagents[0].is_async);

        let wait_update = json!({
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-wait-1",
                "toolName": "wait",
                "status": "completed",
                "content": [{
                    "type": "text",
                    "text": "```\n<task-result id=\"AgentPaneScrollFix\" agent=\"task\" status=\"completed\" model=\"google-ai-ultra/gemini-4-neon:high\" duration=\"4m40s\"><output>Scroll fix landed cleanly.</output></task-result>\n```"
                }],
                "rawOutput": {
                    "details": {
                        "op": "wait",
                        "meta": {
                            "source": {"type": "report", "value": "background jobs snapshot"},
                            "jobs": [{
                                "id": "AgentPaneScrollFix",
                                "type": "task",
                                "status": "completed",
                                "label": "AgentPaneScrollFix",
                                "durationMs": 280145,
                                "settledAtMs": 1798487918460u64,
                                "resolvedModel": "google-ai-ultra/gemini-4-neon:high",
                                "resolvedThinkingLevel": "high",
                                "requests": 4,
                                "cost": 0.13629,
                                "contextTokens": 35229,
                                "contextWindow": 1048576
                            }]
                        }
                    }
                }
            }
        });
        apply_acp_method(&mut st, "session/update", &wait_update, None);
        // Re-applying must stay completely idempotent.
        apply_acp_method(&mut st, "session/update", &wait_update, None);

        assert_eq!(st.subagents.len(), 1);
        let w = &st.subagents[0];
        assert_eq!(w.status, AgentToolStatus::Completed);
        assert_eq!(w.stage.as_deref(), Some("Done"));
        assert_eq!(w.completion_percent, Some(100));
        assert_eq!(w.duration_ms, 280145);
        assert_eq!(
            w.resolved_model.as_deref(),
            Some("google-ai-ultra/gemini-4-neon:high")
        );
        assert_eq!(w.resolved_thinking.as_deref(), Some("high"));
        assert_eq!(w.requests, 4);
        assert!((w.cost_usd - 0.13629).abs() < 1e-6);
        assert_eq!(w.context_tokens, 35229);
        assert_eq!(w.context_window, 1048576);
        assert_eq!(w.final_output.as_deref(), Some("Scroll fix landed cleanly."));

        let irc_results: Vec<_> = st
            .items
            .iter()
            .filter_map(|it| match it {
                AgentTranscriptItem::Irc {
                    id,
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } => Some((id, direction, from, to, body, status)),
                _ => None,
            })
            .collect();
        assert_eq!(irc_results.len(), 1);
        assert_eq!(irc_results[0].0, "irc-result-AgentPaneScrollFix");
        assert_eq!(*irc_results[0].1, AgentIrcDirection::PushForwardToMain);
        assert_eq!(irc_results[0].2, "AgentPaneScrollFix (task)");
        assert_eq!(irc_results[0].3, "Main");
        assert_eq!(irc_results[0].4, "Scroll fix landed cleanly.");
        assert_eq!(irc_results[0].5.as_deref(), Some("completed"));
    }

    #[test]
    fn write_proc_kill_cancels_running_worker_via_proc_meta_jobs() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        let workers = extract_subagent_workers(
            "call-task-2",
            &json!({}),
            Some(&json!({
                "details": {
                    "results": [],
                    "progress": [{
                        "id": "IconSearch",
                        "agent": "task",
                        "status": "pending",
                        "task": "Search icon assets"
                    }]
                }
            })),
        );
        st.upsert_subagents(workers);
        assert_eq!(st.subagents[0].status, AgentToolStatus::Running);

        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-kill-1",
                    "toolName": "write",
                    "kind": "edit",
                    "status": "completed",
                    "rawInput": {
                        "path": "proc://IconSearch/kill",
                        "content": ""
                    },
                    "rawOutput": {
                        "details": {
                            "proc": {
                                "op": "cancel",
                                "meta": {
                                    "jobs": [{
                                        "id": "IconSearch",
                                        "type": "task",
                                        "status": "cancelled",
                                        "label": "IconSearch",
                                        "durationMs": 39337,
                                        "resolvedModel": "google-ai-ultra/gemini-4-neon:medium",
                                        "resolvedThinkingLevel": "medium"
                                    }]
                                }
                            }
                        }
                    }
                }
            }),
            None,
        );

        let w = &st.subagents[0];
        assert_eq!(w.status, AgentToolStatus::Failed);
        assert_eq!(w.stage.as_deref(), Some("Cancelled"));
        assert_eq!(w.duration_ms, 39337);
        assert_eq!(
            w.resolved_model.as_deref(),
            Some("google-ai-ultra/gemini-4-neon:medium")
        );
        assert_eq!(w.resolved_thinking.as_deref(), Some("medium"));
        assert!(w.current_tool.is_none());
    }

    #[test]
    fn write_agent_uri_omp_19_8_15_updates_receipt_outcome_and_avoids_edit_category() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "call-irc-19",
                    "toolName": "write",
                    "kind": "edit",
                    "status": "in_progress",
                    "rawInput": {
                        "path": "agent://RichBlocksScrollFix",
                        "content": "Keep the virtualizer anchor stable."
                    }
                }
            }),
            None,
        );
        // tool_call_update omits rawInput and uses OMP 19.8.15 `details.message` shape.
        apply_acp_method(
            &mut st,
            "session/update",
            &json!({
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "call-irc-19",
                    "toolName": "write",
                    "kind": "edit",
                    "status": "completed",
                    "rawOutput": {
                        "details": {
                            "message": {
                                "op": "send",
                                "from": "acp:parent-123",
                                "to": "RichBlocksScrollFix",
                                "receipts": [{
                                    "to": "RichBlocksScrollFix",
                                    "outcome": "injected"
                                }]
                            },
                            "touchesNoFiles": true
                        }
                    }
                }
            }),
            None,
        );

        let tool = st
            .items
            .iter()
            .find_map(|it| match it {
                AgentTranscriptItem::Tool(tc) if tc.call_id == "call-irc-19" => Some(tc),
                _ => None,
            })
            .expect("tool call recorded");
        assert_eq!(tool.category, AgentToolCategory::Other);

        let irc_items: Vec<_> = st
            .items
            .iter()
            .filter_map(|it| match it {
                AgentTranscriptItem::Irc {
                    id,
                    direction,
                    from,
                    to,
                    body,
                    status,
                    ..
                } => Some((id, direction, from, to, body, status)),
                _ => None,
            })
            .collect();
        assert_eq!(irc_items.len(), 1);
        assert_eq!(irc_items[0].0, "irc-tool-call-irc-19");
        assert_eq!(*irc_items[0].1, AgentIrcDirection::PushbackToAgent);
        assert_eq!(irc_items[0].2, "Main");
        assert_eq!(irc_items[0].3, "RichBlocksScrollFix");
        assert_eq!(irc_items[0].4, "Keep the virtualizer anchor stable.");
        assert_eq!(irc_items[0].5.as_deref(), Some("injected"));
    }

    #[test]
    fn parse_omp_parent_jsonl_subagent_updates_handles_job_result_data_and_async_result() {
        let jsonl = format!(
            "{}\n{}\n",
            json!({
                "type": "custom",
                "customType": "job_result_data",
                "data": {
                    "toolCallId": "call-task-99",
                    "toolName": "task",
                    "details": {
                        "progress": [{
                            "id": "GitCoreEngine",
                            "agent": "task",
                            "status": "completed",
                            "durationMs": 112000
                        }],
                        "results": [{
                            "id": "GitCoreEngine",
                            "agent": "task",
                            "exitCode": 0,
                            "output": "Git core refactored.",
                            "durationMs": 112000
                        }],
                        "totalDurationMs": 112000
                    }
                }
            }),
            json!({
                "type": "custom_message",
                "customType": "async-result",
                "content": "<system-notice>\nBackground job GitCoreEngine has completed.\nResume your work using the result below.\n<task-result id=\"GitCoreEngine\" agent=\"task\" status=\"completed\" model=\"google-ai-ultra/gemini-4-neon:high\" duration=\"1m52s\"><output>Git core refactored.</output></task-result>"
            })
        );

        let (workers, blocks) = parse_omp_parent_jsonl_subagent_updates(&jsonl);
        assert_eq!(workers.len(), 1);
        assert_eq!(workers[0].id, "GitCoreEngine");
        assert_eq!(workers[0].status, AgentToolStatus::Completed);
        assert_eq!(workers[0].final_output.as_deref(), Some("Git core refactored."));

        assert_eq!(blocks.len(), 1);
        assert!(blocks[0].is_task_result);
        assert_eq!(blocks[0].from, "GitCoreEngine");
        assert_eq!(blocks[0].to, "Main");
        assert_eq!(blocks[0].status.as_deref(), Some("completed"));
        assert_eq!(
            blocks[0].model.as_deref(),
            Some("google-ai-ultra/gemini-4-neon:high")
        );
        assert_eq!(blocks[0].duration_ms, Some(112_000));
        assert_eq!(blocks[0].body, "Git core refactored.");

        assert_eq!(parse_compact_duration_ms("4m40s"), Some(280_000));
        assert_eq!(parse_compact_duration_ms("1h2m3s"), Some(3_723_000));
        assert_eq!(parse_compact_duration_ms("34.6s"), Some(34_600));
        assert_eq!(parse_compact_duration_ms("520ms"), Some(520));
    }

    #[test]
    fn parse_omp_subagent_jsonl_str_handles_session_exit_and_outgoing_irc_writes() {
        let normal_jsonl = format!(
            "{}\n{}\n{}\n",
            json!({
                "type": "session",
                "timestamp": "2026-12-28T10:00:00.000Z"
            }),
            json!({
                "type": "message",
                "timestamp": "2026-12-28T10:00:02.000Z",
                "message": {
                    "role": "assistant",
                    "stopReason": "toolUse",
                    "content": [{
                        "type": "toolCall",
                        "name": "write",
                        "arguments": {
                            "path": "agent://ChatIrcAndDoneUi",
                            "content": "Keeping ParsedIrcBlock fields additive."
                        }
                    }]
                }
            }),
            json!({
                "type": "custom",
                "customType": "session_exit",
                "timestamp": "2026-12-28T10:00:05.000Z",
                "data": { "reason": "dispose", "kind": "normal" }
            })
        );
        let normal = parse_omp_subagent_jsonl_str(&normal_jsonl);
        assert_eq!(normal.finished_status, Some(AgentToolStatus::Completed));
        assert_eq!(normal.finish_reason.as_deref(), Some("dispose"));
        assert!(normal.current_tool.is_none());
        assert_eq!(normal.irc_messages.len(), 1);
        assert_eq!(normal.irc_messages[0].from, "");
        assert_eq!(normal.irc_messages[0].to, "ChatIrcAndDoneUi");
        assert_eq!(
            normal.irc_messages[0].body,
            "Keeping ParsedIrcBlock fields additive."
        );
        assert_eq!(normal.irc_messages[0].status.as_deref(), Some("sent"));
        assert!(!normal.irc_messages[0].is_task_result);

        let aborted_jsonl = format!(
            "{}\n{}\n",
            json!({
                "type": "message",
                "timestamp": "2026-12-28T10:00:02.000Z",
                "message": {
                    "role": "assistant",
                    "stopReason": "aborted",
                    "content": []
                }
            }),
            json!({
                "type": "custom",
                "customType": "session_exit",
                "timestamp": "2026-12-28T10:00:03.000Z",
                "data": { "reason": "dispose", "kind": "normal" }
            })
        );
        let aborted = parse_omp_subagent_jsonl_str(&aborted_jsonl);
        assert_eq!(aborted.finished_status, Some(AgentToolStatus::Failed));
        assert_eq!(aborted.finish_reason.as_deref(), Some("Cancelled"));
    }

    #[test]
    fn parse_skill_invocation_message_handles_all_expanded_and_concise_formats() {
        // 1. OMP user-invocation.md format (including internal `---` horizontal rules)
        let omp_expanded = "[IMPORTANT: User invoked the \"ponytail\" skill; follow its instructions. Full skill below.]\n\n# Ponytail\n\nKeep it small.\n\n---\n\nInternal section.\n\n---\n\n[Skill directory: /Users/dev/.omp/agent/skills/ponytail]\nResolve relative paths in this skill against this absolute directory.\nUser: simplify the sidebar layout\nkeep tests green";
        let inv = parse_skill_invocation_message(omp_expanded).expect("parse OMP skill");
        assert_eq!(inv.name, "ponytail");
        assert_eq!(
            inv.path.as_deref(),
            Some("/Users/dev/.omp/agent/skills/ponytail")
        );
        assert_eq!(inv.user_prompt, "simplify the sidebar layout\nkeep tests green");
        assert!(inv.was_expanded);
        assert!(inv.is_complete);
        assert_eq!(
            inv.compact_display(),
            "/skill:ponytail simplify the sidebar layout\nkeep tests green"
        );
        assert_eq!(
            derive_session_title_from_prompt(omp_expanded),
            "simplify the sidebar layout keep tests green"
        );

        // 1b. Bare OMP invocation without User: args
        let omp_bare = "[IMPORTANT: User invoked the \"code-review\" skill; follow its instructions. Full skill below.]\n\n# Code Review\n\n---\n\n[Skill directory: /tmp/skills/code-review]\nResolve relative paths.";
        let inv_bare = parse_skill_invocation_message(omp_bare).expect("parse bare OMP skill");
        assert_eq!(inv_bare.name, "code-review");
        assert_eq!(inv_bare.user_prompt, "");
        assert_eq!(inv_bare.compact_display(), "/skill:code-review");
        assert_eq!(derive_session_title_from_prompt(omp_bare), "code-review");

        // 1c. Partial/streaming OMP skill prompt hides body before footer arrives
        let omp_partial = "[IMPORTANT: User invoked the \"ponytail\" skill; follow its instructions. Full skill below.]\n\n# Ponytail\nHalf streamed...";
        let inv_partial = parse_skill_invocation_message(omp_partial).expect("parse partial OMP");
        assert_eq!(inv_partial.name, "ponytail");
        assert!(inv_partial.was_expanded);
        assert!(!inv_partial.is_complete);

        // 2. TermEmu / legacy OMP XML `<skill>` format (with leading mention prefix & synthetic tail)
        let xml_bare = "<skill name=\"ponytail\" path=\"/tmp/ponytail/SKILL.md\">\n# Ponytail\nBody.\n</skill>\n\nApply the `ponytail` skill.";
        let inv_xml = parse_skill_invocation_message(xml_bare).expect("parse XML skill");
        assert_eq!(inv_xml.name, "ponytail");
        assert_eq!(inv_xml.path.as_deref(), Some("/tmp/ponytail/SKILL.md"));
        assert_eq!(inv_xml.user_prompt, "");
        assert!(inv_xml.was_expanded);
        assert!(inv_xml.is_complete);
        assert_eq!(inv_xml.compact_display(), "/skill:ponytail");

        let xml_with_prefix = "[src/main.rs]\n<skill name=\"ponytail\" location=\"/tmp/ponytail/SKILL.md\">\nBody\n</skill>\n\ntidy fn";
        let inv_pref = parse_skill_invocation_message(xml_with_prefix).expect("parse prefixed XML");
        assert_eq!(inv_pref.prefix_context, "[src/main.rs]");
        assert_eq!(inv_pref.name, "ponytail");
        assert_eq!(inv_pref.user_prompt, "tidy fn");
        assert_eq!(inv_pref.compact_display(), "[src/main.rs]\n/skill:ponytail tidy fn");

        // 3. OMP autoload.md format
        let autoload = "# Variant Matrix\nChecklist body.\n\n---\n\nSkill: /Users/dev/.omp/agent/skills/variant-matrix/SKILL.md\nUser: check edge cases";
        let inv_auto = parse_skill_invocation_message(autoload).expect("parse autoload");
        assert_eq!(inv_auto.name, "variant-matrix");
        assert_eq!(inv_auto.user_prompt, "check edge cases");
        assert!(inv_auto.was_expanded);

        // 4. Claude Code `Base directory for this skill:` format
        let claude = "Base directory for this skill: /Users/dev/.claude/skills/file-pr\n\n# File PR\nFull markdown...";
        let inv_claude = parse_skill_invocation_message(claude).expect("parse Claude skill");
        assert_eq!(inv_claude.name, "file-pr");
        assert!(inv_claude.was_expanded);
        assert_eq!(inv_claude.compact_display(), "/skill:file-pr");

        // 5. Concise live `/skill:` invocation
        let concise = parse_skill_invocation_message("/skill:ponytail fix scroll")
            .expect("parse concise skill");
        assert_eq!(concise.name, "ponytail");
        assert_eq!(concise.user_prompt, "fix scroll");
        assert!(!concise.was_expanded);

        // 6. Ordinary prompt is untouched
        assert!(parse_skill_invocation_message("fix the skill parser bug").is_none());
        assert_eq!(
            sanitize_user_message_for_display("hello world"),
            "hello world"
        );
    }

    #[test]
    fn queued_messages_preserve_concise_display_while_retaining_expanded_wire_text() {
        let mut st = AgentTranscriptState::new(AgentKind::ClaudeCode, PathBuf::from("/tmp"), vec![]);
        let expanded = "<skill name=\"ponytail\" path=\"/tmp/SKILL.md\">\n# Huge Skill\nLots of instructions.\n</skill>\n\nfix bug";
        let id = st.enqueue_pending_message_with_display(
            "/skill:ponytail fix bug",
            Some(expanded.to_string()),
            Vec::new(),
        );
        assert_eq!(st.queued_messages.len(), 1);
        assert_eq!(st.queued_messages[0].text, "/skill:ponytail fix bug");
        assert_eq!(st.queued_messages[0].wire_payload(), expanded);

        let (promoted_id, wire, _) = st
            .promote_pending_message_with_images(Some(&id))
            .expect("should promote");
        assert_eq!(promoted_id, id);
        assert_eq!(wire, expanded);
        assert_eq!(st.queued_messages[0].text, "/skill:ponytail fix bug");
    }

    #[test]
    fn acp_replay_compacts_expanded_omp_skill_prompt() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        let expanded = "[IMPORTANT: User invoked the \"ponytail\" skill; follow its instructions. Full skill below.]\n\n# Ponytail\n500 lines...\n\n---\n\n[Skill directory: /tmp/skills/ponytail]\nResolve relative paths.\nUser: clean up warnings";
        st.append_user_replay_with_id(expanded, Some("u-1"));
        // Next assistant chunk compacts the trailing expanded user skill message.
        st.append_assistant_text("Done.");
        match &st.items[0] {
            AgentTranscriptItem::User { text, .. } => {
                assert_eq!(text, "/skill:ponytail clean up warnings");
            }
            other => panic!("expected User item, got {other:?}"),
        }
    }

    #[test]
    fn live_omp_skill_echo_does_not_duplicate_local_user_bubble() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        let local_id = "local-u-1".to_string();
        st.items.push(AgentTranscriptItem::User {
            id: local_id.clone(),
            text: "/council Can we do a review of: AIR-1647".to_string(),
            images: vec![],
            timestamp_ms: 1,
        });
        st.last_local_user_msg_id = Some(local_id);
        st.status = AgentRunStatus::Streaming;

        // OMP echoes expanded skill-prompt across two chunks with its own messageId.
        st.append_user_replay_with_id(
            "[IMPORTANT: User invoked the \"council\" skill; follow its instructions. Full skill below.]\n\n# Council\n",
            Some("omp-55b59ff2"),
        );
        st.append_user_replay_with_id(
            "\n---\n\n[Skill directory: /tmp/skills/council]\nUser: Can we do a review of: AIR-1647",
            Some("omp-55b59ff2"),
        );
        st.append_thinking("**Reviewing Submission Packet Guardrails**");

        let user_count = st
            .items
            .iter()
            .filter(|it| matches!(it, AgentTranscriptItem::User { .. }))
            .count();
        assert_eq!(
            user_count, 1,
            "echoed OMP skill prompt must not create a second user bubble"
        );
        match &st.items[0] {
            AgentTranscriptItem::User { text, .. } => {
                assert_eq!(text, "/council Can we do a review of: AIR-1647");
            }
            other => panic!("expected User item, got {other:?}"),
        }
    }

    #[test]
    fn cancelling_rpc_error_detector_matches_antigravity_error() {
        assert!(is_prompt_cancelling_rpc_error(
            "Can't add this prompt to session fa038a51-98f5-400e-8bda-52be5c5731a8: the running prompt is being cancelled; wait for it to finish, then send this prompt again"
        ));
        assert!(is_prompt_cancelling_rpc_error("Running prompt is being canceled"));
        assert!(!is_prompt_cancelling_rpc_error("Authentication failed: invalid API key"));
    }

    #[test]
    fn acp_being_cancelled_error_queues_prompt_in_chat_without_error_notice() {
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("spawn cat for dummy stdin");
        let stdin = child.stdin.take().expect("stdin");

        let mut st = AgentTranscriptState::new(AgentKind::Antigravity, PathBuf::from("/tmp"), vec![]);
        st.session_id = Some("fa038a51-98f5-400e-8bda-52be5c5731a8".into());
        st.status = AgentRunStatus::Streaming;
        st.items.push(AgentTranscriptItem::User {
            id: "u-99".into(),
            text: "do the audit".into(),
            images: vec![],
            timestamp_ms: 1,
        });
        st.last_local_user_msg_id = Some("u-99".into());

        let wire = AcpWire {
            agent_kind: AgentKind::Antigravity,
            stdin,
            next_id: 20,
            init_req_id: None,
            session_req_id: None,
            tried_load_session: false,
            active_prompt_id: Some(19),
            cancelling_prompt_id: None,
            active_prompt_payload: Some(AcpInFlightPrompt {
                local_user_id: "u-99".into(),
                display_text: "do the audit".into(),
                wire_text: "do the audit".into(),
                images: vec![],
            }),
            // Keep retry flag true so test stays synchronous without spawning a timer thread.
            cancel_retry_active: true,
            cancel_retry_attempts: 0,
            pending_prompts: VecDeque::new(),
            pending_config_reqs: HashMap::new(),
            latest_config_req_by_key: HashMap::new(),
            allow_http_mcp: true,
            allow_sse_mcp: false,
            cwd: PathBuf::from("/tmp"),
            mcp_servers: vec![],
            resume_session_id: None,
        };
        let state_lock = Arc::new(Mutex::new(st));
        let backend_lock = Arc::new(Mutex::new(Some(SessionBackend::Acp(wire))));

        let rpc = r#"{"jsonrpc":"2.0","id":19,"error":{"code":-32000,"message":"Can't add this prompt to session fa038a51-98f5-400e-8bda-52be5c5731a8: the running prompt is being cancelled; wait for it to finish, then send this prompt again"}}"#;
        process_acp_line(rpc, &state_lock, &backend_lock);

        {
            let st = state_lock.lock();
            assert!(st.cancelling_turn, "cancelling_turn should be set");
            assert!(st.items.is_empty(), "optimistic user bubble & error notice must not remain");
            assert!(st.pending_alert.is_none(), "must not fire error desktop alert");
            assert_eq!(st.queued_messages.len(), 1);
            assert_eq!(st.queued_messages[0].text, "do the audit");
            assert!(!st.queued_messages[0].is_steering);
        }

        // Now simulate the cancelled turn (id 18) completing with a cancel error -> drains queued prompt!
        {
            let mut guard = backend_lock.lock();
            if let Some(SessionBackend::Acp(w)) = guard.as_mut() {
                w.active_prompt_id = Some(18);
                w.cancelling_prompt_id = Some(18);
            }
        }
        let cancel_done = r#"{"jsonrpc":"2.0","id":18,"error":{"code":-32800,"message":"Request cancelled"}}"#;
        process_acp_line(cancel_done, &state_lock, &backend_lock);

        {
            let st = state_lock.lock();
            assert!(!st.cancelling_turn, "cancelling_turn should clear once drained");
            assert!(st.queued_messages.is_empty(), "queued message should have drained");
            assert!(matches!(st.status, AgentRunStatus::Streaming));
            assert_eq!(st.items.len(), 1);
            match &st.items[0] {
                AgentTranscriptItem::User { text, .. } => assert_eq!(text, "do the audit"),
                other => panic!("expected drained User item, got {other:?}"),
            }
        }

        drop(backend_lock);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn live_thinking_starts_open_and_freezes_duration_on_assistant_or_tool() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        assert!(!st.replaying_history);
        st.items.push(AgentTranscriptItem::User {
            id: "u1".into(),
            text: "analyze code".into(),
            images: vec![],
            timestamp_ms: 1,
        });

        st.append_thinking("Inspecting ");
        st.append_thinking("module layout...");
        match st.items.last() {
            Some(AgentTranscriptItem::Thinking {
                text,
                collapsed,
                started_ms,
                duration_ms,
                ..
            }) => {
                assert_eq!(text, "Inspecting module layout...");
                assert!(!collapsed, "live thinking should start expanded");
                assert!(started_ms.is_some(), "live thinking should stamp started_ms");
                assert!(duration_ms.is_none(), "live thinking duration stays None while active");
            }
            other => panic!("expected Thinking item, got {other:?}"),
        }

        // Snapshot before finalizing, then append assistant text and verify incremental sync detects duration_ms freeze!
        let mut snapshot = st.clone();
        st.append_assistant_text("Here is the layout.");
        match &st.items[1] {
            AgentTranscriptItem::Thinking {
                collapsed,
                started_ms,
                duration_ms,
                ..
            } => {
                assert!(*collapsed, "thinking must auto-collapse once assistant text arrives");
                assert!(started_ms.is_some());
                assert!(duration_ms.is_some(), "thinking duration_ms must freeze on assistant arrival");
            }
            other => panic!("expected finalized Thinking item, got {other:?}"),
        }
        match &st.items[2] {
            AgentTranscriptItem::Assistant { text, started_ms, .. } => {
                assert_eq!(text, "Here is the layout.");
                assert!(started_ms.is_some(), "live assistant message should stamp started_ms");
            }
            other => panic!("expected Assistant item, got {other:?}"),
        }

        assert!(
            !items_same_fast(&snapshot.items[1], &st.items[1]),
            "items_same_fast must detect Thinking duration_ms / collapsed updates"
        );
        sync_transcript_state_incremental(&st, &mut snapshot);
        assert_eq!(snapshot.items[1], st.items[1]);
        assert_eq!(snapshot.items[2], st.items[2]);

        // Also verify tool arrival freezes live thinking.
        st.append_thinking("Checking tests...");
        assert!(matches!(
            st.items.last(),
            Some(AgentTranscriptItem::Thinking {
                collapsed: false,
                started_ms: Some(_),
                duration_ms: None,
                ..
            })
        ));
        st.upsert_tool(AgentToolCall {
            call_id: "call-1".into(),
            name: "read".into(),
            title: "Read file".into(),
            category: AgentToolCategory::Read,
            status: AgentToolStatus::Running,
            input_json: "{}".into(),
            output_text: String::new(),
            terminal_output: String::new(),
            exit_code: None,
            language: None,
            file_path: None,
            diff: None,
            extra_diffs: vec![],
            sources: vec![],
            match_count: None,
            mcp_server: None,
            mcp_tool: None,
            intent: None,
            started_ms: now_unix_ms(),
            duration_ms: None,
            expanded: false,
        });
        assert!(matches!(
            &st.items[3],
            AgentTranscriptItem::Thinking {
                collapsed: true,
                started_ms: Some(_),
                duration_ms: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn replayed_history_thinking_stays_collapsed_without_timestamps() {
        let mut st = AgentTranscriptState::new(AgentKind::Omp, PathBuf::from("/tmp"), vec![]);
        st.replaying_history = true;
        st.items.push(AgentTranscriptItem::User {
            id: "u1".into(),
            text: "old prompt".into(),
            images: vec![],
            timestamp_ms: 1,
        });

        st.append_thinking("Historical reasoning");
        assert!(matches!(
            st.items.last(),
            Some(AgentTranscriptItem::Thinking {
                collapsed: true,
                started_ms: None,
                duration_ms: None,
                ..
            })
        ));

        st.append_assistant_text("Historical answer");
        assert!(matches!(
            &st.items[1],
            AgentTranscriptItem::Thinking {
                collapsed: true,
                started_ms: None,
                duration_ms: None,
                ..
            }
        ));
        assert!(matches!(
            &st.items[2],
            AgentTranscriptItem::Assistant {
                started_ms: None,
                ..
            }
        ));
    }

    #[test]
    fn emu_first_party_acp_extensions_and_context_windows() {
        let mut st = AgentTranscriptState::new(AgentKind::Emu, PathBuf::from("/tmp"), vec![]);

        // 1. `_meta.contextWindow` extracted directly from ACP configOptions without subprocess probe
        let opts_json = json!([
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "currentValue": "anthropic/claude-sonnet-4-5",
                "options": [
                    {
                        "value": "anthropic/claude-sonnet-4-5",
                        "name": "Claude Sonnet 4.5",
                        "_meta": { "contextWindow": 200000 }
                    }
                ]
            }
        ]);
        let (parsed, windows) = parse_config_options_with_windows(Some(&opts_json));
        assert_eq!(parsed.len(), 1);
        assert_eq!(windows.get("anthropic/claude-sonnet-4-5"), Some(&200_000));

        // 2. `_emu/usage` updates token + cost breakdown directly without JSONL polling
        apply_acp_method(
            &mut st,
            "_emu/usage",
            &json!({
                "sessionId": "s1",
                "step": {
                    "inputTokens": 500,
                    "outputTokens": 120,
                    "cacheReadTokens": 1000,
                    "cacheWriteTokens": 200,
                    "reasoningTokens": 80,
                    "totalTokens": 1900,
                    "contextTokens": 1900,
                    "contextWindow": 200000,
                    "costUsd": 0.012
                },
                "cumulative": {
                    "inputTokens": 500,
                    "outputTokens": 120,
                    "cacheReadTokens": 1000,
                    "cacheWriteTokens": 200,
                    "reasoningTokens": 80,
                    "totalTokens": 1900,
                    "contextTokens": 1900,
                    "contextWindow": 200000,
                    "costUsd": 0.012
                }
            }),
            None,
        );
        assert_eq!(st.usage.input_tokens, 500);
        assert_eq!(st.usage.cache_read_tokens, 1000);
        assert_eq!(st.usage.context_window, 200_000);
        assert!((st.usage.cost_usd - 0.012).abs() < 1e-6);

        // 3. `_emu/subagent/progress` and `_emu/irc` push directly without disk tailing or XML scraping
        apply_acp_method(
            &mut st,
            "_emu/subagent/progress",
            &json!({
                "sessionId": "s1",
                "subagentId": "worker-1",
                "title": "Audit tests",
                "role": "task",
                "model": "anthropic/claude-haiku-4-5",
                "status": "running",
                "isBackground": true,
                "currentTool": "grep",
                "recentSteps": [{ "callId": "c1", "toolName": "read", "label": "lib.rs", "status": "completed", "durationMs": 5 }],
                "outputPreview": "line1\nline2"
            }),
            None,
        );
        assert_eq!(st.subagents.len(), 1);
        assert_eq!(st.subagents[0].id, "worker-1");
        assert_eq!(st.subagents[0].current_tool.as_deref(), Some("grep"));

        apply_acp_method(
            &mut st,
            "_emu/irc",
            &json!({
                "sessionId": "s1",
                "messageId": "m1",
                "from": "worker-1",
                "to": "parent",
                "body": "Found 2 issues",
                "timestampMs": 123456
            }),
            None,
        );
        assert!(st.items.iter().any(|it| matches!(
            it,
            AgentTranscriptItem::Irc { from, to, body, .. }
            if from == "worker-1" && to == "parent" && body == "Found 2 issues"
        )));

        // 4. Shell interception + CLI handoff command for `emu`
        let launch = parse_agent_shell_invocation("emu --resume sess-42").expect("parse emu");
        assert_eq!(launch.agent, AgentKind::Emu);
        assert_eq!(launch.resume_session_id.as_deref(), Some("sess-42"));
        assert!(parse_agent_shell_invocation("emu doctor").is_none());
        assert!(parse_agent_shell_invocation("emu --tui").is_none());
        assert_eq!(
            build_agent_cli_command(AgentKind::Emu, None, Some("sess-42")),
            "emu --session sess-42"
        );
    }
}
