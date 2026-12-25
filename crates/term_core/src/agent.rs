use crate::activity::now_unix_ms;
use crate::emu_extensions::{
    enabled_emu_extension_paths_for_runtime, is_omp_only_extension_path, resolve_emu_extensions_dir,
};
use crate::persistence::{AgentHarnessSettings, AgentProtocolMode};
use crate::pi_runtime::{
    PiCompactionStatus, PiExtensionUiMethod, PiExtensionUiRequest, PiPromptReply, PiQueueKind,
    PiQueueMode, PiQueuedMessage, PiRetryStatus, PiThinkingLevel, TERMEMU_EMU_PROMPTS_FILE_ENV,
    TERMEMU_EMU_SETTINGS_FILE_ENV, format_pi_abort_bash_command, format_pi_bash_command,
    format_pi_compact_command, format_pi_extension_ui_response,
    format_pi_follow_up_command_with_images, format_pi_set_auto_compaction_command,
    format_pi_set_auto_retry_command, format_pi_set_follow_up_mode_command,
    format_pi_set_model_command, format_pi_set_steering_mode_command,
    format_pi_steer_command_with_images, format_pi_steer_subagent_command,
    format_pi_streaming_prompt_command_with_images, format_pi_subagent_subscription_command,
    format_pi_thinking_level_command, format_pi_turn_compact_command,
    format_pi_turn_prompt_command_with_images, is_omp_binary, omp_approval_mode_value,
    omp_service_tier_cli_value, parse_bang_bash_command, parse_pi_prompt_reply, parse_pi_rpc_value,
    parse_slash_compact_command, write_emu_prompts_overlay, write_emu_settings_overlay,
    write_omp_overlay_config,
};
use anyhow::{Context, Result};
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use uuid::Uuid;

/// Supported coding agent runtimes in TermEmu.
///
/// Defaults to [`AgentBackend::Omp`] (`omp`), with [`AgentBackend::Emu`] (`pi`) and all major
/// CLI + ACP coding agents available as first-class options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackend {
    #[default]
    Omp,
    Emu,
    ClaudeCode,
    Codex,
    GeminiCli,
    Antigravity,
    OpenCode,
}

impl<'de> Deserialize<'de> for AgentBackend {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "omp" | "" => Ok(Self::Omp),
            "emu" | "pi" => Ok(Self::Emu),
            "claude_code" | "claude" | "claude-code" => Ok(Self::ClaudeCode),
            "codex" => Ok(Self::Codex),
            "gemini_cli" | "gemini" | "gemini-cli" => Ok(Self::GeminiCli),
            "antigravity" | "agy" => Ok(Self::Antigravity),
            "opencode" | "open_code" | "open-code" => Ok(Self::OpenCode),
            other => Err(serde::de::Error::unknown_variant(
                other,
                &[
                    "omp",
                    "emu",
                    "pi",
                    "claude_code",
                    "codex",
                    "gemini_cli",
                    "antigravity",
                    "opencode",
                ],
            )),
        }
    }
}

impl AgentBackend {
    pub const ALL: &[Self] = &[
        Self::Omp,
        Self::Emu,
        Self::ClaudeCode,
        Self::Codex,
        Self::GeminiCli,
        Self::Antigravity,
        Self::OpenCode,
    ];

    /// User-facing runtimes exposed in pickers, menus, and Settings Studio.
    pub const ENABLED: &[Self] = Self::ALL;

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Omp => "OMP",
            Self::Emu => "Emu",
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::GeminiCli => "Gemini CLI",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn binary_name(self) -> &'static str {
        match self {
            Self::Omp => "omp",
            Self::Emu => "pi",
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::GeminiCli => "gemini",
            Self::Antigravity => "agy",
            Self::OpenCode => "opencode",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Omp => "OMP",
            Self::Emu => "Emu",
            Self::ClaudeCode => "Claude",
            Self::Codex => "Codex",
            Self::GeminiCli => "Gemini",
            Self::Antigravity => "Agy",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn hero_title(self) -> &'static str {
        self.display_name()
    }

    pub fn hero_tip(self) -> &'static str {
        match self {
            Self::Omp => "Vanilla OMP runtime — supports native RPC, ACP, and interactive Terminal TUI",
            Self::Emu => "Custom Emu harness (TermEmu extensions on Pi) — Enter steers mid-turn, Alt+Enter queues a follow-up",
            Self::ClaudeCode => "Claude Code — supports CLI stream-json, ACP (claude-code-acp), and Terminal TUI",
            Self::Codex => "OpenAI Codex — supports CLI JSON (`codex exec`), ACP (`codex-acp`), and Terminal TUI",
            Self::GeminiCli => "Gemini CLI — supports CLI stream-json, native ACP (`--experimental-acp`), and Terminal TUI",
            Self::Antigravity => "Antigravity (`agy`) — supports native ACP (`agy acp`), CLI stream-json, and Terminal TUI",
            Self::OpenCode => "OpenCode — supports native ACP (`opencode acp`), CLI JSON (`opencode run`), and Terminal TUI",
        }
    }

    /// Returns true for Pi / OMP runtimes that speak the native Pi RPC extension protocol.
    pub fn is_pi_family(self) -> bool {
        matches!(self, Self::Omp | Self::Emu)
    }

    /// Returns true when this backend supports standard ACP JSON-RPC 2.0 over stdio.
    pub fn supports_acp(self) -> bool {
        !matches!(self, Self::Emu)
    }

    /// Builds a shell-quoted command to launch this agent's native interactive CLI TUI inside a
    /// Terminal pane, resuming `session_id` when supported.
    pub fn interactive_terminal_command(
        self,
        binary_path: &Path,
        mode: AgentMode,
        session_id: Option<&str>,
    ) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut parts = vec![q(&binary_path.display().to_string())];
        let sid = session_id.map(str::trim).filter(|s| !s.is_empty());
        match self {
            Self::Omp => {
                if let Some(id) = sid {
                    parts.push("--resume".to_string());
                    parts.push(q(id));
                }
                if matches!(mode, AgentMode::Bypass) {
                    parts.push("--auto-approve".to_string());
                }
            }
            Self::Emu => {
                if let Some(id) = sid {
                    parts.push("--session-id".to_string());
                    parts.push(q(id));
                }
            }
            Self::ClaudeCode => {
                if let Some(id) = sid {
                    parts.push("--resume".to_string());
                    parts.push(q(id));
                }
                match mode {
                    AgentMode::Bypass => parts.push("--dangerously-skip-permissions".to_string()),
                    AgentMode::Plan => {
                        parts.push("--permission-mode".to_string());
                        parts.push("plan".to_string());
                    }
                    AgentMode::AcceptEdits => {
                        parts.push("--permission-mode".to_string());
                        parts.push("acceptEdits".to_string());
                    }
                    AgentMode::Auto => {}
                }
            }
            Self::Codex => {
                if matches!(mode, AgentMode::Bypass) {
                    parts.push("--full-auto".to_string());
                }
            }
            Self::GeminiCli => {
                if let Some(id) = sid {
                    parts.push("--resume".to_string());
                    parts.push(q(id));
                }
                if matches!(mode, AgentMode::Bypass) {
                    parts.push("--yolo".to_string());
                }
            }
            Self::Antigravity => {
                if let Some(id) = sid {
                    parts.push("--resume".to_string());
                    parts.push(q(id));
                }
                match mode {
                    AgentMode::Bypass => parts.push("--dangerously-skip-permissions".to_string()),
                    AgentMode::Plan => {
                        parts.push("--mode".to_string());
                        parts.push("plan".to_string());
                    }
                    AgentMode::AcceptEdits => {
                        parts.push("--mode".to_string());
                        parts.push("accept-edits".to_string());
                    }
                    AgentMode::Auto => {}
                }
            }
            Self::OpenCode => {
                if let Some(id) = sid {
                    parts.push("--session".to_string());
                    parts.push(q(id));
                }
            }
        }
        parts.join(" ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    #[default]
    Auto,
    AcceptEdits,
    Plan,
    Bypass,
}

impl AgentMode {
    pub const ALL: &[Self] = &[Self::Auto, Self::AcceptEdits, Self::Plan, Self::Bypass];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::AcceptEdits => "Accept Edits",
            Self::Plan => "Plan",
            Self::Bypass => "Bypass",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::AcceptEdits,
            Self::AcceptEdits => Self::Plan,
            Self::Plan => Self::Bypass,
            Self::Bypass => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentEffort {
    Low,
    #[default]
    Medium,
    High,
    XHigh,
}

impl AgentEffort {
    pub const ALL: &[Self] = &[Self::Low, Self::Medium, Self::High, Self::XHigh];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "XHigh",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::XHigh,
            Self::XHigh => Self::Low,
        }
    }
}

/// Concrete transport wire protocol selected for a given `(AgentBackend, AgentProtocolMode)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectiveAgentTransport {
    /// Bidirectional Pi / OMP JSON-RPC (`--mode rpc`).
    PiRpc,
    /// Standard Agent Client Protocol JSON-RPC 2.0 over stdio (`initialize` -> `session/new` -> `session/prompt`).
    Acp,
    /// Headless CLI JSON / stream-json output per turn.
    CliJson,
}

impl EffectiveAgentTransport {
    pub fn short_badge(self) -> &'static str {
        match self {
            Self::PiRpc => "RPC",
            Self::Acp => "ACP",
            Self::CliJson => "CLI",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectedAgent {
    pub backend: AgentBackend,
    pub binary_path: Option<PathBuf>,
    pub acp_available: bool,
}

impl DetectedAgent {
    pub fn is_installed(&self) -> bool {
        self.binary_path.is_some() || self.acp_available
    }
}

fn agent_search_dirs() -> Vec<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(path_env) = std::env::var("PATH") {
        search_dirs.extend(std::env::split_paths(&path_env));
    }
    if let Some(home) = dirs::home_dir() {
        search_dirs.push(home.join(".local/bin"));
        search_dirs.push(home.join(".bun/bin"));
        search_dirs.push(home.join(".cargo/bin"));
        search_dirs.push(home.join(".npm-global/bin"));
        search_dirs.push(home.join(".opencode/bin"));
        search_dirs.push(home.join("Library/Application Support/Tern/omp/bin"));
    }
    search_dirs.push(PathBuf::from("/opt/homebrew/bin"));
    search_dirs.push(PathBuf::from("/usr/local/bin"));
    search_dirs
}

fn resolve_binary_in_dirs(names: &[&str], search_dirs: &[PathBuf]) -> Option<PathBuf> {
    for bin in names {
        for dir in search_dirs {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolves the CLI binary for `backend` across `$PATH` plus standard macOS install locations
/// (`~/.local/bin`, `~/.bun/bin`, `~/Library/Application Support/Tern/omp/bin`, `/opt/homebrew/bin`,
/// `/usr/local/bin`) so GUI launches always find installed coding agents.
pub fn resolve_agent_binary(backend: AgentBackend) -> Option<PathBuf> {
    let search_dirs = agent_search_dirs();
    let names: &[&str] = match backend {
        AgentBackend::Omp => &["omp"],
        AgentBackend::Emu => &["pi", "omp"],
        AgentBackend::ClaudeCode => &["claude"],
        AgentBackend::Codex => &["codex"],
        AgentBackend::GeminiCli => &["gemini"],
        AgentBackend::Antigravity => &["agy"],
        AgentBackend::OpenCode => &["opencode"],
    };
    resolve_binary_in_dirs(names, &search_dirs)
}

fn expand_leading_tilde_with_home(raw: &str, home_dir: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

fn expand_leading_tilde(raw: &str) -> PathBuf {
    let home = dirs::home_dir();
    expand_leading_tilde_with_home(raw, home.as_deref())
}

/// Resolves the agent CLI binary honoring configured custom binary overrides
/// (`custom_omp_binary` for OMP, `custom_pi_binary` for Emu) with safe `~/` expansion before
/// falling back to [`resolve_agent_binary`].
pub fn resolve_agent_binary_with_config(
    backend: AgentBackend,
    config: &AgentHarnessSettings,
) -> Option<PathBuf> {
    let overrides: &[Option<&str>] = match backend {
        AgentBackend::Omp => &[config.custom_omp_binary.as_deref()],
        AgentBackend::Emu => &[
            config.custom_pi_binary.as_deref(),
            config.custom_omp_binary.as_deref(),
        ],
        _ => &[],
    };
    for raw in overrides
        .iter()
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let expanded = expand_leading_tilde(raw);
        if expanded.is_file() {
            return Some(expanded);
        }
    }
    resolve_agent_binary(backend)
}

/// Resolves the ACP stdio server executable and base arguments for `backend`.
/// Returns `(program_path, base_args)` when an ACP transport is available locally.
pub fn resolve_acp_command(
    backend: AgentBackend,
    config: &AgentHarnessSettings,
) -> Option<(PathBuf, Vec<String>)> {
    let search_dirs = agent_search_dirs();
    match backend {
        AgentBackend::Omp => {
            let bin = resolve_agent_binary_with_config(AgentBackend::Omp, config)?;
            Some((bin, vec!["--mode".to_string(), "acp".to_string()]))
        }
        AgentBackend::Emu => {
            // Stock `pi` does not expose `--mode acp`; only an `omp` binary fallback does.
            let bin = resolve_agent_binary_with_config(AgentBackend::Emu, config)?;
            if is_omp_binary(&bin) {
                Some((bin, vec!["--mode".to_string(), "acp".to_string()]))
            } else {
                None
            }
        }
        AgentBackend::ClaudeCode => {
            if let Some(bin) = resolve_binary_in_dirs(&["claude-code-acp"], &search_dirs) {
                Some((bin, Vec::new()))
            } else if resolve_agent_binary(AgentBackend::ClaudeCode).is_some()
                && let Some(npx) = resolve_binary_in_dirs(&["npx"], &search_dirs)
            {
                Some((
                    npx,
                    vec![
                        "-y".to_string(),
                        "@zed-industries/claude-code-acp".to_string(),
                    ],
                ))
            } else {
                None
            }
        }
        AgentBackend::Codex => {
            if let Some(bin) = resolve_binary_in_dirs(&["codex-acp"], &search_dirs) {
                Some((bin, Vec::new()))
            } else if resolve_agent_binary(AgentBackend::Codex).is_some()
                && let Some(npx) = resolve_binary_in_dirs(&["npx"], &search_dirs)
            {
                Some((
                    npx,
                    vec!["-y".to_string(), "@zed-industries/codex-acp".to_string()],
                ))
            } else {
                None
            }
        }
        AgentBackend::GeminiCli => {
            let bin = resolve_agent_binary(AgentBackend::GeminiCli)?;
            Some((bin, vec!["--experimental-acp".to_string()]))
        }
        AgentBackend::Antigravity => {
            let bin = resolve_agent_binary(AgentBackend::Antigravity)?;
            Some((bin, vec!["acp".to_string()]))
        }
        AgentBackend::OpenCode => {
            let bin = resolve_agent_binary(AgentBackend::OpenCode)?;
            Some((bin, vec!["acp".to_string()]))
        }
    }
}

/// Determines the concrete wire transport for `(backend, protocol_mode)`.
pub fn resolve_effective_transport(
    backend: AgentBackend,
    protocol_mode: AgentProtocolMode,
    config: &AgentHarnessSettings,
) -> EffectiveAgentTransport {
    match protocol_mode {
        AgentProtocolMode::JsonStream => EffectiveAgentTransport::CliJson,
        AgentProtocolMode::Acp => match backend {
            AgentBackend::Emu => {
                if resolve_agent_binary_with_config(AgentBackend::Emu, config)
                    .as_deref()
                    .is_some_and(is_omp_binary)
                {
                    EffectiveAgentTransport::Acp
                } else {
                    EffectiveAgentTransport::PiRpc
                }
            }
            _ => EffectiveAgentTransport::Acp,
        },
        AgentProtocolMode::Auto => match backend {
            AgentBackend::Omp | AgentBackend::Emu => EffectiveAgentTransport::PiRpc,
            AgentBackend::Antigravity | AgentBackend::GeminiCli | AgentBackend::OpenCode => {
                EffectiveAgentTransport::Acp
            }
            AgentBackend::ClaudeCode => {
                let search_dirs = agent_search_dirs();
                if resolve_binary_in_dirs(&["claude-code-acp"], &search_dirs).is_some() {
                    EffectiveAgentTransport::Acp
                } else {
                    EffectiveAgentTransport::CliJson
                }
            }
            AgentBackend::Codex => {
                let search_dirs = agent_search_dirs();
                if resolve_binary_in_dirs(&["codex-acp"], &search_dirs).is_some() {
                    EffectiveAgentTransport::Acp
                } else {
                    EffectiveAgentTransport::CliJson
                }
            }
        },
    }
}

pub fn detect_available_backends() -> Vec<DetectedAgent> {
    detect_available_backends_with_config(&AgentHarnessSettings::default())
}

pub fn detect_available_backends_with_config(config: &AgentHarnessSettings) -> Vec<DetectedAgent> {
    AgentBackend::ALL
        .iter()
        .copied()
        .map(|backend| DetectedAgent {
            backend,
            binary_path: resolve_agent_binary_with_config(backend, config),
            acp_available: resolve_acp_command(backend, config).is_some(),
        })
        .collect()
}

/// Selects the default backend for new agent sessions (OMP by default).
pub fn resolve_default_backend(config: &AgentHarnessSettings) -> AgentBackend {
    config.default_backend
}

/// Safely tokenizes extra CLI flags (space-separated words with single/double quote support and
/// backslash escapes) into argument strings suitable for direct `Command::args` execution without
/// invoking a shell.
pub fn tokenize_cli_flags(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            in_token = true;
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
                in_token = true;
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => {
                    current.push(ch);
                    in_token = true;
                }
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                in_token = true;
            }
            '\'' => {
                in_single = true;
                in_token = true;
            }
            '"' => {
                in_double = true;
                in_token = true;
            }
            c if c.is_whitespace() => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                current.push(ch);
                in_token = true;
            }
        }
    }

    if in_token {
        args.push(current);
    }

    args
}

/// Parsed result when a user invokes a coding agent CLI directly from a terminal prompt
/// (e.g. `claude`, `claude "fix tests"`, `agy`, `codex`, `gemini`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedAgentCommand {
    pub backend: AgentBackend,
    pub initial_prompt: Option<String>,
}

/// Parses a bare shell command (already without prompt prefix) into an interactive coding
/// agent launch, returning `None` for flags (`--version`, `-h`), management subcommands
/// (`doctor`, `auth`, `mcp`, `exec`), escaped invocations (`\claude`), or shell pipelines.
pub fn parse_raw_agent_command(raw: &str) -> Option<DetectedAgentCommand> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Do not intercept shell pipelines, redirections, or command chains outside quotes.
    if has_unquoted_shell_operator(trimmed) {
        return None;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let first_token = parts.next()?;
    let rest = parts.next().map(str::trim).unwrap_or("");

    let backend = match first_token {
        "omp" => AgentBackend::Omp,
        "emu" | "pi" => AgentBackend::Emu,
        "claude" => AgentBackend::ClaudeCode,
        "codex" => AgentBackend::Codex,
        "gemini" => AgentBackend::GeminiCli,
        "agy" => AgentBackend::Antigravity,
        "opencode" => AgentBackend::OpenCode,
        _ => return None,
    };

    if rest.is_empty() {
        return Some(DetectedAgentCommand {
            backend,
            initial_prompt: None,
        });
    }

    // Let CLI flags and management subcommands execute directly in the shell.
    if rest.starts_with('-') {
        return None;
    }
    let first_arg = rest.split_whitespace().next().unwrap_or("");
    if matches!(
        first_arg,
        "doctor"
            | "update"
            | "upgrade"
            | "auth"
            | "login"
            | "logout"
            | "mcp"
            | "config"
            | "plugin"
            | "plugins"
            | "install"
            | "uninstall"
            | "help"
            | "version"
            | "acp"
            | "exec"
            | "setup-token"
            | "migrate-installer"
    ) {
        return None;
    }

    let prompt = strip_balanced_quotes(rest).trim().to_string();
    Some(DetectedAgentCommand {
        backend,
        initial_prompt: if prompt.is_empty() { None } else { Some(prompt) },
    })
}

/// Inspects a full terminal cursor line (which may include a shell prompt prefix like
/// `user@host repo % claude` or `❯ claude "fix tests"`) and detects an interactive coding
/// agent launch.
pub fn parse_agent_shell_command(cursor_line: &str) -> Option<DetectedAgentCommand> {
    let trimmed = cursor_line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Direct match when command starts at column 0 (e.g. multi-line prompt).
    if let Some(cmd) = parse_raw_agent_command(trimmed) {
        return Some(cmd);
    }

    // Strip standard shell prompt prefixes (stopping before any quote so `$ ` inside
    // a prompt string argument is never mistaken for a shell prompt).
    let scan_end = trimmed.find(['"', '\'']).unwrap_or(trimmed.len());
    let head = &trimmed[..scan_end];

    let prompt_markers = ["% ", "$ ", "# ", "❯ ", "λ ", "» ", "✗ ", "✓ "];
    if let Some(split_pos) = prompt_markers
        .iter()
        .filter_map(|marker| head.rfind(marker).map(|idx| idx + marker.len()))
        .max()
    {
        return parse_raw_agent_command(&trimmed[split_pos..]);
    }

    // Fallback for prompts ending in `> ` (only when no other command precedes it).
    if let Some(idx) = head.rfind("> ") {
        let before = head[..idx].trim();
        if !before.contains(' ') {
            return parse_raw_agent_command(&trimmed[idx + 2..]);
        }
    }

    None
}

fn has_unquoted_shell_operator(input: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if !in_single
            && !in_double
            && matches!(ch, '|' | '&' | ';' | '>' | '<' | '`')
        {
            return true;
        }
    }
    false
}

fn strip_balanced_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

pub fn default_installed_backend() -> AgentBackend {
    if resolve_agent_binary(AgentBackend::Omp).is_some() {
        return AgentBackend::Omp;
    }
    AgentBackend::ALL
        .iter()
        .copied()
        .find(|&b| resolve_agent_binary(b).is_some())
        .unwrap_or(AgentBackend::Omp)
}

/// Deterministic fun two-word codename for an Emu agent session tab in the sidebar
/// (e.g. `"Velvet Emu"`, `"Cobalt Otter"`, `"Solar Kiwi"`).
pub fn fun_agent_session_name(seed: u64) -> String {
    const ADJECTIVES: [&str; 32] = [
        "Velvet", "Cobalt", "Solar", "Amber", "Crisp", "Mint", "Pixel", "Lunar",
        "Coral", "Swift", "Misty", "Indigo", "Brisk", "Golden", "Clover", "Nimble",
        "Copper", "Breezy", "Quartz", "Maple", "Saffron", "Pebble", "Starry", "Cedar",
        "Topaz", "Bramble", "Silver", "Mossy", "Dappled", "Plucky", "Tawny", "Spruce",
    ];
    const ANIMALS: [&str; 32] = [
        "Emu", "Otter", "Kiwi", "Finch", "Lynx", "Puffin", "Crane", "Wren",
        "Fox", "Badger", "Heron", "Gecko", "Panda", "Robin", "Stoat", "Ferret",
        "Quail", "Newt", "Tapir", "Osprey", "Marmot", "Ibis", "Koala", "Plover",
        "Lemur", "Marten", "Swift", "Lark", "Capy", "Macaw", "Bongo", "Pika",
    ];
    // SplitMix64 finalizer for crisp distribution even on sequential or UUID-derived seeds.
    let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let adj = ADJECTIVES[(x as usize) % ADJECTIVES.len()];
    let animal = ANIMALS[((x >> 8) as usize) % ANIMALS.len()];
    format!("{adj} {animal}")
}

pub const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;
const MAX_INLINE_DIFF_LINES: usize = 200;
const MAX_INLINE_DIFF_LINE_CHARS: usize = 512;
const MAX_CONFIG_READ_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    Bash,
    Edit,
    Read,
    Search,
    Web,
    Mcp,
    Subagent,
    Plan,
    #[default]
    Other,
}

impl ToolCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bash => "Shell",
            Self::Edit => "Edit",
            Self::Read => "Read",
            Self::Search => "Search",
            Self::Web => "Web",
            Self::Mcp => "MCP",
            Self::Subagent => "Subagent",
            Self::Plan => "Plan",
            Self::Other => "Tool",
        }
    }
}

/// Classifies an agent tool name into a typed `ToolCategory`.
pub fn classify_tool_category(name: &str) -> ToolCategory {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return ToolCategory::Other;
    }

    // Check MCP prefixes first so `mcp__web__fetch` stays `Mcp`.
    if lower.starts_with("mcp__")
        || lower.starts_with("mcp_")
        || lower == "mcp"
        || lower.contains("mcp_tool")
    {
        return ToolCategory::Mcp;
    }

    // Check Plan tools before Edit so `todowrite` does not match `write`.
    if matches!(
        lower.as_str(),
        "todowrite"
            | "todo_write"
            | "todo"
            | "todoread"
            | "todo_read"
            | "plan"
            | "plan_update"
            | "taskcreate"
            | "task_create"
            | "taskupdate"
            | "task_update"
            | "tasklist"
            | "task_list"
            | "taskget"
            | "task_get"
            | "enterplanmode"
            | "exitplanmode"
    ) {
        return ToolCategory::Plan;
    }

    if matches!(
        lower.as_str(),
        "task" | "agent" | "subagent" | "dispatch_agent" | "spawn_agent" | "subagent_task"
    ) {
        return ToolCategory::Subagent;
    }

    if matches!(
        lower.as_str(),
        "bash"
            | "shell"
            | "run_command"
            | "execute"
            | "exec"
            | "command_execution"
            | "terminal"
            | "sh"
            | "zsh"
    ) {
        return ToolCategory::Bash;
    }

    if matches!(
        lower.as_str(),
        "edit"
            | "multiedit"
            | "multi_edit"
            | "write"
            | "write_file"
            | "edit_file"
            | "edit_files"
            | "apply_patch"
            | "notebookedit"
            | "notebook_edit"
            | "patch"
            | "str_replace"
            | "create_file"
            | "delete_file"
            | "file_change"
    ) {
        return ToolCategory::Edit;
    }

    if matches!(
        lower.as_str(),
        "read" | "read_file" | "view_file" | "view" | "cat" | "ls" | "list_dir" | "list_directory"
    ) {
        return ToolCategory::Read;
    }

    if matches!(
        lower.as_str(),
        "grep"
            | "glob"
            | "search"
            | "find"
            | "find_files"
            | "ripgrep"
            | "rg"
            | "grep_search"
            | "find_by_name"
            | "code_search"
    ) {
        return ToolCategory::Search;
    }

    if matches!(
        lower.as_str(),
        "web_search"
            | "websearch"
            | "web_fetch"
            | "webfetch"
            | "fetch"
            | "fetch_url"
            | "read_url_content"
            | "http"
            | "browser"
    ) {
        return ToolCategory::Web;
    }

    // Substring fallbacks for tool aliases (ordered to avoid false matches).
    if lower.contains("subagent") {
        return ToolCategory::Subagent;
    }
    if lower.contains("todo") || lower.contains("plan") {
        return ToolCategory::Plan;
    }
    if lower.contains("web") || lower.contains("fetch") || lower.contains("url") {
        return ToolCategory::Web;
    }
    if lower.contains("bash") || lower.contains("shell") || lower.contains("command") {
        return ToolCategory::Bash;
    }
    if lower.contains("edit") || lower.contains("write") || lower.contains("patch") {
        return ToolCategory::Edit;
    }
    if lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("search")
        || lower.contains("find")
    {
        return ToolCategory::Search;
    }
    if lower.contains("read") || lower.contains("view") {
        return ToolCategory::Read;
    }

    ToolCategory::Other
}

fn classify_acp_tool_kind(kind: Option<&str>, name: &str) -> ToolCategory {
    if let Some(k) = kind {
        match k.trim().to_ascii_lowercase().as_str() {
            "execute" | "shell" | "bash" | "command" => return ToolCategory::Bash,
            "edit" | "write" | "delete" | "move" => return ToolCategory::Edit,
            "read" => return ToolCategory::Read,
            "search" | "find" => return ToolCategory::Search,
            "fetch" | "web" => return ToolCategory::Web,
            "mcp" => return ToolCategory::Mcp,
            "subagent" | "agent" => return ToolCategory::Subagent,
            "plan" => return ToolCategory::Plan,
            _ => {}
        }
    }
    classify_tool_category(name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInlineDiff {
    pub path: String,
    pub additions: usize,
    pub deletions: usize,
    pub unified_diff: String,
}

fn truncate_diff_line(line: &str) -> Cow<'_, str> {
    let mut chars = line.char_indices();
    if let Some((byte_idx, _)) = chars.nth(MAX_INLINE_DIFF_LINE_CHARS) {
        let mut out = String::with_capacity(byte_idx + 3);
        out.push_str(&line[..byte_idx]);
        out.push('…');
        Cow::Owned(out)
    } else {
        Cow::Borrowed(line)
    }
}

/// Generates a clean, bounded unified diff between `old_text` and `new_text` with context lines
/// and exact addition/deletion line counts.
pub fn build_inline_diff(path: &str, old_text: &str, new_text: &str) -> ToolInlineDiff {
    let old_lines: Vec<&str> = if old_text.is_empty() {
        Vec::new()
    } else {
        old_text.lines().collect()
    };
    let new_lines: Vec<&str> = if new_text.is_empty() {
        Vec::new()
    } else {
        new_text.lines().collect()
    };

    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0usize;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_change_end = old_lines.len() - suffix;
    let new_change_end = new_lines.len() - suffix;
    let deletions = old_change_end.saturating_sub(prefix);
    let additions = new_change_end.saturating_sub(prefix);

    if additions == 0 && deletions == 0 {
        return ToolInlineDiff {
            path: path.to_string(),
            additions: 0,
            deletions: 0,
            unified_diff: String::new(),
        };
    }

    const CONTEXT: usize = 3;
    let ctx_start = prefix.saturating_sub(CONTEXT);
    let old_ctx_end = (old_change_end + CONTEXT).min(old_lines.len());
    let new_ctx_end = (new_change_end + CONTEXT).min(new_lines.len());

    let old_count = old_ctx_end.saturating_sub(ctx_start);
    let new_count = new_ctx_end.saturating_sub(ctx_start);
    let old_start = if old_count == 0 { 0 } else { ctx_start + 1 };
    let new_start = if new_count == 0 { 0 } else { ctx_start + 1 };

    let ctx_before = prefix.saturating_sub(ctx_start);
    let ctx_after = old_ctx_end.saturating_sub(old_change_end);
    let total_body_lines = ctx_before
        .saturating_add(deletions)
        .saturating_add(additions)
        .saturating_add(ctx_after);

    let capped_body = total_body_lines.min(MAX_INLINE_DIFF_LINES);
    let mut diff_lines: Vec<String> = Vec::with_capacity(
        3 + capped_body + usize::from(total_body_lines > MAX_INLINE_DIFF_LINES),
    );
    diff_lines.push(format!("--- a/{path}"));
    diff_lines.push(format!("+++ b/{path}"));
    diff_lines.push(format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
    ));

    let mut emitted = 0usize;
    for line in &old_lines[ctx_start..prefix] {
        if emitted >= MAX_INLINE_DIFF_LINES {
            break;
        }
        diff_lines.push(format!(" {}", truncate_diff_line(line)));
        emitted += 1;
    }
    for line in &old_lines[prefix..old_change_end] {
        if emitted >= MAX_INLINE_DIFF_LINES {
            break;
        }
        diff_lines.push(format!("-{}", truncate_diff_line(line)));
        emitted += 1;
    }
    for line in &new_lines[prefix..new_change_end] {
        if emitted >= MAX_INLINE_DIFF_LINES {
            break;
        }
        diff_lines.push(format!("+{}", truncate_diff_line(line)));
        emitted += 1;
    }
    for line in &old_lines[old_change_end..old_ctx_end] {
        if emitted >= MAX_INLINE_DIFF_LINES {
            break;
        }
        diff_lines.push(format!(" {}", truncate_diff_line(line)));
        emitted += 1;
    }

    if total_body_lines > MAX_INLINE_DIFF_LINES {
        let omitted = total_body_lines - MAX_INLINE_DIFF_LINES;
        diff_lines.push(format!("... ({omitted} more lines truncated)"));
    }

    ToolInlineDiff {
        path: path.to_string(),
        additions,
        deletions,
        unified_diff: diff_lines.join("\n"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub label: String,
    pub status: PlanStepStatus,
}

fn parse_plan_step_status(raw: &str) -> PlanStepStatus {
    match raw.trim().to_ascii_lowercase().as_str() {
        "completed" | "done" | "finished" | "succeeded" | "complete" => PlanStepStatus::Completed,
        "in_progress" | "in-progress" | "inprogress" | "running" | "active" | "working" => {
            PlanStepStatus::InProgress
        }
        "skipped" | "cancelled" | "canceled" | "aborted" | "abandoned" | "deleted" => {
            PlanStepStatus::Skipped
        }
        _ => PlanStepStatus::Pending,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AgentTokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub context_window: u64,
    pub cost_usd: f64,
}

impl AgentTokenUsage {
    pub fn total_context_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
            .saturating_add(self.output_tokens)
    }

    pub fn context_ratio(&self) -> f32 {
        let window = if self.context_window == 0 {
            DEFAULT_CONTEXT_WINDOW
        } else {
            self.context_window
        };
        if window == 0 {
            return 0.0;
        }
        ((self.total_context_tokens() as f64) / (window as f64)).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPermissionOption {
    pub option_id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPermissionPrompt {
    pub id: String,
    #[serde(default)]
    pub rpc_id: Option<Value>,
    pub tool_name: String,
    pub summary: String,
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AgentPermissionOption>,
    pub resolved: Option<String>,
}

const MAX_WORKER_OUTPUT_LOG_BYTES: usize = 64 * 1024;
const MAX_WORKER_STEPS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentWorkerKind {
    #[default]
    Subagent,
    BackgroundJob,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentWorkerStep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    pub label: String,
    pub status: ToolCallStatus,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentSubagentSummary {
    pub id: String,
    pub role: String,
    pub status: ToolCallStatus,
    pub preview: Option<String>,
    #[serde(default)]
    pub kind: AgentWorkerKind,
    #[serde(default)]
    pub parent_tool_call_id: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub started_ms: u64,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub step_count: u32,
    #[serde(default)]
    pub context_pct: Option<u8>,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub tokens_used: Option<u64>,
    #[serde(default)]
    pub current_tool: Option<String>,
    #[serde(default)]
    pub current_tool_failed: bool,
    #[serde(default)]
    pub metric_headline: Option<String>,
    #[serde(default)]
    pub progress_pct: Option<u8>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub thinking_text: String,
    #[serde(default)]
    pub output_log: String,
    #[serde(skip)]
    pub replace_output_log: bool,
    #[serde(default)]
    pub steps: Vec<AgentWorkerStep>,
    #[serde(default)]
    pub is_background: bool,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub log_path: Option<String>,
    #[serde(default)]
    pub bytes_written: Option<u64>,
    #[serde(default)]
    pub cwd: Option<String>,
}

impl AgentSubagentSummary {
    pub fn new(id: String, role: String, status: ToolCallStatus) -> Self {
        Self {
            id,
            role,
            status,
            preview: None,
            kind: AgentWorkerKind::Subagent,
            parent_tool_call_id: None,
            label: None,
            model: None,
            started_ms: 0,
            duration_ms: None,
            step_count: 0,
            context_pct: None,
            cost_usd: None,
            tokens_used: None,
            current_tool: None,
            current_tool_failed: false,
            metric_headline: None,
            progress_pct: None,
            prompt: None,
            thinking_text: String::new(),
            output_log: String::new(),
            replace_output_log: false,
            steps: Vec::new(),
            is_background: false,
            pid: None,
            exit_code: None,
            log_path: None,
            bytes_written: None,
            cwd: None,
        }
    }

    pub fn display_name(&self) -> &str {
        if let Some(lbl) = self.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return lbl;
        }
        let role = self.role.trim();
        if !role.is_empty() {
            return role;
        }
        self.id.as_str()
    }

    pub fn effective_duration_ms(&self, now_ms: u64) -> u64 {
        if let Some(dur) = self.duration_ms {
            return dur;
        }
        if self.started_ms > 0 {
            now_ms.saturating_sub(self.started_ms)
        } else {
            0
        }
    }
}

fn replace_bounded_worker_output(target: &mut String, snapshot: &str) {
    if snapshot.is_empty() {
        return;
    }
    target.clear();
    if snapshot.len() <= MAX_WORKER_OUTPUT_LOG_BYTES {
        target.push_str(snapshot);
    } else {
        let mut cut = snapshot.len() - MAX_WORKER_OUTPUT_LOG_BYTES;
        while cut < snapshot.len() && !snapshot.is_char_boundary(cut) {
            cut += 1;
        }
        target.push_str(&snapshot[cut..]);
    }
}

fn finalize_orphaned_running_workers(
    subagents: &mut [AgentSubagentSummary],
    now: u64,
    reason: &str,
) {
    for worker in subagents {
        if worker.status == ToolCallStatus::Running {
            worker.status = ToolCallStatus::Failed;
            if worker.duration_ms.is_none() && worker.started_ms > 0 {
                worker.duration_ms = Some(now.saturating_sub(worker.started_ms));
            }
            worker.current_tool = None;
            for step in &mut worker.steps {
                if step.status == ToolCallStatus::Running {
                    step.status = ToolCallStatus::Failed;
                }
            }
            if worker.output_log.trim().is_empty()
                && worker
                    .preview
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(|p| {
                        p.is_empty()
                            || p.eq_ignore_ascii_case("running")
                            || p.starts_with("running (")
                    })
            {
                worker.preview = Some(reason.to_string());
            }
        }
    }
}

fn append_bounded_worker_output(target: &mut String, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    if target.is_empty() {
        target.push_str(chunk);
    } else if target == chunk || target.starts_with(chunk) || target.ends_with(chunk) {
        return;
    } else if chunk.starts_with(target.as_str()) {
        // Cumulative snapshot that strictly extends the previous snapshot.
        target.clear();
        target.push_str(chunk);
    } else {
        // Handle sliding-window line snapshots (e.g. OMP `recentOutput[]` ticks) without duplicating lines.
        let existing_lines: Vec<&str> = target.lines().collect();
        let incoming_lines: Vec<&str> = chunk.lines().collect();
        let max_overlap = existing_lines.len().min(incoming_lines.len());
        let mut overlap = 0usize;
        for k in (1..=max_overlap).rev() {
            if existing_lines[existing_lines.len() - k..] == incoming_lines[..k] {
                overlap = k;
                break;
            }
        }
        if overlap > 0 {
            if overlap < incoming_lines.len() {
                for line in &incoming_lines[overlap..] {
                    if !target.ends_with('\n') {
                        target.push('\n');
                    }
                    target.push_str(line);
                }
            } else {
                return;
            }
        } else {
            if !target.ends_with('\n') && !chunk.starts_with('\n') {
                target.push('\n');
            }
            target.push_str(chunk);
        }
    }
    if target.len() > MAX_WORKER_OUTPUT_LOG_BYTES {
        let excess = target.len() - MAX_WORKER_OUTPUT_LOG_BYTES;
        let mut cut = excess;
        while cut < target.len() && !target.is_char_boundary(cut) {
            cut += 1;
        }
        target.drain(..cut);
    }
}

fn worker_step_same_key(a: &AgentWorkerStep, b: &AgentWorkerStep) -> bool {
    a.label.eq_ignore_ascii_case(&b.label)
        && a.detail.as_deref().map(str::trim) == b.detail.as_deref().map(str::trim)
}

fn push_bounded_worker_step(steps: &mut Vec<AgentWorkerStep>, step: AgentWorkerStep) {
    if let Some(id) = &step.call_id {
        if let Some(existing) = steps.iter_mut().find(|s| s.call_id.as_ref() == Some(id)) {
            if existing.status == ToolCallStatus::Running || step.status != ToolCallStatus::Running {
                *existing = step;
            }
            return;
        }
        steps.push(step);
    } else {
        merge_legacy_step(steps, step);
    }
    if steps.len() > MAX_WORKER_STEPS {
        let excess = steps.len() - MAX_WORKER_STEPS;
        steps.drain(..excess);
    }
}

fn merge_legacy_step(steps: &mut Vec<AgentWorkerStep>, step: AgentWorkerStep) {
    // 1. Update matching running step in place (transition Running -> Succeeded/Failed, or refresh Running tick).
    if let Some(existing) = steps.iter_mut().rev().find(|s| {
        s.call_id.is_none() && s.status == ToolCallStatus::Running
            && (worker_step_same_key(s, &step)
                || (step.status != ToolCallStatus::Running
                    && s.label.eq_ignore_ascii_case(&step.label)))
    }) {
        existing.status = step.status;
        if step.detail.as_deref().is_some_and(|d| !d.trim().is_empty()) {
            existing.detail = step.detail;
        }
        if step.timestamp_ms > 0 {
            existing.timestamp_ms = step.timestamp_ms;
        }
        return;
    }

    // 2. Deduplicate repeated snapshot entries (e.g. `recentTools[]` resent every second).
    if let Some(existing) = steps.iter_mut().rev().find(|s| {
        s.call_id.is_none() && worker_step_same_key(s, &step)
            && (s.status == step.status
                || (s.timestamp_ms > 0
                    && step.timestamp_ms > 0
                    && s.timestamp_ms == step.timestamp_ms))
    }) {
        if step.status != ToolCallStatus::Running {
            existing.status = step.status;
        }
        if step.timestamp_ms > 0 {
            existing.timestamp_ms = step.timestamp_ms;
        }
        return;
    }

    steps.push(step);
}

fn is_task_wrapper_text(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("Running agent ")
        || trimmed.starts_with("Background task ")
        || trimmed.starts_with("Dispatched ")
        || trimmed.starts_with("Launched background task")
}

fn is_generic_task_wrapper(summary: &AgentSubagentSummary) -> bool {
    let role_is_task = summary.role.trim().eq_ignore_ascii_case("task")
        || summary.role.trim().is_empty()
        || summary.role.trim().eq_ignore_ascii_case("subagent");
    let has_no_label = summary
        .label
        .as_deref()
        .is_none_or(|l| l.trim().is_empty() || l.trim().eq_ignore_ascii_case("task"));
    let has_no_prompt = summary
        .prompt
        .as_deref()
        .is_none_or(|p| p.trim().is_empty());
    let has_no_steps = summary.steps.is_empty() && summary.current_tool.is_none();
    let has_no_real_output = summary.output_log.trim().is_empty()
        || is_task_wrapper_text(&summary.output_log);
    role_is_task && has_no_label && has_no_prompt && has_no_steps && has_no_real_output
}

fn merge_worker_summary_fields(
    existing: &mut AgentSubagentSummary,
    update: AgentSubagentSummary,
    now_ms: u64,
) {
    existing.status = update.status;
    let update_is_shell = is_shell_or_python_tool(&update.role.trim().to_ascii_lowercase());
    let existing_is_shell = is_shell_or_python_tool(&existing.role.trim().to_ascii_lowercase());
    let update_role = update.role.trim();
    if (!update_role.is_empty()
        && update_role != "subagent"
        && update_role != "job"
        && update_role != "task")
        || (existing.role.trim().is_empty() && !update_role.is_empty())
    {
        existing.role = update.role;
    }
    // Never downgrade an existing Subagent to BackgroundJob; only upgrade BackgroundJob -> Subagent
    // when neither role is a shell/python tool (so backgrounded bash commands never become fake AI subagents).
    if update.kind == AgentWorkerKind::Subagent
        && existing.kind == AgentWorkerKind::BackgroundJob
        && !existing_is_shell
        && !update_is_shell
    {
        existing.kind = AgentWorkerKind::Subagent;
    }
    if existing.parent_tool_call_id.is_none() && update.parent_tool_call_id.is_some() {
        existing.parent_tool_call_id = update.parent_tool_call_id;
    }
    if let Some(new_label) = update
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let keep_existing_slug = existing
            .label
            .as_deref()
            .is_some_and(|cur| cur == existing.id && new_label != existing.id && new_label.contains(' '));
        if !keep_existing_slug {
            existing.label = Some(new_label.to_string());
        }
    }
    if update.model.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        existing.model = update.model;
    }
    if existing.started_ms == 0 && update.started_ms > 0 {
        existing.started_ms = update.started_ms;
    }
    if update.duration_ms.is_some() {
        existing.duration_ms = update.duration_ms;
    } else if update.status == ToolCallStatus::Running {
        existing.duration_ms = None;
    } else if existing.duration_ms.is_none() && existing.started_ms > 0 {
        existing.duration_ms = Some(now_ms.saturating_sub(existing.started_ms));
    }
    if update.step_count > 0 {
        existing.step_count = existing.step_count.max(update.step_count);
    }
    if update.context_pct.is_some() {
        existing.context_pct = update.context_pct;
    }
    if let Some(cost) = update.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
        existing.cost_usd = Some(match existing.cost_usd {
            Some(prev) if prev.is_finite() && prev > 0.0 => prev.max(cost),
            _ => cost,
        });
    }
    if let Some(tokens) = update.tokens_used.filter(|&t| t > 0) {
        existing.tokens_used = Some(existing.tokens_used.unwrap_or(0).max(tokens));
    }
    if update.current_tool.is_some() {
        existing.current_tool = update.current_tool;
        existing.current_tool_failed = update.current_tool_failed;
    } else if update.current_tool_failed {
        existing.current_tool_failed = true;
    } else if update.status != ToolCallStatus::Running || update.replace_output_log {
        existing.current_tool = None;
    }
    if update.metric_headline.is_some() {
        existing.metric_headline = update.metric_headline;
    }
    if update.progress_pct.is_some() {
        existing.progress_pct = update.progress_pct;
    }
    if update.prompt.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        existing.prompt = update.prompt;
    }
    if update.preview.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        existing.preview = update.preview;
    }
    if !update.thinking_text.is_empty() {
        append_bounded_worker_output(&mut existing.thinking_text, &update.thinking_text);
    }
    if !update.output_log.is_empty() {
        if update.replace_output_log || is_bg_launcher_boilerplate(&existing.output_log) {
            replace_bounded_worker_output(&mut existing.output_log, &update.output_log);
        } else {
            append_bounded_worker_output(&mut existing.output_log, &update.output_log);
        }
    }
    if !update.steps.is_empty() {
        for step in update.steps {
            push_bounded_worker_step(&mut existing.steps, step);
        }
        existing.step_count = existing.step_count.max(existing.steps.len() as u32);
    }
    if update.status != ToolCallStatus::Running {
        let terminal = if update.status == ToolCallStatus::Failed {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Succeeded
        };
        for step in &mut existing.steps {
            if step.status == ToolCallStatus::Running {
                step.status = terminal;
            }
        }
    }
    if update.is_background {
        existing.is_background = true;
    }
    if update.pid.is_some() {
        existing.pid = update.pid;
    }
    if update.exit_code.is_some() {
        existing.exit_code = update.exit_code;
    }
    if update
        .log_path
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        existing.log_path = update.log_path;
    }
    if let Some(bytes) = update.bytes_written {
        existing.bytes_written = Some(existing.bytes_written.unwrap_or(0).max(bytes));
    }
    if update.cwd.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        existing.cwd = update.cwd;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ToolCallMetadata {
    pub category: ToolCategory,
    pub duration_ms: Option<u64>,
    pub exit_code: Option<i32>,
    pub file_path: Option<String>,
    pub inline_diff: Option<ToolInlineDiff>,
    pub subagent_role: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AgentRunStatus {
    #[default]
    Idle,
    Running,
    Error(String),
}

/// Maximum supported size in bytes for a single image attachment (25 MiB).
pub const MAX_IMAGE_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;

/// A local image or screenshot attached to a user prompt turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentImageAttachment {
    pub path: PathBuf,
    pub mime_type: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub byte_len: u64,
}

/// Returns `true` when `path` has a supported image file extension (case-insensitive).
pub fn is_supported_image_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tiff" | "tif" | "heic"
    )
}

/// Maps a file path's extension (case-insensitive) to a canonical image MIME type,
/// defaulting to `"image/png"`.
pub fn mime_type_for_image_path(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return "image/png";
    };
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        "heic" => "image/heic",
        _ => "image/png",
    }
}

/// Zero-dependency RFC 4648 standard Base64 encoder (`+`, `/`, `=`).
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if bytes.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn attachments_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("term-emu")
        .join("attachments")
}

fn normalize_image_mime_type(mime_type: &str) -> String {
    let trimmed = mime_type.trim().to_ascii_lowercase();
    let base = trimmed.split(';').next().unwrap_or("").trim();
    match base {
        "image/png" => "image/png".to_string(),
        "image/jpeg" | "image/jpg" => "image/jpeg".to_string(),
        "image/webp" => "image/webp".to_string(),
        "image/gif" => "image/gif".to_string(),
        "image/bmp" | "image/x-ms-bmp" => "image/bmp".to_string(),
        "image/tiff" | "image/tif" => "image/tiff".to_string(),
        "image/heic" | "image/heif" => "image/heic".to_string(),
        other if other.starts_with("image/") => other.to_string(),
        _ => "image/png".to_string(),
    }
}

fn extension_for_image_mime_type(mime_type: &str) -> &'static str {
    match mime_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/heic" => "heic",
        _ => "png",
    }
}

fn short_attachment_uuid() -> String {
    Uuid::new_v4().simple().to_string().chars().take(8).collect()
}

fn convert_image_to_png_via_sips(src: &Path, dst: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let sips = Path::new("/usr/bin/sips");
        if !sips.is_file() {
            return false;
        }
        let status = Command::new(sips)
            .arg("-s")
            .arg("format")
            .arg("png")
            .arg(src)
            .arg("--out")
            .arg(dst)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(status, Ok(st) if st.success()) {
            let _ = std::fs::remove_file(dst);
            return false;
        }
        match std::fs::metadata(dst) {
            Ok(meta)
                if meta.is_file()
                    && meta.len() > 0
                    && meta.len() <= MAX_IMAGE_ATTACHMENT_BYTES =>
            {
                true
            }
            _ => {
                let _ = std::fs::remove_file(dst);
                false
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (src, dst);
        false
    }
}

fn attachment_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("screenshot.png")
        .to_string()
}

/// Persists pasted screenshot bytes into the local `term-emu/attachments` cache directory.
/// When `mime_type` is `"image/tiff"`, attempts conversion to PNG via `/usr/bin/sips` on macOS
/// and falls back cleanly to saving raw bytes if conversion is unavailable or fails.
pub fn save_pasted_screenshot_bytes(bytes: &[u8], mime_type: &str) -> Result<AgentImageAttachment> {
    if bytes.is_empty() {
        anyhow::bail!("Image attachment cannot be empty");
    }
    let byte_len = bytes.len() as u64;
    if byte_len > MAX_IMAGE_ATTACHMENT_BYTES {
        anyhow::bail!(
            "Image attachment exceeds maximum size of {} bytes ({} bytes provided)",
            MAX_IMAGE_ATTACHMENT_BYTES,
            byte_len
        );
    }

    let dir = attachments_cache_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create attachments directory {}", dir.display()))?;

    let normalized_mime = normalize_image_mime_type(mime_type);
    let unix_ms = now_unix_ms();
    let short_id = short_attachment_uuid();
    let ext = extension_for_image_mime_type(&normalized_mime);
    let raw_path = dir.join(format!("screenshot-{unix_ms}-{short_id}.{ext}"));

    std::fs::write(&raw_path, bytes)
        .with_context(|| format!("failed to write screenshot to {}", raw_path.display()))?;

    if normalized_mime == "image/tiff" {
        let png_path = dir.join(format!("screenshot-{unix_ms}-{short_id}.png"));
        if convert_image_to_png_via_sips(&raw_path, &png_path) {
            let _ = std::fs::remove_file(&raw_path);
            let final_path = std::fs::canonicalize(&png_path).unwrap_or(png_path);
            let final_len = std::fs::metadata(&final_path)
                .map(|m| m.len())
                .unwrap_or(byte_len);
            let file_name = attachment_file_name(&final_path);
            return Ok(AgentImageAttachment {
                path: final_path,
                mime_type: "image/png".to_string(),
                file_name,
                byte_len: final_len,
            });
        }
    }

    let final_path = std::fs::canonicalize(&raw_path).unwrap_or(raw_path);
    let file_name = attachment_file_name(&final_path);
    Ok(AgentImageAttachment {
        path: final_path,
        mime_type: normalized_mime,
        file_name,
        byte_len,
    })
}

/// Validates a local image file and prepares an [`AgentImageAttachment`] for agent dispatch.
/// Converts `.heic` and `.tiff`/`.tif` files to PNG in `term-emu/attachments` via `/usr/bin/sips`
/// when possible, falling back cleanly to the original file path if conversion fails.
pub fn prepare_image_attachment_from_path(path: &Path) -> Result<AgentImageAttachment> {
    let meta = std::fs::metadata(path)
        .with_context(|| format!("failed to inspect image file {}", path.display()))?;
    if !meta.is_file() {
        anyhow::bail!("Attachment path is not a regular file: {}", path.display());
    }
    let orig_len = meta.len();
    if orig_len == 0 {
        anyhow::bail!("Image file is empty: {}", path.display());
    }
    if orig_len > MAX_IMAGE_ATTACHMENT_BYTES {
        anyhow::bail!(
            "Image file exceeds maximum size of {} bytes ({} bytes): {}",
            MAX_IMAGE_ATTACHMENT_BYTES,
            orig_len,
            path.display()
        );
    }
    if !is_supported_image_path(path) {
        anyhow::bail!("Unsupported image file extension: {}", path.display());
    }

    let abs_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let orig_mime = mime_type_for_image_path(&abs_path);

    if matches!(orig_mime, "image/heic" | "image/tiff") {
        let dir = attachments_cache_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            let png_path = dir.join(format!(
                "screenshot-{}-{}.png",
                now_unix_ms(),
                short_attachment_uuid()
            ));
            if convert_image_to_png_via_sips(&abs_path, &png_path) {
                let final_path = std::fs::canonicalize(&png_path).unwrap_or(png_path);
                let final_len = std::fs::metadata(&final_path)
                    .map(|m| m.len())
                    .unwrap_or(orig_len);
                let file_name = attachment_file_name(&final_path);
                return Ok(AgentImageAttachment {
                    path: final_path,
                    mime_type: "image/png".to_string(),
                    file_name,
                    byte_len: final_len,
                });
            }
        }
    }

    let file_name = attachment_file_name(&abs_path);
    Ok(AgentImageAttachment {
        path: abs_path,
        mime_type: orig_mime.to_string(),
        file_name,
        byte_len: orig_len,
    })
}

/// Reads an image attachment from disk (bounded to 25 MiB) and encodes it as a Pi/OMP RPC
/// image object: `{"type":"image","data":"<base64>","mimeType":"<mime>"}`.
pub fn encode_attachment_for_rpc(attachment: &AgentImageAttachment) -> Option<Value> {
    let meta = std::fs::metadata(&attachment.path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_ATTACHMENT_BYTES {
        return None;
    }
    let bytes = std::fs::read(&attachment.path).ok()?;
    if bytes.is_empty() || (bytes.len() as u64) > MAX_IMAGE_ATTACHMENT_BYTES {
        return None;
    }
    let b64 = encode_base64(&bytes);
    let mime = if attachment.mime_type.trim().is_empty() {
        mime_type_for_image_path(&attachment.path).to_string()
    } else {
        normalize_image_mime_type(&attachment.mime_type)
    };
    Some(serde_json::json!({
        "type": "image",
        "data": b64,
        "mimeType": mime,
    }))
}

fn default_prompt_for_attachments(count: usize) -> &'static str {
    if count == 1 {
        "Analyze the attached image."
    } else {
        "Analyze the attached images."
    }
}

fn append_attachment_paths_to_prompt(
    base_prompt: &str,
    attachments: &[AgentImageAttachment],
) -> String {
    if attachments.is_empty() {
        return base_prompt.to_string();
    }
    let mut out = if base_prompt.trim().is_empty() {
        default_prompt_for_attachments(attachments.len()).to_string()
    } else {
        base_prompt.to_string()
    };
    for att in attachments {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("[Attached screenshot: {}]", att.path.display()));
    }
    out
}

fn prepare_pi_rpc_message_and_images(
    trimmed_text: &str,
    attachments: &[AgentImageAttachment],
) -> (String, Vec<Value>) {
    let mut rpc_images = Vec::new();
    let mut fallback_paths = Vec::new();
    for att in attachments {
        if let Some(encoded) = encode_attachment_for_rpc(att) {
            rpc_images.push(encoded);
        } else {
            fallback_paths.push(&att.path);
        }
    }
    let mut message = if trimmed_text.is_empty() && !attachments.is_empty() {
        default_prompt_for_attachments(attachments.len()).to_string()
    } else {
        trimmed_text.to_string()
    };
    for path in fallback_paths {
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        message.push_str(&format!("[Attached image: {}]", path.display()));
    }
    (message, rpc_images)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptItem {
    UserPrompt {
        id: Uuid,
        text: String,
        timestamp_ms: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AgentImageAttachment>,
    },
    Thinking {
        id: Uuid,
        text: String,
        collapsed: bool,
        started_ms: u64,
        duration_ms: Option<u64>,
    },
    AssistantText {
        id: Uuid,
        text: String,
    },
    ToolCall {
        id: Uuid,
        call_id: Option<String>,
        name: String,
        summary: String,
        input: String,
        output: Option<String>,
        status: ToolCallStatus,
        collapsed: bool,
        started_ms: u64,
        duration_ms: Option<u64>,
    },
    SystemNotice {
        id: Uuid,
        text: String,
        is_error: bool,
        #[serde(default)]
        is_info: bool,
    },
    /// Agent-to-agent message (omp IRC: `write agent://<id>`), rendered as a quiet chat row.
    IrcMessage {
        id: Uuid,
        from: String,
        #[serde(default)]
        to: Option<String>,
        body: String,
        /// `incoming` | `relay` | `autoreply` | `workpool` | `progress`
        channel: String,
        #[serde(default)]
        timestamp_ms: u64,
    },
}

impl TranscriptItem {
    pub fn id(&self) -> Uuid {
        match self {
            Self::UserPrompt { id, .. }
            | Self::Thinking { id, .. }
            | Self::AssistantText { id, .. }
            | Self::ToolCall { id, .. }
            | Self::IrcMessage { id, .. }
            | Self::SystemNotice { id, .. } => *id,
        }
    }

    /// Derives rich typed metadata (category, file path, inline diff, exit code, subagent role)
    /// from a `TranscriptItem::ToolCall` without requiring schema breakage on persisted history.
    pub fn tool_metadata(&self) -> Option<ToolCallMetadata> {
        let Self::ToolCall {
            name,
            input,
            output,
            duration_ms,
            ..
        } = self
        else {
            return None;
        };

        let category = classify_tool_category(name);
        let parsed_input = serde_json::from_str::<Value>(input).ok();
        let file_path = parsed_input.as_ref().and_then(extract_tool_file_path);
        let inline_diff = parsed_input
            .as_ref()
            .and_then(|val| extract_tool_inline_diff(name, val));
        let subagent_role = if category == ToolCategory::Subagent {
            parsed_input.as_ref().and_then(extract_subagent_role)
        } else {
            None
        };
        let exit_code = output.as_deref().and_then(extract_exit_code_from_text);

        Some(ToolCallMetadata {
            category,
            duration_ms: *duration_ms,
            exit_code,
            file_path,
            inline_diff,
            subagent_role,
        })
    }
}

/// An Emu extension that announced itself through `emu.ext.<id>` status frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmuExtensionStatus {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, Default)]
pub struct AgentTranscriptState {
    pub items: Vec<TranscriptItem>,
    pub status: AgentRunStatus,
    pub session_id: Option<String>,
    pub model_name: Option<String>,
    pub active_model: Option<String>,
    pub total_turns: u32,
    pub run_started_ms: Option<u64>,
    pub last_turn_duration_ms: Option<u64>,
    pub turn_durations_ms: HashMap<Uuid, u64>,
    pub last_activity_label: Option<String>,
    pub last_tokens_in: Option<u64>,
    pub last_tokens_out: Option<u64>,
    pub total_cost_usd: Option<f64>,
    pub context_window: Option<u64>,
    pub plan_steps: Vec<PlanStep>,
    pub token_usage: AgentTokenUsage,
    pub active_permissions: Vec<AgentPermissionPrompt>,
    pub subagents: Vec<AgentSubagentSummary>,
    /// Maps replaced launcher placeholder IDs (e.g. `call_bg_1` / `bash_bg_1`) to the live
    /// worker ID that took over (e.g. `bg-dccd9b` / `bash-pr`) so open inspectors follow seamlessly.
    pub worker_id_aliases: HashMap<String, String>,
    pub tool_metadata: HashMap<Uuid, ToolCallMetadata>,
    pub pi_ui_requests: Vec<PiExtensionUiRequest>,
    pub pi_compaction: Option<PiCompactionStatus>,
    pub pi_retry: Option<PiRetryStatus>,
    pub pi_queued: Vec<PiQueuedMessage>,
    pub pi_status_text: Option<String>,
    pub emu_extensions: Vec<EmuExtensionStatus>,
    /// Tracks whether the current turn step's assistant message cost was already
    /// accumulated on `message_end`, preventing double-counting on the matching `turn_end`.
    #[doc(hidden)]
    pub turn_step_assistant_cost_recorded: bool,
    /// Cumulative main-agent cost accumulated during the active turn so an initial
    /// `get_session_stats` sync reconciles cleanly without losing live deltas.
    #[doc(hidden)]
    pub current_turn_accumulated_cost_usd: f64,
    /// Non-terminal provider error captured from `message_end` / `turn_end` (`stopReason: "error"`
    /// / `errorMessage`); promoted to a fatal error on turn completion unless cleared by a
    /// subsequent retry or assistant output.
    #[doc(hidden)]
    pub pending_turn_error: Option<String>,
}

impl AgentTranscriptState {
    /// Resolves a worker ID (including replaced launcher tool call IDs) to the current active
    /// worker ID in `self.subagents`.
    pub fn resolve_worker_id<'a>(&'a self, id: &'a str) -> &'a str {
        let mut current = id;
        for _ in 0..4 {
            if let Some(next) = self.worker_id_aliases.get(current)
                && next.as_str() != current
            {
                current = next.as_str();
            } else {
                break;
            }
        }
        if self.subagents.iter().any(|w| w.id == current) {
            return current;
        }
        if let Some(child) = self
            .subagents
            .iter()
            .find(|w| w.parent_tool_call_id.as_deref() == Some(current))
        {
            return child.id.as_str();
        }
        current
    }

    /// Finds a worker by direct ID, alias, or `parent_tool_call_id`.
    pub fn find_worker(&self, id: &str) -> Option<&AgentSubagentSummary> {
        let resolved = self.resolve_worker_id(id);
        self.subagents.iter().find(|w| w.id == resolved)
    }

    /// Freezes the active turn's elapsed wall-clock duration at `now_ms` if it has not already
    /// been frozen, recording it on both `last_turn_duration_ms` and the latest assistant turn.
    pub fn freeze_turn_duration_at(&mut self, now_ms: u64) {
        if self.last_turn_duration_ms.is_none()
            && let Some(started_ms) = self.run_started_ms
        {
            let dur = now_ms.saturating_sub(started_ms);
            self.last_turn_duration_ms = Some(dur);
            if let Some(last_asst_id) = self.items.iter().rev().find_map(|item| match item {
                TranscriptItem::AssistantText { id, .. } => Some(*id),
                _ => None,
            }) {
                self.turn_durations_ms.entry(last_asst_id).or_insert(dur);
            }
        }
        for item in &mut self.items {
            if let TranscriptItem::Thinking {
                started_ms,
                duration_ms,
                ..
            } = item
                && duration_ms.is_none()
            {
                *duration_ms = Some(now_ms.saturating_sub(*started_ms));
            }
        }
        for sub in &mut self.subagents {
            // Detached background jobs and background subagents intentionally outlive a turn;
            // keep them running until they emit completion or the host process exits/stops.
            if sub.is_background && sub.status == ToolCallStatus::Running {
                continue;
            }
            if sub.status == ToolCallStatus::Running {
                sub.status = ToolCallStatus::Succeeded;
            }
            if sub.duration_ms.is_none() && sub.started_ms > 0 {
                sub.duration_ms = Some(now_ms.saturating_sub(sub.started_ms));
            }
            for step in &mut sub.steps {
                if step.status == ToolCallStatus::Running {
                    step.status = ToolCallStatus::Succeeded;
                }
            }
        }
    }

    /// Returns the live elapsed turn duration while running, or the frozen duration once complete.
    pub fn effective_turn_duration_ms(&self, now_ms: u64) -> Option<u64> {
        if matches!(self.status, AgentRunStatus::Running) {
            self.run_started_ms
                .map(|started| now_ms.saturating_sub(started))
        } else {
            self.last_turn_duration_ms
        }
    }

    /// Returns the frozen turn duration recorded for a specific `TranscriptItem::AssistantText`.
    pub fn turn_duration_for(&self, item_id: Uuid) -> Option<u64> {
        self.turn_durations_ms.get(&item_id).copied()
    }

    /// First unanswered dialog eligible to receive keyboard input in this view.
    pub fn pending_dialog(&self, dismissed: &HashSet<String>) -> Option<&PiExtensionUiRequest> {
        self.pi_ui_requests.iter().find(|r| {
            r.resolved.is_none() && !dismissed.contains(&r.id) && r.method.is_interactive_dialog()
        })
    }

    /// Returns stream-enriched metadata for a `TranscriptItem::ToolCall`, falling back to
    /// deterministic metadata derived directly from the transcript item.
    pub fn tool_metadata_for(&self, item_id: Uuid) -> Option<ToolCallMetadata> {
        if let Some(meta) = self.tool_metadata.get(&item_id) {
            return Some(meta.clone());
        }
        self.items
            .iter()
            .find(|item| item.id() == item_id)
            .and_then(TranscriptItem::tool_metadata)
    }

    /// Returns the total known cost (in USD) accumulated across all subagents and workers in this session.
    pub fn total_subagent_cost_usd(&self) -> f64 {
        self.subagents
            .iter()
            .filter_map(|s| s.cost_usd)
            .filter(|c| c.is_finite() && *c > 0.0)
            .sum()
    }

    /// Returns how many subagents/workers in this session reported a positive USD cost.
    pub fn costed_subagent_count(&self) -> usize {
        self.subagents
            .iter()
            .filter(|s| s.cost_usd.is_some_and(|c| c.is_finite() && c > 0.0))
            .count()
    }
}

/// Normalized streaming event emitted by any coding agent JSONL or JSON-RPC adapter.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentStreamEvent {
    SessionStarted {
        session_id: String,
        model: Option<String>,
    },
    ThinkingDelta(String),
    TextDelta(String),
    TextReplace(String),
    ToolStart {
        call_id: Option<String>,
        name: String,
        summary: String,
        input: String,
        category: ToolCategory,
        file_path: Option<String>,
        inline_diff: Option<ToolInlineDiff>,
        subagent_role: Option<String>,
    },
    ToolFinished {
        call_id: Option<String>,
        name: Option<String>,
        output: String,
        failed: bool,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
        inline_diff: Option<ToolInlineDiff>,
    },
    ToolCallStarted {
        call_id: Option<String>,
        name: String,
        category: ToolCategory,
        summary: String,
        input: String,
        file_path: Option<String>,
        inline_diff: Option<ToolInlineDiff>,
        subagent_role: Option<String>,
    },
    ToolCallFinished {
        call_id: Option<String>,
        name: Option<String>,
        output: String,
        failed: bool,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
        inline_diff: Option<ToolInlineDiff>,
    },
    /// Live stdout/stderr chunk from a direct `!` / `!!` RPC `bash` execution.
    BashOutputDelta {
        call_id: String,
        delta: String,
    },
    PlanUpdated(Vec<PlanStep>),
    PlanStepUpserted(PlanStep),
    Usage {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        cost_usd: Option<f64>,
        context_window: Option<u64>,
    },
    UsageUpdated(AgentTokenUsage),
    /// Resets per-step assistant cost deduplication at the start of each LLM step.
    TurnStepStarted,
    /// Incremental per-message USD cost emitted by `message_end` (assistant or toolResult)
    /// or `compaction_end`.
    MessageCostDelta {
        cost_usd: f64,
        is_tool_result: bool,
    },
    /// Authoritative cumulative session stats from `get_session_stats` RPC responses.
    SessionStatsSynced {
        total_cost_usd: Option<f64>,
        context_tokens: Option<u64>,
        context_window: Option<u64>,
        includes_subagents: bool,
    },
    PermissionRequested(AgentPermissionPrompt),
    SubagentUpdated(AgentSubagentSummary),
    SubagentProgress(AgentSubagentSummary),
    AgentStarted,
    PiExtensionUiRequested(PiExtensionUiRequest),
    PiExtensionUiCancelled(String),
    PiExtensionNotify {
        text: String,
        is_error: bool,
        is_info: bool,
    },
    EmuExtensionAnnounced(EmuExtensionStatus),
    PiCompactionUpdated(PiCompactionStatus),
    PiRetryUpdated(Option<PiRetryStatus>),
    PiStatusUpdated(Option<String>),
    Notice(String),
    /// Non-terminal provider error observed on `message_end` / `turn_end`; promoted to a visible
    /// error on turn completion unless cleared by a subsequent retry or assistant response.
    TurnErrorRecorded(String),
    Error(String),
    UserMessageInjected(String),
    IrcMessage {
        from: String,
        to: Option<String>,
        body: String,
        kind: String,
    },
    TurnComplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfigKind {
    PiSettings,
    OmpConfig,
    ClaudeSettings,
    Instructions,
    McpConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfigScope {
    Global,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredAgentConfig {
    pub label: String,
    pub path: PathBuf,
    pub kind: AgentConfigKind,
    pub scope: AgentConfigScope,
    pub exists: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentConfigDiscovery {
    pub entries: Vec<DiscoveredAgentConfig>,
    pub detected_model: Option<String>,
    pub detected_provider: Option<String>,
    pub hooks_count: usize,
    pub permissions_count: usize,
}

/// Scans standard global and project OMP, Claude Code, instruction, and MCP configuration paths
/// read-only (bounded to 64 KiB per file) and summarizes detected model/provider/hooks/rules.
pub fn discover_agent_configs(cwd: &Path) -> AgentConfigDiscovery {
    let home = dirs::home_dir();
    discover_agent_configs_with_home(cwd, home.as_deref())
}

/// Same as [`discover_agent_configs`], with an explicit home directory override for headless tests.
pub fn discover_agent_configs_with_home(
    cwd: &Path,
    home_dir: Option<&Path>,
) -> AgentConfigDiscovery {
    let mut candidates: Vec<(&str, PathBuf, AgentConfigKind, AgentConfigScope)> = Vec::new();
    if let Some(home) = home_dir {
        candidates.push((
            "Pi Global Settings",
            home.join(".pi/agent/settings.json"),
            AgentConfigKind::PiSettings,
            AgentConfigScope::Global,
        ));
    }
    candidates.push((
        "Pi Project Settings",
        cwd.join(".pi/settings.json"),
        AgentConfigKind::PiSettings,
        AgentConfigScope::Project,
    ));
    if let Some(home) = home_dir {
        candidates.push((
            "OMP Global Config",
            home.join(".omp/agent/config.yml"),
            AgentConfigKind::OmpConfig,
            AgentConfigScope::Global,
        ));
        candidates.push((
            "OMP Global Settings",
            home.join(".omp/agent/settings.json"),
            AgentConfigKind::OmpConfig,
            AgentConfigScope::Global,
        ));
    }
    candidates.push((
        "OMP Project Config",
        cwd.join(".omp/config.yml"),
        AgentConfigKind::OmpConfig,
        AgentConfigScope::Project,
    ));
    if let Some(home) = home_dir {
        candidates.push((
            "Claude Global Settings",
            home.join(".claude/settings.json"),
            AgentConfigKind::ClaudeSettings,
            AgentConfigScope::Global,
        ));
    }
    candidates.push((
        "Claude Project Settings",
        cwd.join(".claude/settings.json"),
        AgentConfigKind::ClaudeSettings,
        AgentConfigScope::Project,
    ));
    candidates.push((
        "CLAUDE.md",
        cwd.join("CLAUDE.md"),
        AgentConfigKind::Instructions,
        AgentConfigScope::Project,
    ));
    candidates.push((
        "AGENTS.md",
        cwd.join("AGENTS.md"),
        AgentConfigKind::Instructions,
        AgentConfigScope::Project,
    ));
    if let Some(home) = home_dir {
        candidates.push((
            "Global MCP Config",
            home.join(".mcp.json"),
            AgentConfigKind::McpConfig,
            AgentConfigScope::Global,
        ));
    }
    candidates.push((
        "Project MCP Config",
        cwd.join(".mcp.json"),
        AgentConfigKind::McpConfig,
        AgentConfigScope::Project,
    ));

    let mut discovery = AgentConfigDiscovery::default();
    let mut global_model: Option<String> = None;
    let mut global_provider: Option<String> = None;
    let mut project_model: Option<String> = None;
    let mut project_provider: Option<String> = None;
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for (label, path, kind, scope) in candidates {
        let dedup_key = std::fs::canonicalize(&path)
            .unwrap_or_else(|_| path.components().collect::<PathBuf>());
        if !seen_paths.insert(dedup_key) {
            continue;
        }
        let exists = path.is_file();
        if !exists {
            discovery.entries.push(DiscoveredAgentConfig {
                label: label.to_string(),
                path,
                kind,
                scope,
                exists: false,
                summary: "Not found".to_string(),
            });
            continue;
        }

        let Some(content) = read_bounded_utf8(&path, MAX_CONFIG_READ_BYTES) else {
            discovery.entries.push(DiscoveredAgentConfig {
                label: label.to_string(),
                path,
                kind,
                scope,
                exists: true,
                summary: "Unreadable".to_string(),
            });
            continue;
        };

        let (summary, model, provider, hooks, perms) = inspect_config_content(&path, kind, &content);
        discovery.hooks_count = discovery.hooks_count.saturating_add(hooks);
        discovery.permissions_count = discovery.permissions_count.saturating_add(perms);

        match scope {
            AgentConfigScope::Project => {
                if project_model.is_none() && model.is_some() {
                    project_model = model;
                }
                if project_provider.is_none() && provider.is_some() {
                    project_provider = provider;
                }
            }
            AgentConfigScope::Global => {
                if global_model.is_none() && model.is_some() {
                    global_model = model;
                }
                if global_provider.is_none() && provider.is_some() {
                    global_provider = provider;
                }
            }
        }

        discovery.entries.push(DiscoveredAgentConfig {
            label: label.to_string(),
            path,
            kind,
            scope,
            exists: true,
            summary,
        });
    }

    discovery.detected_model = project_model.or(global_model);
    discovery.detected_provider = project_provider.or(global_provider);
    discovery
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut limited = file.take(max_bytes);
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn inspect_config_content(
    path: &Path,
    kind: AgentConfigKind,
    content: &str,
) -> (String, Option<String>, Option<String>, usize, usize) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    match kind {
        AgentConfigKind::OmpConfig if ext == "yml" || ext == "yaml" => {
            let (model, provider) = parse_simple_yaml_highlights(content);
            let mut parts = Vec::new();
            if let Some(m) = &model {
                parts.push(format!("model: {m}"));
            }
            if let Some(p) = &provider {
                parts.push(format!("provider: {p}"));
            }
            let summary = if parts.is_empty() {
                format!("{} lines", content.lines().count())
            } else {
                parts.join(" · ")
            };
            (summary, model, provider, 0, 0)
        }
        AgentConfigKind::PiSettings
        | AgentConfigKind::OmpConfig
        | AgentConfigKind::ClaudeSettings => {
            let Ok(json) = serde_json::from_str::<Value>(content) else {
                return ("Invalid JSON".to_string(), None, None, 0, 0);
            };
            let model = extract_non_empty_str(&json, &["model", "defaultModel", "default_model"]);
            let provider =
                extract_non_empty_str(&json, &["provider", "defaultProvider", "default_provider"]);
            let hooks = count_json_hooks(json.get("hooks"));
            let perms = count_json_permissions(json.get("permissions"));

            let mut parts = Vec::new();
            if let Some(m) = &model {
                parts.push(format!("model: {m}"));
            }
            if let Some(p) = &provider {
                parts.push(format!("provider: {p}"));
            }
            if hooks > 0 {
                parts.push(format!(
                    "{hooks} hook{}",
                    if hooks == 1 { "" } else { "s" }
                ));
            }
            if perms > 0 {
                parts.push(format!(
                    "{perms} rule{}",
                    if perms == 1 { "" } else { "s" }
                ));
            }
            let summary = if parts.is_empty() {
                "Configured".to_string()
            } else {
                parts.join(" · ")
            };
            (summary, model, provider, hooks, perms)
        }
        AgentConfigKind::Instructions => {
            let line_count = content.lines().count();
            let heading = content
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with('#'))
                .map(|l| l.trim_start_matches('#').trim())
                .filter(|l| !l.is_empty());
            let summary = match heading {
                Some(h) => format!("{} ({line_count} lines)", truncate_summary(h, 48)),
                None => format!("{line_count} lines"),
            };
            (summary, None, None, 0, 0)
        }
        AgentConfigKind::McpConfig => {
            let Ok(json) = serde_json::from_str::<Value>(content) else {
                return ("Invalid JSON".to_string(), None, None, 0, 0);
            };
            let count = json
                .get("mcpServers")
                .or_else(|| json.get("servers"))
                .and_then(Value::as_object)
                .map_or(0, serde_json::Map::len);
            let summary = format!(
                "{count} MCP server{}",
                if count == 1 { "" } else { "s" }
            );
            (summary, None, None, 0, 0)
        }
    }
}

fn parse_simple_yaml_highlights(content: &str) -> (Option<String>, Option<String>) {
    let mut model = None;
    let mut provider = None;
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let key_clean = key.trim().to_ascii_lowercase();
        let val_no_comment = strip_yaml_inline_comment(rest).trim();
        let val_clean = strip_balanced_quotes(val_no_comment).trim();
        if val_clean.is_empty() {
            continue;
        }
        match key_clean.as_str() {
            "model" | "default_model" | "defaultmodel" if model.is_none() => {
                model = Some(val_clean.to_string());
            }
            "provider" | "default_provider" | "defaultprovider" if provider.is_none() => {
                provider = Some(val_clean.to_string());
            }
            _ => {}
        }
    }
    (model, provider)
}

fn strip_yaml_inline_comment(val: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in val.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &val[..idx],
            _ => {}
        }
    }
    val
}

fn extract_non_empty_str(json: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = json.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn count_json_hooks(val: Option<&Value>) -> usize {
    let Some(val) = val else {
        return 0;
    };
    if let Some(arr) = val.as_array() {
        return arr.len();
    }
    if let Some(obj) = val.as_object() {
        return obj
            .values()
            .map(|entry| {
                if let Some(arr) = entry.as_array() {
                    arr.len()
                } else if entry.is_null() {
                    0
                } else {
                    1
                }
            })
            .sum();
    }
    0
}

fn count_json_permissions(val: Option<&Value>) -> usize {
    let Some(val) = val else {
        return 0;
    };
    if let Some(arr) = val.as_array() {
        return arr.len();
    }
    if let Some(obj) = val.as_object() {
        let mut total = 0usize;
        for entry in obj.values() {
            if let Some(arr) = entry.as_array() {
                total = total.saturating_add(arr.len());
            } else if !entry.is_null() {
                total = total.saturating_add(1);
            }
        }
        return total;
    }
    0
}

/// Parses a single NDJSON/JSONL or ACP JSON-RPC line emitted by any supported coding agent
/// into normalized `AgentStreamEvent`s.
pub fn parse_agent_jsonl_line(backend: AgentBackend, raw_line: &str) -> Vec<AgentStreamEvent> {
    parse_agent_frame(backend, raw_line, false).0
}

fn parse_agent_frame(
    backend: AgentBackend,
    raw_line: &str,
    stock_rpc: bool,
) -> (Vec<AgentStreamEvent>, Option<PiPromptReply>) {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return (Vec::new(), None);
    }

    let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
        // Non-JSON status or plain text fallback
        if trimmed.starts_with("WARNING:") {
            return (Vec::new(), None);
        }
        return (vec![AgentStreamEvent::TextDelta(format!("{trimmed}\n"))], None);
    };

    if stock_rpc && let Some(reply) = parse_pi_prompt_reply(&json) {
        return (Vec::new(), Some(reply));
    }

    // Detect ACP / JSON-RPC 2.0 envelopes (`session/update`, `session/request_permission`).
    if json.get("jsonrpc").is_some() || json.get("method").is_some() {
        let acp_events = parse_acp_jsonrpc(&json);
        if !acp_events.is_empty() {
            return (acp_events, None);
        }
    }

    match backend {
        AgentBackend::Omp | AgentBackend::Emu => (parse_pi_rpc_value(&json), None),
        AgentBackend::Codex => {
            let codex_events = parse_codex_json(&json);
            if !codex_events.is_empty() {
                (codex_events, None)
            } else {
                (parse_stream_json(&json), None)
            }
        }
        AgentBackend::OpenCode => {
            let oc_events = parse_opencode_json(&json);
            if !oc_events.is_empty() {
                (oc_events, None)
            } else {
                (parse_stream_json(&json), None)
            }
        }
        AgentBackend::ClaudeCode | AgentBackend::GeminiCli | AgentBackend::Antigravity => {
            (parse_stream_json(&json), None)
        }
    }
}

/// Parses OpenAI Codex CLI (`codex exec --json`) NDJSON events.
fn parse_codex_json(json: &Value) -> Vec<AgentStreamEvent> {
    let mut events = Vec::new();
    let ev_type = json.get("type").and_then(Value::as_str).unwrap_or("");
    match ev_type {
        "thread.started" => {
            if let Some(tid) = json.get("thread_id").and_then(Value::as_str) {
                events.push(AgentStreamEvent::SessionStarted {
                    session_id: tid.to_string(),
                    model: json.get("model").and_then(Value::as_str).map(str::to_string),
                });
            }
        }
        "turn.started" => {
            events.push(AgentStreamEvent::AgentStarted);
        }
        "item.started" | "item.updated" | "item.completed" => {
            let Some(item) = json.get("item") else {
                return events;
            };
            let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
            let call_id = item.get("id").and_then(Value::as_str).map(str::to_string);
            let is_completed = ev_type == "item.completed";
            match item_type {
                "reasoning" => {
                    if let Some(text) = item.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                        && is_completed
                    {
                        events.push(AgentStreamEvent::ThinkingDelta(text.to_string()));
                    }
                }
                "agent_message" | "message" => {
                    if let Some(text) = item.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                        && is_completed
                    {
                        events.push(AgentStreamEvent::TextDelta(text.to_string()));
                    }
                }
                "command_execution" => {
                    let command = item
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or("shell")
                        .to_string();
                    if !is_completed {
                        events.push(AgentStreamEvent::ToolCallStarted {
                            call_id,
                            name: "bash".to_string(),
                            category: ToolCategory::Bash,
                            summary: truncate_summary(&command, 72),
                            input: serde_json::json!({ "command": command }).to_string(),
                            file_path: None,
                            inline_diff: None,
                            subagent_role: None,
                        });
                    } else {
                        let output = item
                            .get("aggregated_output")
                            .or_else(|| item.get("output"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let exit_code = item
                            .get("exit_code")
                            .and_then(Value::as_i64)
                            .and_then(|c| i32::try_from(c).ok());
                        let failed = exit_code.is_some_and(|c| c != 0)
                            || item.get("status").and_then(Value::as_str) == Some("failed");
                        events.push(AgentStreamEvent::ToolCallFinished {
                            call_id,
                            name: Some("bash".to_string()),
                            output,
                            failed,
                            exit_code,
                            duration_ms: None,
                            inline_diff: None,
                        });
                    }
                }
                "file_change" => {
                    let changes = item.get("changes").and_then(Value::as_array);
                    let first_path = changes
                        .and_then(|arr| arr.first())
                        .and_then(|c| c.get("path").and_then(Value::as_str))
                        .map(str::to_string);
                    let summary = first_path
                        .clone()
                        .unwrap_or_else(|| "file_change".to_string());
                    if !is_completed {
                        events.push(AgentStreamEvent::ToolCallStarted {
                            call_id,
                            name: "edit".to_string(),
                            category: ToolCategory::Edit,
                            summary: truncate_summary(&summary, 72),
                            input: item.to_string(),
                            file_path: first_path,
                            inline_diff: None,
                            subagent_role: None,
                        });
                    } else {
                        let failed = item.get("status").and_then(Value::as_str) == Some("failed");
                        events.push(AgentStreamEvent::ToolCallFinished {
                            call_id,
                            name: Some("edit".to_string()),
                            output: summary,
                            failed,
                            exit_code: None,
                            duration_ms: None,
                            inline_diff: None,
                        });
                    }
                }
                "mcp_tool_call" => {
                    let tool_name = item
                        .get("tool")
                        .and_then(Value::as_str)
                        .unwrap_or("mcp")
                        .to_string();
                    if !is_completed {
                        events.push(AgentStreamEvent::ToolCallStarted {
                            call_id,
                            name: format!("mcp__{tool_name}"),
                            category: ToolCategory::Mcp,
                            summary: truncate_summary(&tool_name, 72),
                            input: item.get("arguments").map(Value::to_string).unwrap_or_default(),
                            file_path: None,
                            inline_diff: None,
                            subagent_role: None,
                        });
                    } else {
                        let output = extract_content_string(item.get("result"));
                        let failed = item.get("error").is_some_and(|e| !e.is_null())
                            || item.get("status").and_then(Value::as_str) == Some("failed");
                        events.push(AgentStreamEvent::ToolCallFinished {
                            call_id,
                            name: Some(format!("mcp__{tool_name}")),
                            output,
                            failed,
                            exit_code: None,
                            duration_ms: None,
                            inline_diff: None,
                        });
                    }
                }
                "todo_list" => {
                    let steps = extract_plan_steps_from_value(item);
                    if !steps.is_empty() {
                        events.push(AgentStreamEvent::PlanUpdated(steps));
                    }
                }
                _ => {}
            }
        }
        "turn.completed" => {
            if let Some(usage_val) = json.get("usage")
                && let Some(usage) = parse_token_usage(usage_val, None, None)
            {
                events.push(AgentStreamEvent::UsageUpdated(usage));
            }
            events.push(AgentStreamEvent::TurnComplete);
        }
        "turn.failed" => {
            let msg = json
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(Value::as_str)
                .unwrap_or("Codex turn failed")
                .to_string();
            events.push(AgentStreamEvent::Error(msg));
        }
        _ => {}
    }
    events
}

/// Parses OpenCode CLI (`opencode run --format json`) NDJSON events.
fn parse_opencode_json(json: &Value) -> Vec<AgentStreamEvent> {
    let mut events = Vec::new();
    let ev_type = json.get("type").and_then(Value::as_str).unwrap_or("");
    if let Some(sid) = json
        .get("sessionID")
        .or_else(|| json.get("session_id"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        events.push(AgentStreamEvent::SessionStarted {
            session_id: sid.to_string(),
            model: None,
        });
    }
    let part = json.get("part").unwrap_or(json);
    match ev_type {
        "text" => {
            if let Some(text) = part.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                events.push(AgentStreamEvent::TextDelta(text.to_string()));
            }
        }
        "reasoning" => {
            if let Some(text) = part.get("text").and_then(Value::as_str)
                && !text.is_empty()
            {
                events.push(AgentStreamEvent::ThinkingDelta(text.to_string()));
            }
        }
        "tool_use" => {
            let name = part
                .get("tool")
                .or_else(|| part.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let call_id = part
                .get("callID")
                .or_else(|| part.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let state = part.get("state").unwrap_or(part);
            let input_val = state.get("input").cloned().unwrap_or(Value::Null);
            let status = state.get("status").and_then(Value::as_str).unwrap_or("");
            push_tool_use_events(&mut events, call_id.clone(), name.clone(), &input_val);
            if matches!(status, "completed" | "error" | "failed") {
                let output = extract_content_string(
                    state.get("output").or_else(|| state.get("error")),
                );
                events.push(AgentStreamEvent::ToolCallFinished {
                    call_id,
                    name: Some(name),
                    output,
                    failed: matches!(status, "error" | "failed"),
                    exit_code: None,
                    duration_ms: None,
                    inline_diff: None,
                });
            }
        }
        "step_finish" => {
            if let Some(tokens) = part.get("tokens")
                && let Some(usage) = parse_token_usage(
                    tokens,
                    part.get("cost").and_then(Value::as_f64),
                    None,
                )
            {
                events.push(AgentStreamEvent::UsageUpdated(usage));
            }
            if part.get("reason").and_then(Value::as_str) == Some("stop") {
                events.push(AgentStreamEvent::TurnComplete);
            }
        }
        _ => {}
    }
    events
}

/// Parses ACP (Agent Client Protocol) JSON-RPC 2.0 messages (`session/update` and
/// `session/request_permission`).
fn parse_acp_jsonrpc(json: &Value) -> Vec<AgentStreamEvent> {
    let mut events = Vec::new();
    let method = json.get("method").and_then(Value::as_str).unwrap_or("");
    let params = json.get("params").unwrap_or(&Value::Null);

    match method {
        "session/request_permission" => {
            let tool_call = params
                .get("toolCall")
                .or_else(|| params.get("tool_call"))
                .unwrap_or(params);
            let rpc_id = json.get("id").cloned();
            let id = rpc_id
                .as_ref()
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                })
                .or_else(|| {
                    tool_call
                        .get("toolCallId")
                        .or_else(|| tool_call.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let tool_name = tool_call
                .get("toolName")
                .or_else(|| tool_call.get("name"))
                .or_else(|| tool_call.get("kind"))
                .or_else(|| tool_call.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let summary = tool_call
                .get("title")
                .or_else(|| tool_call.get("summary"))
                .or_else(|| tool_call.get("description"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| tool_name.clone());
            let detail = tool_call
                .get("rawInput")
                .or_else(|| tool_call.get("input"))
                .or_else(|| params.get("detail"))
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
                        .filter_map(|opt| {
                            let option_id = opt
                                .get("optionId")
                                .or_else(|| opt.get("id"))
                                .and_then(Value::as_str)?
                                .to_string();
                            let name = opt
                                .get("name")
                                .or_else(|| opt.get("label"))
                                .and_then(Value::as_str)
                                .unwrap_or(&option_id)
                                .to_string();
                            let kind = opt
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

            events.push(AgentStreamEvent::PermissionRequested(
                AgentPermissionPrompt {
                    id,
                    rpc_id,
                    tool_name,
                    summary,
                    detail,
                    options,
                    resolved: None,
                },
            ));
        }
        "session/update" => {
            if let Some(sid) = params
                .get("sessionId")
                .or_else(|| params.get("session_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let model = params
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                events.push(AgentStreamEvent::SessionStarted {
                    session_id: sid.to_string(),
                    model,
                });
            }

            let Some(update) = params.get("update") else {
                return events;
            };
            let update_kind = update
                .get("sessionUpdate")
                .or_else(|| update.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");

            match update_kind {
                "plan" => {
                    let steps = extract_plan_steps_from_value(update);
                    events.push(AgentStreamEvent::PlanUpdated(steps));
                }
                "agent_thought_chunk" => {
                    if let Some(text) = extract_acp_chunk_text(update)
                        && !text.is_empty()
                    {
                        events.push(AgentStreamEvent::ThinkingDelta(text));
                    }
                }
                "agent_message_chunk" => {
                    if let Some(text) = extract_acp_chunk_text(update)
                        && !text.is_empty()
                    {
                        events.push(AgentStreamEvent::TextDelta(text));
                    }
                }
                "tool_call" | "tool_call_update" => {
                    let call_id = update
                        .get("toolCallId")
                        .or_else(|| update.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let kind_str = update.get("kind").and_then(Value::as_str);
                    let title = update
                        .get("title")
                        .or_else(|| update.get("name"))
                        .or_else(|| update.get("toolName"))
                        .and_then(Value::as_str);
                    let name = title
                        .or(kind_str)
                        .unwrap_or("tool")
                        .to_string();
                    let category = classify_acp_tool_kind(kind_str, &name);
                    let raw_input = update
                        .get("rawInput")
                        .or_else(|| update.get("input"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let input_str = if raw_input.is_null() {
                        String::new()
                    } else {
                        serde_json::to_string_pretty(&raw_input)
                            .unwrap_or_else(|_| raw_input.to_string())
                    };
                    let inline_diff = extract_acp_inline_diff(update)
                        .or_else(|| extract_tool_inline_diff(&name, &raw_input));
                    let file_path = inline_diff
                        .as_ref()
                        .map(|d| d.path.clone())
                        .or_else(|| extract_acp_location_path(update))
                        .or_else(|| extract_tool_file_path(&raw_input));
                    let subagent_role = if category == ToolCategory::Subagent {
                        extract_subagent_role(&raw_input).or_else(|| Some(name.clone()))
                    } else {
                        None
                    };
                    let summary = title
                        .map(|t| truncate_summary(t, 72))
                        .unwrap_or_else(|| summarize_tool_input(&name, &raw_input));

                    let status_str = update
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_ascii_lowercase)
                        .unwrap_or_default();
                    let is_terminal = matches!(
                        status_str.as_str(),
                        "completed" | "failed" | "error" | "cancelled" | "canceled"
                    );
                    let failed = matches!(status_str.as_str(), "failed" | "error");

                    if update_kind == "tool_call" || !is_terminal {
                        events.push(AgentStreamEvent::ToolCallStarted {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            category,
                            summary: summary.clone(),
                            input: input_str,
                            file_path,
                            inline_diff: inline_diff.clone(),
                            subagent_role: subagent_role.clone(),
                        });
                        if category == ToolCategory::Subagent {
                            let mut sub = AgentSubagentSummary::new(
                                call_id.clone().unwrap_or_else(|| name.clone()),
                                subagent_role.clone().unwrap_or_else(|| name.clone()),
                                ToolCallStatus::Running,
                            );
                            sub.preview = Some(summary.clone());
                            sub.started_ms = now_unix_ms();
                            sub.label = extract_worker_label(&raw_input);
                            sub.model = extract_worker_model(&raw_input);
                            sub.prompt = extract_worker_prompt(&raw_input);
                            sub.is_background = is_background_flag(&raw_input);
                            events.push(AgentStreamEvent::SubagentUpdated(sub));
                        }
                    }

                    if is_terminal {
                        let output = extract_acp_tool_output(update);
                        let exit_code = extract_exit_code_from_json(update)
                            .or_else(|| extract_exit_code_from_text(&output));
                        let duration_ms = update
                            .get("durationMs")
                            .or_else(|| update.get("duration_ms"))
                            .and_then(Value::as_u64);
                        events.push(AgentStreamEvent::ToolCallFinished {
                            call_id: call_id.clone(),
                            name: Some(name.clone()),
                            output: output.clone(),
                            failed,
                            exit_code,
                            duration_ms,
                            inline_diff,
                        });
                        if category == ToolCategory::Subagent {
                            let mut sub = AgentSubagentSummary::new(
                                call_id.unwrap_or_else(|| name.clone()),
                                subagent_role.unwrap_or(name),
                                if failed {
                                    ToolCallStatus::Failed
                                } else {
                                    ToolCallStatus::Succeeded
                                },
                            );
                            sub.duration_ms = duration_ms;
                            sub.cost_usd = extract_worker_cost_usd(update);
                            sub.tokens_used = extract_worker_tokens_used(update);
                            sub.preview = (!output.is_empty()).then(|| truncate_summary(&output, 96));
                            if !output.is_empty() {
                                append_bounded_worker_output(&mut sub.output_log, &output);
                            }
                            events.push(AgentStreamEvent::SubagentUpdated(sub));
                        }
                    }
                }
                "usage" | "usage_update" => {
                    let usage_val = update.get("usage").unwrap_or(update);
                    if let Some(usage) = parse_token_usage(usage_val, None, None) {
                        events.push(AgentStreamEvent::UsageUpdated(usage));
                    }
                }
                "turn_complete" | "done" => {
                    events.push(AgentStreamEvent::TurnComplete);
                }
                _ => {}
            }
        }
        _ => {}
    }

    events
}

fn extract_acp_chunk_text(update: &Value) -> Option<String> {
    if let Some(content) = update.get("content") {
        if let Some(s) = content.as_str() {
            return Some(s.to_string());
        }
        if let Some(text) = content.get("text").and_then(Value::as_str) {
            return Some(text.to_string());
        }
        if let Some(arr) = content.as_array() {
            let joined: Vec<&str> = arr
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect();
            if !joined.is_empty() {
                return Some(joined.join("\n"));
            }
        }
    }
    update
        .get("text")
        .or_else(|| update.get("delta"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn extract_acp_location_path(update: &Value) -> Option<String> {
    update
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|loc| loc.get("path").and_then(Value::as_str))
        .map(str::to_string)
}

pub(crate) fn extract_acp_inline_diff(update: &Value) -> Option<ToolInlineDiff> {
    let content = update.get("content")?;
    let items: Vec<&Value> = if let Some(arr) = content.as_array() {
        arr.iter().collect()
    } else if content.is_object() {
        vec![content]
    } else {
        return None;
    };

    for item in items {
        let is_diff = item
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "diff");
        if !is_diff {
            continue;
        }
        let path = item
            .get("path")
            .or_else(|| item.get("file_path"))
            .and_then(Value::as_str)
            .unwrap_or("file");
        let old_text = item
            .get("oldText")
            .or_else(|| item.get("old_text"))
            .or_else(|| item.get("old_string"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let new_text = item
            .get("newText")
            .or_else(|| item.get("new_text"))
            .or_else(|| item.get("new_string"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return Some(build_inline_diff(path, old_text, new_text));
    }
    None
}

fn extract_acp_tool_output(update: &Value) -> String {
    if let Some(raw_out) = update.get("rawOutput").or_else(|| update.get("output")) {
        let s = extract_content_string(Some(raw_out));
        if !s.is_empty() {
            return s;
        }
    }
    if let Some(content) = update.get("content") {
        if let Some(arr) = content.as_array() {
            let mut parts: Vec<String> = Vec::new();
            for item in arr {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                if kind == "diff" {
                    continue;
                }
                if let Some(text) = item
                    .get("content")
                    .and_then(|c| c.get("text"))
                    .or_else(|| item.get("text"))
                    .and_then(Value::as_str)
                {
                    parts.push(text.to_string());
                }
            }
            if !parts.is_empty() {
                return parts.join("\n");
            }
        } else if let Some(s) = content.as_str() {
            return s.to_string();
        }
    }
    String::new()
}

fn parse_stream_json(json: &Value) -> Vec<AgentStreamEvent> {
    let mut events = Vec::new();
    let ev_type = json.get("type").and_then(Value::as_str).unwrap_or("");

    // Session/conversation ID capture
    if let Some(sid) = json
        .get("session_id")
        .or_else(|| json.get("conversation_id"))
        .or_else(|| json.get("thread_id"))
        .and_then(Value::as_str)
    {
        let model = json
            .get("model")
            .or_else(|| json.get("message").and_then(|m| m.get("model")))
            .and_then(Value::as_str)
            .map(str::to_string);
        events.push(AgentStreamEvent::SessionStarted {
            session_id: sid.to_string(),
            model,
        });
    } else if let Some(model) = json
        .get("message")
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
    {
        events.push(AgentStreamEvent::SessionStarted {
            session_id: String::new(),
            model: Some(model.to_string()),
        });
    }

    match ev_type {
        "system" | "init" => {}
        "assistant" => {
            if let Some(usage_val) = json.get("message").and_then(|m| m.get("usage"))
                && let Some(usage) = parse_token_usage(usage_val, None, None)
            {
                events.push(AgentStreamEvent::UsageUpdated(usage));
            }

            if let Some(content) = json
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in content {
                    let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
                    match btype {
                        "thinking" => {
                            if let Some(text) = block.get("thinking").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                events.push(AgentStreamEvent::ThinkingDelta(text.to_string()));
                            }
                        }
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                events.push(AgentStreamEvent::TextDelta(text.to_string()));
                            }
                        }
                        "tool_use" => {
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("tool")
                                .to_string();
                            let call_id =
                                block.get("id").and_then(Value::as_str).map(str::to_string);
                            let input_val = block.get("input").cloned().unwrap_or(Value::Null);
                            push_tool_use_events(&mut events, call_id, name, &input_val);
                        }
                        _ => {}
                    }
                }
            } else if let Some(text) = json.get("text").and_then(Value::as_str) {
                events.push(AgentStreamEvent::TextDelta(text.to_string()));
            }
        }
        "content_block_delta" | "stream_event" => {
            let delta = json
                .get("delta")
                .or_else(|| json.get("event").and_then(|e| e.get("delta")));
            if let Some(delta) = delta {
                if let Some(text) = delta.get("text").and_then(Value::as_str) {
                    events.push(AgentStreamEvent::TextDelta(text.to_string()));
                } else if let Some(thinking) = delta.get("thinking").and_then(Value::as_str) {
                    events.push(AgentStreamEvent::ThinkingDelta(thinking.to_string()));
                }
            }
        }
        "message" => {
            // Gemini CLI stream-json message format
            let role = json.get("role").and_then(Value::as_str).unwrap_or("");
            if role == "assistant"
                && let Some(content) = json.get("content").and_then(Value::as_str)
                && !content.is_empty()
            {
                events.push(AgentStreamEvent::TextDelta(content.to_string()));
            }
        }
        "tool_use" => {
            let name = json
                .get("tool_name")
                .or_else(|| json.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let call_id = json
                .get("tool_id")
                .or_else(|| json.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let input_val = json
                .get("parameters")
                .or_else(|| json.get("input"))
                .cloned()
                .unwrap_or(Value::Null);
            push_tool_use_events(&mut events, call_id, name, &input_val);
        }
        "user" => {
            if let Some(content) = json
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in content {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                        let call_id = block
                            .get("tool_use_id")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let failed = block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let output = extract_content_string(block.get("content"));
                        let exit_code = extract_exit_code_from_json(block)
                            .or_else(|| extract_exit_code_from_json(json))
                            .or_else(|| extract_exit_code_from_text(&output));
                        let duration_ms = block
                            .get("duration_ms")
                            .or_else(|| block.get("durationMs"))
                            .and_then(Value::as_u64);
                        events.push(AgentStreamEvent::ToolFinished {
                            call_id,
                            name: None,
                            output,
                            failed,
                            exit_code,
                            duration_ms,
                            inline_diff: None,
                        });
                    }
                }
            }
        }
        "tool_result" => {
            let call_id = json
                .get("tool_id")
                .or_else(|| json.get("tool_use_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let failed = json
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s == "error" || s == "failed")
                || json
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let output = extract_content_string(json.get("output").or_else(|| json.get("content")));
            let exit_code = extract_exit_code_from_json(json)
                .or_else(|| extract_exit_code_from_text(&output));
            let duration_ms = json
                .get("duration_ms")
                .or_else(|| json.get("durationMs"))
                .and_then(Value::as_u64);
            events.push(AgentStreamEvent::ToolFinished {
                call_id,
                name: None,
                output,
                failed,
                exit_code,
                duration_ms,
                inline_diff: None,
            });
        }
        "result" => {
            let cost_usd = json.get("total_cost_usd").and_then(Value::as_f64);
            let context_window = extract_model_usage_context_window(json);
            if let Some(usage_val) = json.get("usage") {
                events.push(AgentStreamEvent::Usage {
                    input_tokens: usage_val.get("input_tokens").and_then(Value::as_u64),
                    output_tokens: usage_val.get("output_tokens").and_then(Value::as_u64),
                    cost_usd,
                    context_window,
                });
                if let Some(usage) = parse_token_usage(usage_val, Some(0.0), context_window) {
                    events.push(AgentStreamEvent::UsageUpdated(usage));
                }
            } else if cost_usd.is_some() {
                events.push(AgentStreamEvent::Usage {
                    input_tokens: None,
                    output_tokens: None,
                    cost_usd,
                    context_window,
                });
            }
            if json.get("is_error").and_then(Value::as_bool) == Some(true)
                && let Some(err) = json.get("result").and_then(Value::as_str)
            {
                events.push(AgentStreamEvent::Error(err.to_string()));
            }
            events.push(AgentStreamEvent::TurnComplete);
        }
        "error" => {
            let msg = json
                .get("message")
                .or_else(|| json.get("error").and_then(|e| e.get("message")))
                .and_then(Value::as_str)
                .unwrap_or("Agent error")
                .to_string();
            events.push(AgentStreamEvent::Error(msg));
        }
        "tool_execution_update" => {
            parse_tool_execution_update_json(json, &mut events);
        }
        other => {
            if let Some(worker_events) = parse_worker_event_json(other, json) {
                events.extend(worker_events);
            }
        }
    }

    events
}

fn json_str_field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = v.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn json_bool_flag(v: &Value, keys: &[&str]) -> bool {
    for key in keys {
        if v.get(*key).and_then(Value::as_bool) == Some(true) {
            return true;
        }
    }
    false
}

fn json_u64_field(v: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(val) = v.get(*key) {
            if let Some(n) = val.as_u64() {
                return Some(n);
            }
            if let Some(f) = val.as_f64()
                && f.is_finite()
                && f >= 0.0
            {
                return Some(f.round() as u64);
            }
        }
    }
    None
}

fn json_pct_u8(v: &Value, keys: &[&str]) -> Option<u8> {
    for key in keys {
        if let Some(val) = v.get(*key) {
            if let Some(n) = val.as_u64() {
                return Some(n.min(100) as u8);
            }
            if let Some(f) = val.as_f64()
                && f.is_finite()
                && f >= 0.0
            {
                let pct = if f > 0.0 && f <= 1.0 {
                    (f * 100.0).round()
                } else {
                    f.round()
                };
                return Some(pct.clamp(0.0, 100.0) as u8);
            }
        }
    }
    None
}

fn is_background_flag(v: &Value) -> bool {
    json_bool_flag(
        v,
        &[
            "background",
            "run_in_background",
            "runInBackground",
            "async",
            "is_background",
            "isBackground",
        ],
    )
}

fn frame_payload(json: &Value) -> &Value {
    json.get("payload").unwrap_or(json)
}

/// Parses omp RPC `subagent_lifecycle` / `subagent_progress` frames (enabled via
/// `set_subagent_subscription`) into a [`AgentStreamEvent::SubagentUpdated`].
fn parse_subagent_frame(ev_type: &str, json: &Value) -> Option<AgentStreamEvent> {
    let p = frame_payload(json);
    let parent = json_str_field(p, &["parentToolCallId", "parent_tool_call_id"]).map(str::to_string);
    if ev_type == "subagent_progress" {
        let progress = p.get("progress")?;
        let mut sub = parse_worker_object(
            progress,
            json_str_field(p, &["id"]),
            AgentWorkerKind::Subagent,
            ToolCallStatus::Running,
            false,
        )?;
        sub.kind = AgentWorkerKind::Subagent;
        if let Some(pid) = parent
            && pid != sub.id
        {
            sub.parent_tool_call_id = Some(pid);
        }
        if sub.prompt.is_none() {
            sub.prompt = json_str_field(p, &["assignment"]).map(str::to_string);
        }
        return Some(AgentStreamEvent::SubagentUpdated(sub));
    }
    let id = json_str_field(p, &["id"])?.to_string();
    let status = match json_str_field(p, &["status"]).unwrap_or("started") {
        "started" | "running" => ToolCallStatus::Running,
        "completed" => ToolCallStatus::Succeeded,
        _ => ToolCallStatus::Failed,
    };
    let role = json_str_field(p, &["agent"]).unwrap_or("subagent").to_string();
    let mut sub = AgentSubagentSummary::new(id, role, status);
    sub.kind = AgentWorkerKind::Subagent;
    sub.label = json_str_field(p, &["description"]).map(|s| truncate_summary(s, 72));
    sub.parent_tool_call_id = parent.filter(|pid| *pid != sub.id);
    if status == ToolCallStatus::Running {
        sub.started_ms = now_unix_ms();
    }
    Some(AgentStreamEvent::SubagentUpdated(sub))
}

/// Parses an omp `irc_message` session event (`message.details`) into an IRC transcript event.
fn parse_irc_message_frame(json: &Value) -> Option<AgentStreamEvent> {
    let message = json.get("message").unwrap_or(json);
    let details = message.get("details").unwrap_or(message);
    let custom_type = json_str_field(message, &["customType", "custom_type"]).unwrap_or("irc:incoming");
    let kind = custom_type.strip_prefix("irc:").unwrap_or(custom_type).to_string();
    let from = json_str_field(details, &["fromLabel", "from_label"])
        .or_else(|| json_str_field(details, &["from"]))
        .unwrap_or("agent")
        .to_string();
    let to = json_str_field(details, &["to"]).map(str::to_string);
    let body = json_str_field(details, &["message", "body"])
        .map(str::to_string)
        .or_else(|| {
            let c = extract_content_string(message.get("content"));
            (!c.trim().is_empty()).then_some(c)
        })?;
    let body = body.trim().to_string();
    if body.is_empty() {
        return None;
    }
    let kind = if details.get("progress").and_then(Value::as_bool) == Some(true) {
        "progress".to_string()
    } else {
        kind
    };
    Some(AgentStreamEvent::IrcMessage {
        from,
        to,
        body,
        kind,
    })
}

pub(crate) fn is_wait_tool_name(lower: &str) -> bool {
    matches!(
        lower,
        "wait" | "await_jobs" | "wait_jobs" | "check_job" | "job_status"
    )
}

fn is_bg_launcher_boilerplate(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("[backgrounded as ")
        || lower.starts_with("started background job ")
        || lower.starts_with("backgrounded as ")
        || lower.starts_with("background job started")
}

fn extract_backgrounded_job_id(output: &str) -> Option<String> {
    let lower = output.to_ascii_lowercase();
    for needle in [
        "[backgrounded as ",
        "started background job ",
        "backgrounded as ",
    ] {
        if let Some(idx) = lower.find(needle) {
            let start = idx + needle.len();
            if let Some(rest) = output.get(start..) {
                let end = rest
                    .find([',', ']', ' ', '\n', '\r', '(', ':'])
                    .unwrap_or(rest.len());
                let id = rest[..end].trim().trim_end_matches(['.', ')', ']']);
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
    }
    None
}

fn is_bg_launcher_placeholder(sub: &AgentSubagentSummary) -> bool {
    let role = sub.role.trim().to_ascii_lowercase();
    matches!(role.as_str(), "bg_run" | "spawn_job" | "bash_background")
}

fn is_tool_call_like_id(id: &str) -> bool {
    let trimmed = id.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("call_")
        || lower.starts_with("call-")
        || lower.starts_with("toolu_")
        || lower.starts_with("fc_")
        || lower.starts_with("tc_")
        || lower.starts_with("tc-")
        || lower.starts_with("bash_bg_")
        || lower.starts_with("bg_call_")
    {
        return true;
    }
    trimmed.len() == 36
        && trimmed.as_bytes().get(8) == Some(&b'-')
        && trimmed.as_bytes().get(13) == Some(&b'-')
        && trimmed.as_bytes().get(18) == Some(&b'-')
        && trimmed.as_bytes().get(23) == Some(&b'-')
}

fn is_bg_launcher_candidate(sub: &AgentSubagentSummary, state: &AgentTranscriptState) -> bool {
    if is_bg_launcher_placeholder(sub) {
        return true;
    }
    if sub.kind != AgentWorkerKind::BackgroundJob || sub.parent_tool_call_id.is_some() {
        return false;
    }
    let has_only_placeholder_output =
        sub.output_log.trim().is_empty() || is_bg_launcher_boilerplate(&sub.output_log);
    if sub.status != ToolCallStatus::Running && !has_only_placeholder_output {
        return false;
    }
    is_tool_call_like_id(&sub.id)
        || state.items.iter().any(|item| {
            matches!(
                item,
                TranscriptItem::ToolCall {
                    call_id: Some(cid),
                    ..
                } if cid == &sub.id
            )
        })
}

fn normalize_bg_command(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_end_matches("...")
        .trim_end_matches('…')
        .trim();
    trimmed.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn bg_commands_match(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(raw_a), Some(raw_b)) = (a, b) else {
        return false;
    };
    let a = normalize_bg_command(raw_a);
    let b = normalize_bg_command(raw_b);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    if a.len() >= 6 && b.len() >= 6 && (a.starts_with(&b) || b.starts_with(&a)) {
        return true;
    }
    let first_a = normalize_bg_command(raw_a.lines().next().unwrap_or(raw_a));
    let first_b = normalize_bg_command(raw_b.lines().next().unwrap_or(raw_b));
    first_a.len() >= 6
        && first_b.len() >= 6
        && (first_a == first_b || first_a.starts_with(&first_b) || first_b.starts_with(&first_a))
}

fn extract_command_from_tool_input_json(input: &str) -> Option<String> {
    let val = serde_json::from_str::<Value>(input).ok()?;
    extract_worker_prompt(&val)
}

fn harvest_bg_placeholder_fields(
    target: &mut AgentSubagentSummary,
    placeholder: &AgentSubagentSummary,
) {
    if target
        .prompt
        .as_deref()
        .is_none_or(|s| s.trim().is_empty())
        && placeholder
            .prompt
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        target.prompt = placeholder.prompt.clone();
    }
    if target.started_ms == 0 && placeholder.started_ms > 0 {
        target.started_ms = placeholder.started_ms;
    }
    if target.parent_tool_call_id.is_none() && placeholder.id != target.id {
        target.parent_tool_call_id = placeholder
            .parent_tool_call_id
            .clone()
            .or_else(|| Some(placeholder.id.clone()));
    }
    if target
        .label
        .as_deref()
        .is_none_or(|s| s.trim().is_empty() || s == target.id)
        && placeholder
            .label
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty() && s != placeholder.id)
    {
        target.label = placeholder.label.clone();
    }
    if target.output_log.trim().is_empty()
        && !placeholder.output_log.trim().is_empty()
        && !is_bg_launcher_boilerplate(&placeholder.output_log)
    {
        target.output_log = placeholder.output_log.clone();
    }
}

fn extract_wait_section_for_job(output: &str, job_id: &str) -> Option<String> {
    let needle_lower = job_id.trim().to_ascii_lowercase();
    if needle_lower.is_empty() {
        return None;
    }
    let lines: Vec<&str> = output.lines().collect();
    let is_section_header = |line: &str| -> bool {
        let t = line.trim();
        t.starts_with("### ") || t.starts_with("## ")
    };
    let start_idx = lines.iter().position(|line| {
        let t = line.trim();
        if !is_section_header(t) {
            return false;
        }
        let rest = t.trim_start_matches('#').trim();
        let token = rest
            .split(|c: char| c.is_whitespace() || c == '[' || c == '(' || c == ':')
            .next()
            .unwrap_or("");
        token.eq_ignore_ascii_case(&needle_lower)
    })?;
    let mut end_idx = lines.len();
    for (offset, line) in lines[start_idx + 1..].iter().enumerate() {
        if is_section_header(line) {
            end_idx = start_idx + 1 + offset;
            break;
        }
    }
    let body = lines[start_idx + 1..end_idx].join("\n");
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed == "(no output)" || trimmed == "(running)" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn attach_wait_output_to_extracted_workers(
    events: &mut [AgentStreamEvent],
    output: &str,
) {
    let trimmed = output.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("No active ")
        || is_task_wrapper_text(trimmed)
    {
        return;
    }
    let worker_count = events
        .iter()
        .filter(|e| matches!(e, AgentStreamEvent::SubagentUpdated(_)))
        .count();
    if worker_count == 0 {
        return;
    }
    for ev in events.iter_mut() {
        let AgentStreamEvent::SubagentUpdated(sub) = ev else {
            continue;
        };
        if !sub.output_log.trim().is_empty() {
            continue;
        }
        if let Some(section) = extract_wait_section_for_job(trimmed, &sub.id) {
            replace_bounded_worker_output(&mut sub.output_log, &section);
            sub.replace_output_log = true;
            if sub.preview.is_none() {
                sub.preview = section
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| truncate_summary(l, 140));
            }
        } else if worker_count == 1 && !is_bg_launcher_boilerplate(trimmed) {
            replace_bounded_worker_output(&mut sub.output_log, trimmed);
            sub.replace_output_log = true;
            if sub.preview.is_none() {
                sub.preview = trimmed
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| truncate_summary(l, 140));
            }
        }
    }
}

fn is_background_job_tool_name(lower: &str) -> bool {
    matches!(
        lower,
        "background_job"
            | "bg_run"
            | "spawn_job"
            | "await_jobs"
            | "wait_jobs"
            | "check_job"
            | "job_status"
            | "bash_background"
    )
}

fn is_shell_or_python_tool(lower: &str) -> bool {
    matches!(
        lower,
        "bash"
            | "shell"
            | "exec"
            | "execute"
            | "run_command"
            | "python"
            | "python3"
            | "sh"
            | "zsh"
            | "terminal"
    )
}

fn is_readable_worker_slug(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("call_")
        || lower.starts_with("toolu_")
        || lower.starts_with("bg-")
        || lower.starts_with("bg_")
        || lower.starts_with("sa-")
        || lower.starts_with("task-call-")
        || lower.starts_with("job-")
        || lower.starts_with("omp-")
        || lower == "task"
    {
        return false;
    }
    // Reject standard hyphenated UUIDs (8-4-4-4-12 hex).
    if trimmed.len() == 36
        && trimmed.as_bytes().get(8) == Some(&b'-')
        && trimmed.as_bytes().get(13) == Some(&b'-')
        && trimmed.as_bytes().get(18) == Some(&b'-')
        && trimmed.as_bytes().get(23) == Some(&b'-')
    {
        return false;
    }
    true
}

fn object_has_subagent_indicators(obj: &Value) -> bool {
    const STRONG_KEYS: &[&str] = &[
        "agent",
        "subagentType",
        "subagent_type",
        "recentTools",
        "recent_tools",
        "toolCount",
        "tool_count",
        "assignment",
        "task",
        "model",
        "modelId",
        "model_id",
        "tokens",
        "usage",
        "currentTool",
        "current_tool",
        "recentOutput",
        "recent_output",
        "subagentId",
        "subagent_id",
    ];
    if STRONG_KEYS
        .iter()
        .any(|k| obj.get(*k).is_some_and(|v| !v.is_null()))
    {
        return true;
    }
    if let Some(role) = obj.get("role").and_then(Value::as_str).map(str::trim)
        && !role.is_empty()
    {
        let lower = role.to_ascii_lowercase();
        if !is_shell_or_python_tool(&lower)
            && !is_background_job_tool_name(&lower)
            && lower != "job"
        {
            return true;
        }
    }
    false
}

fn extract_worker_label(v: &Value) -> Option<String> {
    if let Some(explicit) = json_str_field(
        v,
        &[
            "label",
            "name",
            "title",
            "jobName",
            "job_name",
            "taskName",
            "task_name",
        ],
    ) {
        return Some(truncate_summary(explicit, 72));
    }
    if let Some(id) = json_str_field(v, &["id", "taskId", "task_id"])
        && is_readable_worker_slug(id)
    {
        return Some(truncate_summary(id, 72));
    }
    json_str_field(v, &["description"]).map(|s| truncate_summary(s, 72))
}

fn extract_worker_model(v: &Value) -> Option<String> {
    json_str_field(
        v,
        &[
            "resolvedModel",
            "resolved_model",
            "model",
            "modelId",
            "model_id",
        ],
    )
        .or_else(|| {
            v.get("usage")
                .and_then(|u| json_str_field(u, &["model", "modelId", "model_id"]))
        })
        .map(str::to_string)
}

fn extract_worker_prompt(v: &Value) -> Option<String> {
    json_str_field(
        v,
        &[
            "assignment",
            "prompt",
            "command",
            "cmd",
            "code",
            "script",
            "task",
            "instructions",
            "description",
        ],
    )
    .map(str::to_string)
}

fn extract_recent_output_string(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(arr) = val.as_array() {
        let mut lines = Vec::new();
        for item in arr {
            if let Some(s) = item.as_str() {
                lines.push(s.to_string());
            } else if let Some(t) = item
                .get("text")
                .or_else(|| item.get("output"))
                .or_else(|| item.get("line"))
                .and_then(Value::as_str)
            {
                lines.push(t.to_string());
            }
        }
        return lines.join("\n");
    }
    String::new()
}

fn format_tool_args_detail(tool: &str, args_val: &Value) -> Option<String> {
    match args_val {
        Value::Null => None,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            if trimmed.starts_with('{')
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
                && let Some(formatted) = format_tool_args_detail(tool, &parsed)
            {
                return Some(formatted);
            }
            Some(truncate_summary(trimmed, 140))
        }
        Value::Object(_) => {
            if let Some(cmd) = json_str_field(args_val, &["CommandLine", "command", "cmd"]) {
                return Some(truncate_summary(cmd, 140));
            }
            if let Some(path) = json_str_field(args_val, &["file_path", "filePath", "path", "Path"])
            {
                return Some(truncate_summary(path, 120));
            }
            if let Some(query) = json_str_field(args_val, &["pattern", "query", "search", "url"]) {
                return Some(truncate_summary(query, 100));
            }
            let summ = summarize_tool_input(tool, args_val);
            if !summ.trim().is_empty() && !summ.eq_ignore_ascii_case(tool) {
                Some(truncate_summary(&summ, 140))
            } else {
                None
            }
        }
        _ => {
            let summ = summarize_tool_input(tool, args_val);
            if !summ.trim().is_empty() && !summ.eq_ignore_ascii_case(tool) {
                Some(truncate_summary(&summ, 140))
            } else {
                None
            }
        }
    }
}

fn parse_worker_status_str(s: &str) -> Option<ToolCallStatus> {
    match s.trim().to_ascii_lowercase().as_str() {
        "running" | "in_progress" | "pending" | "queued" | "started" | "active" | "working" => {
            Some(ToolCallStatus::Running)
        }
        "succeeded" | "success" | "completed" | "complete" | "done" | "ok" | "finished" => {
            Some(ToolCallStatus::Succeeded)
        }
        "failed" | "fail" | "error" | "errored" | "aborted" | "cancelled" | "canceled"
        | "timeout" => Some(ToolCallStatus::Failed),
        _ => None,
    }
}

fn parse_worker_step_value(v: &Value, default_ts: u64) -> Option<AgentWorkerStep> {
    if let Some(raw) = v.as_str() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (label, detail) = match trimmed.split_once(char::is_whitespace) {
            Some((first, rest)) if !rest.trim().is_empty() => (
                first.to_string(),
                Some(truncate_summary(rest.trim(), 140)),
            ),
            _ => (trimmed.to_string(), None),
        };
        return Some(AgentWorkerStep {
            call_id: None,
            label,
            status: ToolCallStatus::Succeeded,
            detail,
            timestamp_ms: default_ts,
        });
    }

    let label = json_str_field(v, &["label", "tool", "toolName", "tool_name", "name", "summary"])?;
    let status = v
        .get("status")
        .and_then(Value::as_str)
        .and_then(parse_worker_status_str)
        .unwrap_or_else(|| {
            if json_bool_flag(v, &["isError", "is_error", "failed"]) {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Succeeded
            }
        });
    let detail = v
        .get("args")
        .or_else(|| v.get("input"))
        .and_then(|a| format_tool_args_detail(label, a))
        .or_else(|| {
            json_str_field(v, &["detail", "summary", "command", "cmd", "path", "file_path", "filePath", "output", "error"])
                .filter(|d| !d.eq_ignore_ascii_case(label))
                .map(|s| truncate_summary(s, 140))
        });
    let timestamp_ms = json_u64_field(
        v,
        &["endMs", "end_ms", "timestampMs", "timestamp_ms", "timestamp"],
    )
    .unwrap_or(default_ts);
    Some(AgentWorkerStep {
        call_id: json_str_field(v, &["call_id", "toolCallId"]).map(str::to_string),
        label: label.to_string(),
        status,
        detail,
        timestamp_ms,
    })
}

fn extract_progress_current_tool_parts(v: &Value) -> Option<(String, Option<String>)> {
    let tool = json_str_field(v, &["currentTool", "current_tool"])?;
    let detail = v
        .get("currentToolArgs")
        .or_else(|| v.get("current_tool_args"))
        .and_then(|a| format_tool_args_detail(tool, a))
        .or_else(|| {
            json_str_field(
                v,
                &[
                    "toolSummary",
                    "tool_summary",
                    "toolDetail",
                    "tool_detail",
                    "command",
                    "cmd",
                    "path",
                    "file_path",
                    "filePath",
                ],
            )
            .filter(|d| !d.eq_ignore_ascii_case(tool) && !tool.contains(*d))
            .map(|s| truncate_summary(s, 120))
        });
    Some((tool.to_string(), detail))
}

fn extract_current_tool_parts(v: &Value) -> Option<(String, Option<String>)> {
    if let Some(parts) = extract_progress_current_tool_parts(v) {
        return Some(parts);
    }
    let tool = json_str_field(v, &["tool", "toolName", "tool_name"])?;
    let detail = json_str_field(
        v,
        &[
            "toolSummary",
            "tool_summary",
            "toolDetail",
            "tool_detail",
            "command",
            "cmd",
            "path",
            "file_path",
            "filePath",
        ],
    )
    .filter(|d| !d.eq_ignore_ascii_case(tool) && !tool.contains(*d))
    .map(|s| truncate_summary(s, 120))
    .or_else(|| {
        v.get("args")
            .or_else(|| v.get("input"))
            .and_then(|a| format_tool_args_detail(tool, a))
    });
    Some((tool.to_string(), detail))
}

fn format_current_tool_label(v: &Value) -> Option<String> {
    let (tool, detail) = extract_current_tool_parts(v)?;
    if let Some(d) = detail
        && !d.trim().is_empty()
        && !tool.contains(&d)
    {
        return Some(truncate_summary(&format!("{tool} {d}"), 120));
    }
    Some(truncate_summary(&tool, 120))
}

fn extract_worker_context_pct(obj: &Value) -> Option<u8> {
    if let Some(pct) = json_pct_u8(
        obj,
        &[
            "contextPct",
            "context_pct",
            "contextPercent",
            "context_percent",
            "contextUsagePct",
            "context_usage_pct",
        ],
    ) {
        return Some(pct);
    }
    if let Some(usage) = obj.get("usage")
        && let Some(pct) = json_pct_u8(
            usage,
            &[
                "contextPct",
                "context_pct",
                "contextPercent",
                "context_percent",
                "contextUsagePct",
                "context_usage_pct",
            ],
        )
    {
        return Some(pct);
    }
    let tokens = json_u64_field(obj, &["tokens", "totalTokens", "total_tokens"]).or_else(|| {
        obj.get("usage").and_then(|u| {
            json_u64_field(
                u,
                &[
                    "totalTokens",
                    "total_tokens",
                    "tokens",
                    "input",
                    "input_tokens",
                ],
            )
        })
    })?;
    if tokens == 0 {
        return None;
    }
    let cw = json_u64_field(obj, &["contextWindow", "context_window"])
        .or_else(|| {
            obj.get("usage")
                .and_then(|u| json_u64_field(u, &["contextWindow", "context_window"]))
        })
        .filter(|&w| w > 0)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW);
    let pct = ((tokens as f64 / cw as f64) * 100.0).round().clamp(1.0, 100.0) as u8;
    Some(pct)
}

fn json_nonneg_f64(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
}

fn extract_cost_usd_from_value(v: &Value) -> Option<f64> {
    if let Some(n) = json_nonneg_f64(v) {
        return Some(n);
    }
    let obj = v.as_object()?;
    for key in [
        "total",
        "totalCostUsd",
        "total_cost_usd",
        "totalCost",
        "total_cost",
        "costUsd",
        "cost_usd",
        "usd",
        "amount",
    ] {
        if let Some(val) = obj.get(key)
            && let Some(n) = json_nonneg_f64(val)
        {
            return Some(n);
        }
    }
    let mut sum = 0.0f64;
    let mut found_component = false;
    for key in [
        "input",
        "output",
        "cacheRead",
        "cache_read",
        "cacheWrite",
        "cache_write",
    ] {
        if let Some(val) = obj.get(key)
            && let Some(n) = json_nonneg_f64(val)
        {
            sum += n;
            found_component = true;
        }
    }
    found_component.then_some(sum)
}

fn extract_cost_from_object_shallow(obj: &Value) -> Option<f64> {
    let mut zero_fallback: Option<f64> = None;
    for key in [
        "costUsd",
        "cost_usd",
        "totalCostUsd",
        "total_cost_usd",
        "totalCost",
        "total_cost",
        "cost",
    ] {
        if let Some(val) = obj.get(key)
            && let Some(c) = extract_cost_usd_from_value(val)
        {
            if c > 0.0 {
                return Some(c);
            }
            zero_fallback = Some(c);
        }
    }
    zero_fallback
}

fn extract_worker_cost_usd(obj: &Value) -> Option<f64> {
    let mut zero_fallback: Option<f64> = None;
    if let Some(c) = extract_cost_from_object_shallow(obj) {
        if c > 0.0 {
            return Some(c);
        }
        zero_fallback = Some(c);
    }
    for container_key in [
        "usage",
        "tokenUsage",
        "token_usage",
        "stats",
        "metrics",
        "result",
        "details",
        "rawOutput",
        "raw_output",
    ] {
        if let Some(sub) = obj.get(container_key) {
            if let Some(c) = extract_cost_from_object_shallow(sub) {
                if c > 0.0 {
                    return Some(c);
                }
                zero_fallback = zero_fallback.or(Some(c));
            }
            if let Some(nested_usage) = sub
                .get("usage")
                .or_else(|| sub.get("tokenUsage"))
                .or_else(|| sub.get("token_usage"))
                && let Some(c) = extract_cost_from_object_shallow(nested_usage)
            {
                if c > 0.0 {
                    return Some(c);
                }
                zero_fallback = zero_fallback.or(Some(c));
            }
        }
    }
    zero_fallback
}

fn extract_worker_tokens_used(obj: &Value) -> Option<u64> {
    if let Some(t) = json_u64_field(obj, &["tokens", "totalTokens", "total_tokens"]).filter(|&t| t > 0) {
        return Some(t);
    }
    for container_key in ["usage", "tokenUsage", "token_usage", "stats", "metrics"] {
        if let Some(u) = obj.get(container_key) {
            if let Some(t) = json_u64_field(u, &["totalTokens", "total_tokens", "tokens"]).filter(|&t| t > 0) {
                return Some(t);
            }
            let input = json_u64_field(u, &["input", "input_tokens", "inputTokens"]).unwrap_or(0);
            let output = json_u64_field(u, &["output", "output_tokens", "outputTokens"]).unwrap_or(0);
            let cache_read = json_u64_field(
                u,
                &["cacheRead", "cache_read", "cache_read_tokens", "cache_read_input_tokens"],
            )
            .unwrap_or(0);
            let cache_write = json_u64_field(
                u,
                &["cacheWrite", "cache_write", "cache_write_tokens", "cache_creation_input_tokens"],
            )
            .unwrap_or(0);
            let sum = input
                .saturating_add(output)
                .saturating_add(cache_read)
                .saturating_add(cache_write);
            if sum > 0 {
                return Some(sum);
            }
        }
    }
    None
}

fn parse_worker_object(
    obj: &Value,
    default_id: Option<&str>,
    default_kind: AgentWorkerKind,
    default_status: ToolCallStatus,
    default_background: bool,
) -> Option<AgentSubagentSummary> {
    let id = json_str_field(
        obj,
        &[
            "subagentId",
            "subagent_id",
            "jobId",
            "job_id",
            "workerId",
            "worker_id",
            "taskId",
            "task_id",
            "toolCallId",
            "tool_call_id",
            "id",
        ],
    )
    .map(str::to_string)
    .or_else(|| default_id.map(str::to_string))?;

    let kind = match json_str_field(obj, &["kind", "workerKind", "worker_kind"]) {
        Some(k) if k.eq_ignore_ascii_case("background_job") || k.eq_ignore_ascii_case("job") => {
            AgentWorkerKind::BackgroundJob
        }
        Some(k) if k.eq_ignore_ascii_case("subagent") || k.eq_ignore_ascii_case("agent") => {
            AgentWorkerKind::Subagent
        }
        _ if json_str_field(obj, &["type"]).is_some_and(|t| t.eq_ignore_ascii_case("task")) => {
            // omp `JobSnapshot.type === "task"` is a subagent job.
            AgentWorkerKind::Subagent
        }
        _ if json_str_field(obj, &["type"]).is_some_and(|t| {
            t.eq_ignore_ascii_case("bash")
                || t.eq_ignore_ascii_case("eval")
                || t.eq_ignore_ascii_case("extension")
        }) =>
        {
            AgentWorkerKind::BackgroundJob
        }
        _ => {
            if default_kind == AgentWorkerKind::Subagent || object_has_subagent_indicators(obj) {
                AgentWorkerKind::Subagent
            } else {
                default_kind
            }
        }
    };

    let role = json_str_field(
        obj,
        &[
            "role",
            "agent",
            "subagentType",
            "subagent_type",
            "runtime",
            "commandName",
            "name",
        ],
    )
    .unwrap_or(match kind {
        AgentWorkerKind::BackgroundJob => "job",
        AgentWorkerKind::Subagent => "subagent",
    })
    .to_string();

    let kind = if is_shell_or_python_tool(&role.trim().to_ascii_lowercase())
        && extract_worker_model(obj).is_none()
        && !matches!(
            json_str_field(obj, &["kind", "workerKind", "worker_kind"]),
            Some(k) if k.eq_ignore_ascii_case("subagent") || k.eq_ignore_ascii_case("agent")
        )
    {
        AgentWorkerKind::BackgroundJob
    } else {
        kind
    };

    let failed_flag = json_bool_flag(obj, &["isError", "is_error", "failed"])
        || obj
            .get("exitCode")
            .or_else(|| obj.get("exit_code"))
            .and_then(Value::as_i64)
            .is_some_and(|code| code != 0);
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .and_then(parse_worker_status_str)
        .unwrap_or(if failed_flag {
            ToolCallStatus::Failed
        } else {
            default_status
        });

    let now = now_unix_ms();
    let mut sub = AgentSubagentSummary::new(id, role, status);
    sub.kind = kind;
    sub.label = extract_worker_label(obj);
    sub.model = extract_worker_model(obj);
    sub.started_ms = json_u64_field(obj, &["startedMs", "started_ms"]).unwrap_or(0);
    sub.duration_ms = json_u64_field(obj, &["durationMs", "duration_ms", "elapsedMs", "elapsed_ms"]);
    sub.step_count = json_u64_field(
        obj,
        &[
            "toolCount",
            "tool_count",
            "stepCount",
            "step_count",
            "turns",
            "turnCount",
        ],
    )
    .and_then(|n| u32::try_from(n).ok())
    .unwrap_or(0);
    sub.context_pct = extract_worker_context_pct(obj);
    sub.cost_usd = extract_worker_cost_usd(obj);
    sub.tokens_used = extract_worker_tokens_used(obj);
    let current_tool_parts = extract_progress_current_tool_parts(obj);
    sub.current_tool = current_tool_parts.as_ref().map(|(tool, detail)| {
        if let Some(d) = detail
            && !d.trim().is_empty()
            && !tool.contains(d)
        {
            truncate_summary(&format!("{tool} {d}"), 120)
        } else {
            truncate_summary(tool, 120)
        }
    });
    sub.current_tool_failed = json_bool_flag(
        obj,
        &[
            "currentToolFailed",
            "current_tool_failed",
            "toolFailed",
            "tool_failed",
        ],
    );
    sub.metric_headline = json_str_field(
        obj,
        &["metricHeadline", "metric_headline", "metric", "headline"],
    )
    .map(str::to_string);
    sub.progress_pct = json_pct_u8(obj, &["progressPct", "progress_pct", "progress"]);
    sub.prompt = extract_worker_prompt(obj);
    sub.is_background =
        default_background || kind == AgentWorkerKind::BackgroundJob || is_background_flag(obj);
    sub.pid = json_u64_field(obj, &["pid"]).and_then(|n| u32::try_from(n).ok());
    sub.exit_code = obj
        .get("exitCode")
        .or_else(|| obj.get("exit_code"))
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok());
    sub.log_path = json_str_field(obj, &["logPath", "log_path"]).map(str::to_string);
    sub.bytes_written = json_u64_field(obj, &["bytesWritten", "bytes_written"]);
    sub.cwd = json_str_field(obj, &["cwd"]).map(str::to_string);
    sub.replace_output_log = json_str_field(obj, &["outputMode", "output_mode"])
        .is_some_and(|m| m.eq_ignore_ascii_case("snapshot"));

    if let Some(thinking) = json_str_field(
        obj,
        &["thinking", "reasoning", "thinkingText", "thinking_text"],
    ) {
        append_bounded_worker_output(&mut sub.thinking_text, thinking);
    }

    // Parse live/final output strictly from output/telemetry fields — NEVER from prompt/task/assignment.
    let recent_output = obj
        .get("recentOutput")
        .or_else(|| obj.get("recent_output"))
        .map(extract_recent_output_string)
        .unwrap_or_default();
    let direct_output = obj
        .get("output")
        .or_else(|| obj.get("delta"))
        .or_else(|| obj.get("chunk"))
        .or_else(|| obj.get("stdout"))
        .or_else(|| obj.get("stderr"))
        .or_else(|| obj.get("result"))
        .or_else(|| obj.get("text"))
        .map(|v| extract_content_string(Some(v)))
        .unwrap_or_default();
    let error_output = obj
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    if !direct_output.trim().is_empty() {
        append_bounded_worker_output(&mut sub.output_log, &direct_output);
    } else if !recent_output.trim().is_empty() {
        append_bounded_worker_output(&mut sub.output_log, &recent_output);
    }
    if !error_output.is_empty() && !sub.output_log.contains(error_output) {
        append_bounded_worker_output(&mut sub.output_log, error_output);
    }

    sub.preview = json_str_field(
        obj,
        &[
            "preview",
            "summary",
            "statusText",
            "status_text",
            "description",
            "task",
            "prompt",
        ],
    )
    .map(|s| truncate_summary(s, 140))
    .or_else(|| {
        sub.output_log
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .map(|l| truncate_summary(l, 140))
    });

    for key in ["steps", "recentTools", "recent_tools"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for item in arr {
                if let Some(step) = parse_worker_step_value(item, now) {
                    push_bounded_worker_step(&mut sub.steps, step);
                }
            }
        }
    }

    // Add/update the live active tool as a Running step so subagent tool execution shows immediately.
    if sub.status == ToolCallStatus::Running
        && !sub.steps.iter().any(|step| step.call_id.is_some())
        && let Some((tool_name, tool_detail)) = current_tool_parts
    {
        let step_status = if sub.current_tool_failed {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Running
        };
        push_bounded_worker_step(
            &mut sub.steps,
            AgentWorkerStep {
                call_id: None,
                label: tool_name,
                status: step_status,
                detail: tool_detail,
                timestamp_ms: now,
            },
        );
    }

    sub.step_count = sub.step_count.max(sub.steps.len() as u32);

    Some(sub)
}

fn parse_worker_event_json(ev_type: &str, json: &Value) -> Option<Vec<AgentStreamEvent>> {
    let is_job = matches!(
        ev_type,
        "background_job_start"
            | "background_job_update"
            | "background_job_end"
            | "job_start"
            | "job_update"
            | "job_end"
    );
    let is_subagent = matches!(
        ev_type,
        "subagent_start"
            | "subagent_update"
            | "subagent_progress"
            | "subagent_tool_start"
            | "subagent_tool_end"
            | "subagent_end"
    );
    if !is_job && !is_subagent {
        return None;
    }

    let default_kind = if is_job {
        AgentWorkerKind::BackgroundJob
    } else {
        AgentWorkerKind::Subagent
    };
    let is_end = matches!(ev_type, "subagent_end" | "background_job_end" | "job_end");
    let is_start = matches!(
        ev_type,
        "subagent_start" | "background_job_start" | "job_start"
    );
    let default_status = if is_end {
        if json_bool_flag(json, &["isError", "is_error", "failed"]) {
            ToolCallStatus::Failed
        } else {
            ToolCallStatus::Succeeded
        }
    } else {
        ToolCallStatus::Running
    };

    let fallback_id = Uuid::new_v4().to_string();
    let mut sub = parse_worker_object(json, Some(&fallback_id), default_kind, default_status, is_job)?;
    let now = now_unix_ms();

    if is_start && sub.started_ms == 0 {
        sub.started_ms = now;
    }

    if ev_type == "subagent_tool_start" {
        let tool_name = json_str_field(
            json,
            &["toolName", "tool_name", "tool", "currentTool", "current_tool"],
        )
        .unwrap_or("tool");
        let tool_display = format_current_tool_label(json).unwrap_or_else(|| tool_name.to_string());
        let detail = json_str_field(
            json,
            &["toolSummary", "tool_summary", "command", "path", "summary"],
        )
        .map(|s| truncate_summary(s, 140));
        if json_str_field(json, &["role", "agent", "subagentType", "subagent_type"]).is_none() {
            sub.role.clear();
        }
        sub.prompt = None;
        sub.current_tool = Some(tool_display.clone());
        sub.current_tool_failed = false;
        push_bounded_worker_step(
            &mut sub.steps,
            AgentWorkerStep {
                call_id: None,
                label: tool_display,
                status: ToolCallStatus::Running,
                detail,
                timestamp_ms: now,
            },
        );
    } else if ev_type == "subagent_tool_end" {
        let tool_name = json_str_field(
            json,
            &["toolName", "tool_name", "tool", "currentTool", "current_tool"],
        )
        .unwrap_or("tool");
        let tool_display = format_current_tool_label(json).unwrap_or_else(|| tool_name.to_string());
        let tool_failed = json_bool_flag(
            json,
            &["isError", "is_error", "failed", "toolFailed", "tool_failed"],
        );
        let detail = json_str_field(json, &["summary", "output", "error", "result"])
            .map(|s| truncate_summary(s, 140));
        if json_str_field(json, &["role", "agent", "subagentType", "subagent_type"]).is_none() {
            sub.role.clear();
        }
        sub.prompt = None;
        sub.status = ToolCallStatus::Running;
        sub.current_tool = Some(tool_display.clone());
        sub.current_tool_failed = tool_failed;
        push_bounded_worker_step(
            &mut sub.steps,
            AgentWorkerStep {
                call_id: None,
                label: tool_display,
                status: if tool_failed {
                    ToolCallStatus::Failed
                } else {
                    ToolCallStatus::Succeeded
                },
                detail,
                timestamp_ms: now,
            },
        );
    }

    Some(vec![AgentStreamEvent::SubagentUpdated(sub)])
}

pub(crate) fn extract_nested_worker_arrays(
    container: &Value,
    events: &mut Vec<AgentStreamEvent>,
    default_status: ToolCallStatus,
    parent_call_id: Option<&str>,
    parent_is_subagent: bool,
) -> bool {
    let mut found_any = false;
    let specs: [(&str, AgentWorkerKind, bool); 5] = [
        ("progress", AgentWorkerKind::Subagent, false),
        ("results", AgentWorkerKind::Subagent, false),
        ("subagents", AgentWorkerKind::Subagent, false),
        ("tasks", AgentWorkerKind::Subagent, false),
        (
            "jobs",
            if parent_is_subagent {
                AgentWorkerKind::Subagent
            } else {
                AgentWorkerKind::BackgroundJob
            },
            true,
        ),
    ];
    let mut extracted: Vec<AgentSubagentSummary> = Vec::new();
    for (key, kind, bg) in specs {
        if let Some(arr) = container.get(key).and_then(Value::as_array) {
            for item in arr {
                if let Some(mut sub) = parse_worker_object(item, None, kind, default_status, bg) {
                    if parent_is_subagent {
                        sub.kind = AgentWorkerKind::Subagent;
                    }
                    if let Some(pid) = parent_call_id
                        && pid != sub.id
                    {
                        sub.parent_tool_call_id = Some(pid.to_string());
                    }
                    extracted.push(sub);
                }
            }
        }
    }
    // If a single-worker container reports cost only at the container level (e.g. `details.totalCostUsd`
    // or `details.usage.cost.total`), attribute it cleanly to that worker without double-counting batches.
    if extracted.len() == 1
        && extracted[0].cost_usd.is_none_or(|c| c == 0.0)
        && let Some(container_cost) = extract_worker_cost_usd(container)
        && container_cost > 0.0
    {
        extracted[0].cost_usd = Some(container_cost);
    }
    if !extracted.is_empty() {
        found_any = true;
        for sub in extracted {
            events.push(AgentStreamEvent::SubagentUpdated(sub));
        }
    }
    found_any
}

pub(crate) fn parse_tool_execution_update_json(json: &Value, events: &mut Vec<AgentStreamEvent>) {
    let call_id =
        json_str_field(json, &["toolCallId", "tool_call_id", "callId", "id"]).map(str::to_string);
    let tool_name = json_str_field(json, &["toolName", "tool_name", "name"]).unwrap_or("");
    let lower = tool_name.to_ascii_lowercase();
    let parent_is_subagent = classify_tool_category(tool_name) == ToolCategory::Subagent;

    let mut found_array = false;
    if let Some(details) = json.get("details") {
        found_array |= extract_nested_worker_arrays(
            details,
            events,
            ToolCallStatus::Running,
            call_id.as_deref(),
            parent_is_subagent,
        );
    }
    if let Some(partial) = json.get("partialResult").or_else(|| json.get("partial_result")) {
        if let Some(details) = partial.get("details") {
            found_array |= extract_nested_worker_arrays(
                details,
                events,
                ToolCallStatus::Running,
                call_id.as_deref(),
                parent_is_subagent,
            );
        }
        if !found_array {
            found_array |= extract_nested_worker_arrays(
                partial,
                events,
                ToolCallStatus::Running,
                call_id.as_deref(),
                parent_is_subagent,
            );
        }
    }
    if !found_array {
        found_array |= extract_nested_worker_arrays(
            json,
            events,
            ToolCallStatus::Running,
            call_id.as_deref(),
            parent_is_subagent,
        );
    }
    if found_array {
        return;
    }

    let Some(call_id) = call_id else {
        return;
    };

    let is_explicit_worker = parent_is_subagent
        || is_background_job_tool_name(&lower)
        || is_background_flag(json);
    let default_kind = if parent_is_subagent {
        AgentWorkerKind::Subagent
    } else {
        AgentWorkerKind::BackgroundJob
    };

    let partial = json.get("partialResult").or_else(|| json.get("partial_result"));
    let details = json
        .get("details")
        .or_else(|| partial.and_then(|p| p.get("details")));

    let mut sub = parse_worker_object(
        json,
        Some(&call_id),
        default_kind,
        ToolCallStatus::Running,
        is_background_flag(json),
    )
    .unwrap_or_else(|| AgentSubagentSummary::new(call_id.clone(), String::new(), ToolCallStatus::Running));
    if tool_name.is_empty() && (sub.role == "subagent" || sub.role == "job") {
        sub.role.clear();
    }

    for extra in [partial, details].into_iter().flatten() {
        if let Some(parsed) = parse_worker_object(
            extra,
            Some(&call_id),
            default_kind,
            ToolCallStatus::Running,
            sub.is_background,
        ) {
            merge_worker_summary_fields(&mut sub, parsed, now_unix_ms());
        }
        let content_text = extract_content_string(extra.get("content").or(Some(extra)));
        if !content_text.is_empty() && !extra.is_object() {
            append_bounded_worker_output(&mut sub.output_log, &content_text);
            if sub.preview.is_none() {
                sub.preview = content_text
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .map(|l| truncate_summary(l, 140));
            }
        } else if let Some(content) = extra.get("content") {
            let text = extract_content_string(Some(content));
            if !text.is_empty() {
                append_bounded_worker_output(&mut sub.output_log, &text);
                if sub.preview.is_none() {
                    sub.preview = text
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .map(|l| truncate_summary(l, 140));
                }
            }
        }
    }

    // Never emit a phantom bare `"task"` wrapper card when the update belongs to a batch container
    // with no direct subagent identity/prompt/activity (or only wrapper text like "Running agent ...").
    if parent_is_subagent
        && (lower == "task" || sub.role.eq_ignore_ascii_case("task"))
        && is_generic_task_wrapper(&sub)
    {
        return;
    }
    if is_wait_tool_name(&lower) {
        return;
    }

    if is_explicit_worker {
        events.push(AgentStreamEvent::SubagentUpdated(sub));
    } else {
        events.push(AgentStreamEvent::SubagentProgress(sub));
    }
}

pub(crate) fn push_tool_use_events(
    events: &mut Vec<AgentStreamEvent>,
    call_id: Option<String>,
    name: String,
    input_val: &Value,
) {
    let category = classify_tool_category(&name);
    let summary = summarize_tool_input(&name, input_val);
    let input = serde_json::to_string_pretty(input_val).unwrap_or_else(|_| input_val.to_string());
    let file_path = extract_tool_file_path(input_val);
    let inline_diff = extract_tool_inline_diff(&name, input_val);
    let subagent_role = if category == ToolCategory::Subagent {
        extract_subagent_role(input_val).or_else(|| Some(name.clone()))
    } else {
        None
    };

    events.push(AgentStreamEvent::ToolStart {
        call_id: call_id.clone(),
        name: name.clone(),
        summary: summary.clone(),
        input,
        category,
        file_path,
        inline_diff,
        subagent_role: subagent_role.clone(),
    });

    // Claude TodoWrite (full replacement) vs TaskCreate / TaskUpdate (incremental upsert)
    let lower = name.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "todowrite" | "todo_write" | "todo") {
        let steps = extract_plan_steps_from_value(input_val);
        if !steps.is_empty() {
            events.push(AgentStreamEvent::PlanUpdated(steps));
        }
    } else if matches!(
        lower.as_str(),
        "taskcreate" | "task_create" | "taskupdate" | "task_update"
    ) {
        let from_list = extract_plan_steps_from_value(input_val);
        if !from_list.is_empty() {
            for step in from_list {
                events.push(AgentStreamEvent::PlanStepUpserted(step));
            }
        } else if let Some(step) = extract_plan_step_upsert_from_task_input(&lower, input_val) {
            events.push(AgentStreamEvent::PlanStepUpserted(step));
        }
    }

    let now = now_unix_ms();

    // Multi-agent `task` / single subagent tool calls
    if category == ToolCategory::Subagent {
        let parent_bg = is_background_flag(input_val);
        let parent_model = extract_worker_model(input_val);
        let parent_role = subagent_role.clone().unwrap_or_else(|| name.clone());

        if let Some(tasks) = input_val.get("tasks").and_then(Value::as_array)
            && !tasks.is_empty()
        {
            let base_id = call_id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            for (idx, task) in tasks.iter().enumerate() {
                let task_id = json_str_field(task, &["id", "task_id", "taskId", "name"])
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{base_id}-{idx}"));
                let role = json_str_field(
                    task,
                    &["agent", "subagent_type", "subagentType", "role", "type"],
                )
                .map(str::to_string)
                .unwrap_or_else(|| parent_role.clone());
                let label = json_str_field(task, &["id", "name", "title", "label", "description"])
                    .map(|s| truncate_summary(s, 72));
                let prompt = extract_worker_prompt(task);
                let preview = json_str_field(task, &["description", "assignment", "prompt", "task"])
                    .map(|s| truncate_summary(s, 140));
                let model = extract_worker_model(task).or_else(|| parent_model.clone());
                let is_bg = parent_bg || is_background_flag(task);

                let mut sub = AgentSubagentSummary::new(task_id, role, ToolCallStatus::Running);
                sub.kind = AgentWorkerKind::Subagent;
                sub.parent_tool_call_id = call_id.clone();
                sub.label = label;
                sub.model = model;
                sub.started_ms = now;
                sub.prompt = prompt;
                sub.preview = preview;
                sub.is_background = is_bg;
                events.push(AgentStreamEvent::SubagentUpdated(sub));
            }
            return;
        }

        let label = json_str_field(input_val, &["name", "label", "title", "id", "description"])
            .map(|s| truncate_summary(s, 72));
        let prompt = extract_worker_prompt(input_val);
        // Do not emit a blank phantom `"task"` wrapper card while streaming empty/minimal args;
        // wait for populated args or `tool_execution_update` (`details.progress[]` / `tasks[]` / `results[]`).
        let is_empty_args = input_val.is_null()
            || input_val.as_object().is_some_and(|m| m.is_empty());
        if label.is_none()
            && prompt.is_none()
            && (parent_role.eq_ignore_ascii_case("task")
                || lower == "task"
                || is_empty_args)
        {
            return;
        }

        let preview = json_str_field(input_val, &["description", "prompt", "task", "assignment"])
            .map(|s| truncate_summary(s, 140))
            .or(Some(summary));
        let mut sub = AgentSubagentSummary::new(
            call_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            parent_role,
            ToolCallStatus::Running,
        );
        sub.kind = AgentWorkerKind::Subagent;
        sub.label = label;
        sub.model = parent_model;
        sub.started_ms = now;
        sub.prompt = prompt;
        sub.preview = preview;
        sub.is_background = parent_bg;
        events.push(AgentStreamEvent::SubagentUpdated(sub));
        return;
    }

    // Background shell / python / explicit job tools
    if is_background_job_tool_name(&lower)
        || (is_shell_or_python_tool(&lower) && is_background_flag(input_val))
    {
        if matches!(lower.as_str(), "await_jobs" | "wait_jobs" | "check_job" | "job_status") {
            let found = extract_nested_worker_arrays(
                input_val,
                events,
                ToolCallStatus::Running,
                call_id.as_deref(),
                false,
            );
            if !found
                && let Some(job_id) = json_str_field(input_val, &["job_id", "jobId", "id"])
                && let Some(mut sub) = parse_worker_object(
                    input_val,
                    Some(job_id),
                    AgentWorkerKind::BackgroundJob,
                    ToolCallStatus::Running,
                    true,
                )
            {
                sub.role = String::new();
                events.push(AgentStreamEvent::SubagentUpdated(sub));
            }
            return;
        }

        let cmd = extract_worker_prompt(input_val);
        let label = json_str_field(input_val, &["description", "label", "name", "title"])
            .map(|s| truncate_summary(s, 72))
            .or_else(|| cmd.as_deref().map(|c| truncate_summary(c, 42)));
        // Do not emit an empty phantom `bg_run` launcher card during streaming `toolcall_start`
        // before arguments arrive; wait for `tool_execution_start` (with command + toolCallId)
        // or the live `emu.worker` payload.
        let is_empty_args =
            input_val.is_null() || input_val.as_object().is_some_and(|m| m.is_empty());
        if label.is_none() && cmd.is_none() && is_empty_args {
            return;
        }
        let role = json_str_field(input_val, &["job_name", "jobName", "runtime"])
            .unwrap_or(&name)
            .to_string();
        let preview = cmd
            .as_deref()
            .map(|c| truncate_summary(c, 120))
            .or(Some(summary));
        let mut sub = AgentSubagentSummary::new(
            call_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            role,
            ToolCallStatus::Running,
        );
        sub.kind = AgentWorkerKind::BackgroundJob;
        sub.label = label;
        sub.started_ms = now;
        sub.prompt = cmd;
        sub.preview = preview;
        sub.is_background = true;
        events.push(AgentStreamEvent::SubagentUpdated(sub));
    }
}

/// Parses `omp --mode json` (oh-my-pi / pi-coding-agent) JSONL streaming events.
pub(crate) fn parse_omp_json(json: &Value) -> Vec<AgentStreamEvent> {
    let mut events = Vec::new();
    let ev_type = json.get("type").and_then(Value::as_str).unwrap_or("");

    match ev_type {
        "session" => {
            if let Some(sid) = json.get("id").and_then(Value::as_str) {
                let model = json.get("model").and_then(Value::as_str).map(str::to_string);
                events.push(AgentStreamEvent::SessionStarted {
                    session_id: sid.to_string(),
                    model,
                });
            }
        }
        "turn_start" => {
            events.push(AgentStreamEvent::TurnStepStarted);
        }
        "message_start" => {
            if let Some(msg) = json.get("message") {
                if msg.get("role").and_then(Value::as_str) == Some("assistant") {
                    events.push(AgentStreamEvent::TurnStepStarted);
                }
                if let Some(model) = msg.get("model").and_then(Value::as_str) {
                    events.push(AgentStreamEvent::SessionStarted {
                        session_id: String::new(),
                        model: Some(model.to_string()),
                    });
                }
                if msg.get("role").and_then(Value::as_str) == Some("user") {
                    let user_text = extract_content_string(msg.get("content"));
                    let trimmed = user_text.trim();
                    if !trimmed.is_empty() {
                        events.push(AgentStreamEvent::UserMessageInjected(trimmed.to_string()));
                    }
                }
            }
        }
        "thinking_delta" => {
            if let Some(delta) = json
                .get("delta")
                .or_else(|| json.get("text"))
                .and_then(Value::as_str)
                && !delta.is_empty()
            {
                events.push(AgentStreamEvent::ThinkingDelta(delta.to_string()));
            }
        }
        "text_delta" => {
            if let Some(delta) = json
                .get("delta")
                .or_else(|| json.get("text"))
                .and_then(Value::as_str)
                && !delta.is_empty()
            {
                events.push(AgentStreamEvent::TextDelta(delta.to_string()));
            }
        }
        "message_update" => {
            if let Some(ame) = json.get("assistantMessageEvent") {
                let sub_type = ame.get("type").and_then(Value::as_str).unwrap_or("");
                match sub_type {
                    "thinking_delta" => {
                        if let Some(delta) = ame.get("delta").and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            events.push(AgentStreamEvent::ThinkingDelta(delta.to_string()));
                        }
                    }
                    "text_delta" => {
                        if let Some(delta) = ame.get("delta").and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            events.push(AgentStreamEvent::TextDelta(delta.to_string()));
                        }
                    }
                    "error" => {
                        let msg = ame
                            .get("error")
                            .and_then(crate::pi_runtime::extract_assistant_message_error)
                            .or_else(|| {
                                ame.get("error")
                                    .and_then(|e| e.get("errorMessage"))
                                    .and_then(Value::as_str)
                                    .map(|raw| {
                                        crate::pi_runtime::format_provider_error_message(
                                            None, None, raw,
                                        )
                                    })
                            })
                            .or_else(|| {
                                ame.get("reason")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .unwrap_or_else(|| "omp stream error".to_string());
                        events.push(AgentStreamEvent::Error(msg));
                    }
                    _ => {}
                }
            }
        }
        "subagent_lifecycle" | "subagent_progress" => {
            if let Some(ev) = parse_subagent_frame(ev_type, json) {
                events.push(ev);
            } else if let Some(legacy) = parse_worker_event_json(ev_type, json) {
                // Legacy flat `subagent_progress` shape (no nested `progress` object).
                events.extend(legacy);
            }
        }
        // Child agent's full event stream; we only render progress + lifecycle.
        "subagent_event" | "queue_update" => {}
        "irc_message" => {
            if let Some(ev) = parse_irc_message_frame(json) {
                events.push(ev);
            }
        }
        "plan_update" => {
            let steps = extract_plan_steps_from_value(json);
            events.push(AgentStreamEvent::PlanUpdated(steps));
        }
        "subagent_start"
        | "subagent_update"
        | "subagent_tool_start"
        | "subagent_tool_end"
        | "subagent_end"
        | "background_job_start"
        | "background_job_update"
        | "background_job_end"
        | "job_start"
        | "job_update"
        | "job_end" => {
            if let Some(worker_events) = parse_worker_event_json(ev_type, json) {
                events.extend(worker_events);
            }
        }
        "tool_execution_start" => {
            let name = json
                .get("toolName")
                .or_else(|| json.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let call_id = json
                .get("toolCallId")
                .or_else(|| json.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let args_val = json.get("args").cloned().unwrap_or(Value::Null);
            push_tool_use_events(&mut events, call_id, name, &args_val);
        }
        "tool_execution_update" => {
            parse_tool_execution_update_json(json, &mut events);
        }
        "tool_execution_end" => {
            let call_id = json
                .get("toolCallId")
                .or_else(|| json.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let name = json
                .get("toolName")
                .or_else(|| json.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let failed = json
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let result_val = json.get("result");
            let output = extract_content_string(
                result_val
                    .and_then(|r| r.get("content"))
                    .or(result_val),
            );
            let exit_code = extract_exit_code_from_json(json)
                .or_else(|| result_val.and_then(extract_exit_code_from_json))
                .or_else(|| extract_exit_code_from_text(&output));
            let duration_ms = json
                .get("durationMs")
                .or_else(|| json.get("duration_ms"))
                .and_then(Value::as_u64);
            let inline_diff = result_val.and_then(extract_acp_inline_diff);
            let parent_is_subagent = name
                .as_deref()
                .is_some_and(|n| classify_tool_category(n) == ToolCategory::Subagent);
            let is_wait_tool = name
                .as_deref()
                .is_some_and(|n| is_wait_tool_name(&n.trim().to_ascii_lowercase()));
            let output_for_wait = is_wait_tool.then(|| output.clone());
            let is_todo_tool = name.as_deref().is_some_and(|n| {
                matches!(
                    n.trim().to_ascii_lowercase().as_str(),
                    "todowrite" | "todo_write" | "todo" | "plan"
                )
            });
            let output_for_todo = is_todo_tool.then(|| output.clone());
            events.push(AgentStreamEvent::ToolFinished {
                call_id: call_id.clone(),
                name,
                output,
                failed,
                exit_code,
                duration_ms,
                inline_diff,
            });
            let end_status = if failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Succeeded
            };
            // OMP `todo_write` returns the authoritative todo phases/tasks inside `result.details`,
            // or formatted `Tasks:` checklist text in `output`.
            if is_todo_tool {
                let todo_steps = result_val
                    .and_then(|r| r.get("details"))
                    .map(extract_plan_steps_from_value)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        result_val
                            .map(extract_plan_steps_from_value)
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        output_for_todo
                            .as_deref()
                            .map(extract_plan_steps_from_todo_output_text)
                            .filter(|s| !s.is_empty())
                    });
                if let Some(steps) = todo_steps {
                    events.push(AgentStreamEvent::PlanUpdated(steps));
                }
            }
            let worker_events_start = events.len();
            let mut extracted_workers = false;
            if let Some(details) = result_val
                .and_then(|r| r.get("details"))
                .or_else(|| json.get("details"))
            {
                extracted_workers |= extract_nested_worker_arrays(
                    details,
                    &mut events,
                    end_status,
                    call_id.as_deref(),
                    parent_is_subagent,
                );
            }
            if !extracted_workers
                && let Some(res) = result_val
            {
                extracted_workers |= extract_nested_worker_arrays(
                    res,
                    &mut events,
                    end_status,
                    call_id.as_deref(),
                    parent_is_subagent,
                );
            }
            if !extracted_workers {
                extract_nested_worker_arrays(
                    json,
                    &mut events,
                    end_status,
                    call_id.as_deref(),
                    parent_is_subagent,
                );
            }
            if let Some(wait_out) = output_for_wait.as_deref() {
                attach_wait_output_to_extracted_workers(
                    &mut events[worker_events_start..],
                    wait_out,
                );
            }
        }
        "message_end" => {
            let msg = json.get("message");
            let role = msg.and_then(|m| m.get("role")).and_then(Value::as_str);
            let usage_val = msg
                .and_then(|m| m.get("usage"))
                .or_else(|| json.get("usage"));
            if let Some(usage_val) = usage_val {
                let cost_usd = extract_cost_from_object_shallow(usage_val)
                    .or_else(|| extract_cost_from_object_shallow(json));
                if role == Some("toolResult") {
                    if let Some(c) = cost_usd.filter(|c| c.is_finite() && *c > 0.0) {
                        events.push(AgentStreamEvent::MessageCostDelta {
                            cost_usd: c,
                            is_tool_result: true,
                        });
                    }
                } else {
                    let context_window = usage_val
                        .get("contextWindow")
                        .or_else(|| usage_val.get("context_window"))
                        .and_then(Value::as_u64);
                    if let Some(usage) = parse_token_usage(usage_val, Some(0.0), context_window) {
                        events.push(AgentStreamEvent::UsageUpdated(usage));
                    }
                    if let Some(c) = cost_usd.filter(|c| c.is_finite() && *c > 0.0) {
                        events.push(AgentStreamEvent::MessageCostDelta {
                            cost_usd: c,
                            is_tool_result: false,
                        });
                    }
                }
            }
            if let Some(model) = msg
                .and_then(|m| m.get("model"))
                .or_else(|| json.get("model"))
                .and_then(Value::as_str)
            {
                events.push(AgentStreamEvent::SessionStarted {
                    session_id: String::new(),
                    model: Some(model.to_string()),
                });
            }
            if let Some(err) = msg.and_then(crate::pi_runtime::extract_assistant_message_error) {
                events.push(AgentStreamEvent::TurnErrorRecorded(err));
            }
        }
        "turn_end" => {
            let msg = json.get("message");
            let usage_val = msg
                .and_then(|m| m.get("usage"))
                .or_else(|| json.get("usage"));
            if let Some(usage_val) = usage_val {
                let input_tokens = usage_val
                    .get("input")
                    .or_else(|| usage_val.get("input_tokens"))
                    .or_else(|| usage_val.get("totalTokens"))
                    .and_then(Value::as_u64);
                let output_tokens = usage_val
                    .get("output")
                    .or_else(|| usage_val.get("output_tokens"))
                    .and_then(Value::as_u64);
                let cost_usd = extract_cost_from_object_shallow(usage_val)
                    .or_else(|| extract_cost_from_object_shallow(json));
                let context_window = usage_val
                    .get("contextWindow")
                    .or_else(|| usage_val.get("context_window"))
                    .and_then(Value::as_u64);
                events.push(AgentStreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                    cost_usd,
                    context_window,
                });
                if let Some(usage) = parse_token_usage(usage_val, Some(0.0), context_window) {
                    events.push(AgentStreamEvent::UsageUpdated(usage));
                }
            } else {
                events.push(AgentStreamEvent::TurnStepStarted);
            }
            if let Some(model) = msg
                .and_then(|m| m.get("model"))
                .or_else(|| json.get("model"))
                .and_then(Value::as_str)
            {
                events.push(AgentStreamEvent::SessionStarted {
                    session_id: String::new(),
                    model: Some(model.to_string()),
                });
            }
            if let Some(err) = msg.and_then(crate::pi_runtime::extract_assistant_message_error) {
                events.push(AgentStreamEvent::TurnErrorRecorded(err));
            }
        }
        "agent_end" => {
            if json.get("willRetry").and_then(Value::as_bool) == Some(true)
                || json.get("yielded").and_then(Value::as_bool) == Some(false)
                || json.get("isTerminal").and_then(Value::as_bool) == Some(false)
            {
                return events;
            }
            if json.get("willRetry").is_some() {
                if let Some(err) = crate::pi_runtime::extract_agent_end_error(json) {
                    events.push(AgentStreamEvent::TurnErrorRecorded(err));
                }
                return events;
            }
            if let Some(err) = crate::pi_runtime::extract_agent_end_error(json) {
                events.push(AgentStreamEvent::Error(err));
            } else {
                events.push(AgentStreamEvent::TurnComplete);
            }
        }
        "agent_settled" | "session_settled" => {
            events.push(AgentStreamEvent::TurnComplete);
        }
        _ => {
            // Fall back to standard stream-json parser for shared event types (`error`, `result`, etc.)
            return parse_stream_json(json);
        }
    }

    events
}

fn parse_token_usage(
    usage_val: &Value,
    override_cost_usd: Option<f64>,
    override_context_window: Option<u64>,
) -> Option<AgentTokenUsage> {
    let input_tokens = usage_val
        .get("input_tokens")
        .or_else(|| usage_val.get("input"))
        .or_else(|| usage_val.get("inputTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage_val
        .get("output_tokens")
        .or_else(|| usage_val.get("output"))
        .or_else(|| usage_val.get("outputTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read_tokens = usage_val
        .get("cache_read_input_tokens")
        .or_else(|| usage_val.get("cache_read_tokens"))
        .or_else(|| usage_val.get("cacheRead"))
        .or_else(|| usage_val.get("cacheReadTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_tokens = usage_val
        .get("cache_creation_input_tokens")
        .or_else(|| usage_val.get("cache_write_tokens"))
        .or_else(|| usage_val.get("cacheWrite"))
        .or_else(|| usage_val.get("cacheWriteTokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let context_window = override_context_window
        .or_else(|| {
            usage_val
                .get("context_window")
                .or_else(|| usage_val.get("contextWindow"))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0);
    let cost_usd = override_cost_usd
        .or_else(|| {
            usage_val
                .get("cost_usd")
                .or_else(|| usage_val.get("total_cost_usd"))
                .or_else(|| usage_val.get("cost").and_then(|c| c.get("total")))
                .and_then(Value::as_f64)
        })
        .unwrap_or(0.0);

    if input_tokens == 0
        && output_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && context_window == 0
        && cost_usd == 0.0
    {
        return None;
    }

    Some(AgentTokenUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        context_window,
        cost_usd,
    })
}

fn extract_model_usage_context_window(json: &Value) -> Option<u64> {
    if let Some(cw) = json
        .get("context_window")
        .or_else(|| json.get("contextWindow"))
        .and_then(Value::as_u64)
    {
        return Some(cw);
    }
    json.get("modelUsage")
        .and_then(Value::as_object)
        .and_then(|map| {
            map.values().find_map(|entry| {
                entry
                    .get("contextWindow")
                    .or_else(|| entry.get("context_window"))
                    .and_then(Value::as_u64)
            })
        })
}

fn extract_tool_file_path(input: &Value) -> Option<String> {
    input
        .get("file_path")
        .or_else(|| input.get("path"))
        .or_else(|| input.get("Path"))
        .or_else(|| input.get("target_file"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn extract_subagent_role(input: &Value) -> Option<String> {
    input
        .get("subagent_type")
        .or_else(|| input.get("role"))
        .or_else(|| input.get("agent"))
        .or_else(|| input.get("name"))
        .or_else(|| input.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_summary(s, 48))
}

fn extract_tool_inline_diff(name: &str, input: &Value) -> Option<ToolInlineDiff> {
    let lower = name.trim().to_ascii_lowercase();
    let path = extract_tool_file_path(input)?;

    // Standard Edit / str_replace (`old_string` + `new_string` or `oldText` + `newText`)
    if let (Some(old_str), Some(new_str)) = (
        input
            .get("old_string")
            .or_else(|| input.get("oldText"))
            .or_else(|| input.get("old_text"))
            .and_then(Value::as_str),
        input
            .get("new_string")
            .or_else(|| input.get("newText"))
            .or_else(|| input.get("new_text"))
            .and_then(Value::as_str),
    ) {
        return Some(build_inline_diff(&path, old_str, new_str));
    }

    // MultiEdit (`edits: [{ old_string, new_string }]`)
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut old_combined = Vec::new();
        let mut new_combined = Vec::new();
        for edit in edits {
            if let (Some(o), Some(n)) = (
                edit.get("old_string")
                    .or_else(|| edit.get("oldText"))
                    .and_then(Value::as_str),
                edit.get("new_string")
                    .or_else(|| edit.get("newText"))
                    .and_then(Value::as_str),
            ) {
                old_combined.push(o);
                new_combined.push(n);
            }
        }
        if !old_combined.is_empty() {
            return Some(build_inline_diff(
                &path,
                &old_combined.join("\n"),
                &new_combined.join("\n"),
            ));
        }
    }

    // Write / create_file (`content`)
    if matches!(
        lower.as_str(),
        "write" | "write_file" | "create_file" | "edit" | "edit_file"
    ) && let Some(content) = input.get("content").and_then(Value::as_str)
    {
        return Some(build_inline_diff(&path, "", content));
    }

    None
}

fn extract_plan_steps_from_todo_output_text(output: &str) -> Vec<PlanStep> {
    let mut out = Vec::new();
    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        let rest = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .unwrap_or(trimmed);
        let (checked, after_box) = if let Some(r) = rest
            .strip_prefix("[X] ")
            .or_else(|| rest.strip_prefix("[x] "))
        {
            (Some(PlanStepStatus::Completed), r)
        } else if let Some(r) = rest.strip_prefix("[ ] ") {
            (Some(PlanStepStatus::Pending), r)
        } else if let Some(r) = rest.strip_prefix("[-] ") {
            (Some(PlanStepStatus::Skipped), r)
        } else {
            (None, rest)
        };
        let Some(mut status) = checked else {
            continue;
        };
        let mut label = after_box.trim();
        if let Some(stripped) = label
            .strip_suffix("(in progress)")
            .or_else(|| label.strip_suffix("[in_progress]"))
            .or_else(|| label.strip_suffix("(in_progress)"))
        {
            if status == PlanStepStatus::Pending {
                status = PlanStepStatus::InProgress;
            }
            label = stripped.trim();
        } else if let Some(stripped) = label
            .strip_suffix("(completed)")
            .or_else(|| label.strip_suffix("[completed]"))
        {
            status = PlanStepStatus::Completed;
            label = stripped.trim();
        } else if let Some(stripped) = label
            .strip_suffix("(skipped)")
            .or_else(|| label.strip_suffix("[skipped]"))
            .or_else(|| label.strip_suffix("(abandoned)"))
        {
            status = PlanStepStatus::Skipped;
            label = stripped.trim();
        }
        if !label.is_empty() {
            out.push(PlanStep {
                id: format!("todo-{}", out.len() + 1),
                label: label.to_string(),
                status,
            });
        }
    }
    out
}

fn parse_plan_step_entries(arr: &[Value], out: &mut Vec<PlanStep>) {
    for entry in arr {
        let Some(label) = entry
            .get("content")
            .or_else(|| entry.get("label"))
            .or_else(|| entry.get("title"))
            .or_else(|| entry.get("subject"))
            .or_else(|| entry.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };
        let id = entry
            .get("id")
            .or_else(|| entry.get("taskId"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_else(|| format!("step-{}", out.len() + 1));
        let status = entry
            .get("status")
            .and_then(Value::as_str)
            .map(parse_plan_step_status)
            .unwrap_or(PlanStepStatus::Pending);
        out.push(PlanStep { id, label, status });
    }
}

fn extract_plan_steps_from_value(val: &Value) -> Vec<PlanStep> {
    let mut out = Vec::new();
    if let Some(arr) = val
        .get("entries")
        .or_else(|| val.get("steps"))
        .or_else(|| val.get("todos"))
        .or_else(|| val.get("plan"))
        .or_else(|| val.get("tasks"))
        .and_then(Value::as_array)
    {
        parse_plan_step_entries(arr, &mut out);
        if !out.is_empty() {
            return out;
        }
    }
    // OMP `todo` init format: `{ op:"init", list:[{ phase, items:[string] }] }` (all pending)
    if let Some(list) = val.get("list").and_then(Value::as_array) {
        for phase in list {
            if let Some(items) = phase.get("items").and_then(Value::as_array) {
                for item in items {
                    if let Some(label) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        out.push(PlanStep {
                            id: format!("todo-{}", out.len() + 1),
                            label: label.to_string(),
                            status: PlanStepStatus::Pending,
                        });
                    }
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    // OMP `todo_write` phased format: `{ phases: [{ name, tasks: [{ id, content, status }] }] }`
    if let Some(phases) = val.get("phases").and_then(Value::as_array) {
        for phase in phases {
            if let Some(tasks) = phase
                .get("tasks")
                .or_else(|| phase.get("todos"))
                .or_else(|| phase.get("items"))
                .and_then(Value::as_array)
            {
                parse_plan_step_entries(tasks, &mut out);
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    // OMP `todo_write` ops format: `{ ops: [{ op: "replace", phases: [...] }, { op: "add_task", content, ... }] }`
    if let Some(ops) = val.get("ops").and_then(Value::as_array) {
        for op in ops {
            if let Some(phases) = op.get("phases").and_then(Value::as_array) {
                for phase in phases {
                    if let Some(tasks) = phase
                        .get("tasks")
                        .or_else(|| phase.get("todos"))
                        .and_then(Value::as_array)
                    {
                        parse_plan_step_entries(tasks, &mut out);
                    }
                }
            } else if let Some(tasks) = op.get("tasks").and_then(Value::as_array) {
                parse_plan_step_entries(tasks, &mut out);
            } else if op.get("content").and_then(Value::as_str).is_some() {
                parse_plan_step_entries(std::slice::from_ref(op), &mut out);
            }
        }
    }
    out
}

fn extract_plan_step_upsert_from_task_input(tool_lower: &str, input: &Value) -> Option<PlanStep> {
    let label = input
        .get("subject")
        .or_else(|| input.get("title"))
        .or_else(|| input.get("content"))
        .or_else(|| input.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let id = input
        .get("taskId")
        .or_else(|| input.get("task_id"))
        .or_else(|| input.get("id"))
        .and_then(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        });
    let status_opt = input
        .get("status")
        .and_then(Value::as_str)
        .map(parse_plan_step_status);

    match tool_lower {
        "taskcreate" | "task_create" => {
            let label = label?;
            Some(PlanStep {
                id: id.unwrap_or_default(),
                label,
                status: status_opt.unwrap_or(PlanStepStatus::Pending),
            })
        }
        "taskupdate" | "task_update" => {
            let id = id?;
            if label.is_none() && status_opt.is_none() {
                return None;
            }
            Some(PlanStep {
                id,
                label: label.unwrap_or_default(),
                status: status_opt.unwrap_or(PlanStepStatus::Pending),
            })
        }
        _ => None,
    }
}

pub(crate) fn extract_exit_code_from_json(val: &Value) -> Option<i32> {
    val.get("exit_code")
        .or_else(|| val.get("exitCode"))
        .or_else(|| val.get("statusCode"))
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
}

pub(crate) fn extract_exit_code_from_text(text: &str) -> Option<i32> {
    for line in text.lines() {
        let lower = line.trim().to_ascii_lowercase();
        for prefix in [
            "exit code:",
            "exit code ",
            "exit_code:",
            "exit_code=",
            "exited with code ",
            "exited with status ",
            "command exited with code ",
        ] {
            if let Some(idx) = lower.find(prefix) {
                let tail = lower[idx + prefix.len()..].trim();
                let num_str: String = tail
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '-')
                    .collect();
                if let Ok(code) = num_str.parse::<i32>() {
                    return Some(code);
                }
            }
        }
    }
    None
}

fn summarize_tool_input(name: &str, input: &Value) -> String {
    if let Some(cmd) = input
        .get("CommandLine")
        .or_else(|| input.get("command"))
        .or_else(|| input.get("cmd"))
        .and_then(Value::as_str)
    {
        return truncate_summary(cmd, 72);
    }
    if let Some(path) = input
        .get("Path")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("path"))
        .and_then(Value::as_str)
    {
        if path.contains("://") {
            return truncate_summary(path, 72);
        }
        let short = Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path);
        return truncate_summary(short, 72);
    }
    if let Some(query) = input.get("query").and_then(Value::as_str) {
        return truncate_summary(query, 68);
    }
    name.to_string()
}

pub(crate) fn extract_content_string(val: Option<&Value>) -> String {
    let Some(val) = val else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(arr) = val.as_array() {
        let joined: Vec<&str> = arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect();
        if !joined.is_empty() {
            return joined.join("\n");
        }
    }
    val.to_string()
}

fn truncate_summary(s: &str, max_chars: usize) -> String {
    let first_line = s.lines().next().unwrap_or(s).trim();
    if first_line.chars().count() <= max_chars {
        first_line.to_string()
    } else {
        let mut out: String = first_line.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

/// Builds a JSON-RPC 2.0 response envelope for an ACP `session/request_permission` prompt,
/// mapping standard UI decisions (`"allow_once"`, `"allow_always"`, `"deny"`) onto the server's
/// advertised `options` when present.
fn build_permission_rpc_response(
    rpc_id: &Value,
    decision: &str,
    options: &[AgentPermissionOption],
) -> Value {
    let is_deny = decision.eq_ignore_ascii_case("deny")
        || decision.eq_ignore_ascii_case("cancelled")
        || decision.eq_ignore_ascii_case("canceled")
        || decision.eq_ignore_ascii_case("reject_once")
        || decision.eq_ignore_ascii_case("reject_always");

    if !options.is_empty() {
        // 1. Exact optionId match (when UI rendered server-provided optionIds directly).
        if let Some(exact) = options.iter().find(|o| o.option_id == decision) {
            return serde_json::json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {
                    "outcome": {
                        "outcome": "selected",
                        "optionId": exact.option_id
                    }
                }
            });
        }
        // 2. Semantic kind match (`allow_once`, `allow_always`, `reject_once`).
        let desired_kind = if is_deny {
            "reject_once"
        } else if decision.eq_ignore_ascii_case("allow_always") {
            "allow_always"
        } else {
            "allow_once"
        };
        if let Some(matched) = options
            .iter()
            .find(|o| o.kind.eq_ignore_ascii_case(desired_kind))
            .or_else(|| {
                if is_deny {
                    options
                        .iter()
                        .find(|o| o.kind.to_ascii_lowercase().contains("reject"))
                } else {
                    options
                        .iter()
                        .find(|o| o.kind.to_ascii_lowercase().contains("allow"))
                }
            })
        {
            return serde_json::json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {
                    "outcome": {
                        "outcome": "selected",
                        "optionId": matched.option_id
                    }
                }
            });
        }
    }

    if is_deny {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "outcome": {
                    "outcome": "cancelled"
                }
            }
        })
    } else {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "outcome": {
                    "outcome": "selected",
                    "optionId": decision
                }
            }
        })
    }
}

/// Persistent bidirectional ACP 1.0 JSON-RPC 2.0 stdio transport attached to one child process.
struct AcpInput<W = ChildStdin> {
    writer: W,
    backend: AgentBackend,
    cwd: PathBuf,
    session_id: Option<String>,
    existing_session_id: Option<String>,
    next_req_id: u64,
    init_req_id: Option<u64>,
    session_req_id: Option<u64>,
    active_prompt_id: Option<u64>,
    tried_load_session: bool,
    pending_prompt_blocks: Option<Vec<Value>>,
}

impl<W: Write> AcpInput<W> {
    fn new(
        writer: W,
        backend: AgentBackend,
        cwd: PathBuf,
        existing_session_id: Option<String>,
        prompt_blocks: Vec<Value>,
    ) -> Self {
        Self {
            writer,
            backend,
            cwd,
            session_id: None,
            existing_session_id,
            next_req_id: 1,
            init_req_id: None,
            session_req_id: None,
            active_prompt_id: None,
            tried_load_session: false,
            pending_prompt_blocks: Some(prompt_blocks),
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_req_id;
        self.next_req_id = self.next_req_id.saturating_add(1);
        id
    }

    fn write_json(&mut self, value: &Value) -> bool {
        let Ok(mut line) = serde_json::to_string(value) else {
            return false;
        };
        line.push('\n');
        self.write(&line)
    }

    fn write(&mut self, line: &str) -> bool {
        self.writer.write_all(line.as_bytes()).is_ok() && self.writer.flush().is_ok()
    }

    fn send_initialize(&mut self) -> bool {
        let id = self.alloc_id();
        self.init_req_id = Some(id);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {
                        "readTextFile": false,
                        "writeTextFile": false
                    },
                    "terminal": false
                },
                "clientInfo": {
                    "name": "term-emu",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        self.write_json(&req)
    }

    fn send_session_new(&mut self) -> bool {
        let id = self.alloc_id();
        self.session_req_id = Some(id);
        self.tried_load_session = false;
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/new",
            "params": {
                "cwd": self.cwd.to_string_lossy(),
                "mcpServers": []
            }
        });
        self.write_json(&req)
    }

    fn send_session_load(&mut self, sid: &str) -> bool {
        let id = self.alloc_id();
        self.session_req_id = Some(id);
        self.tried_load_session = true;
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/load",
            "params": {
                "sessionId": sid,
                "cwd": self.cwd.to_string_lossy(),
                "mcpServers": []
            }
        });
        self.write_json(&req)
    }

    fn send_prompt_blocks(&mut self, blocks: Vec<Value>) -> bool {
        let Some(sid) = self.session_id.clone() else {
            self.pending_prompt_blocks = Some(blocks);
            return true;
        };
        let id = self.alloc_id();
        self.active_prompt_id = Some(id);
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": blocks
            }
        });
        self.write_json(&req)
    }

    fn send_cancel(&mut self) {
        if let Some(ref sid) = self.session_id {
            let notif = serde_json::json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": {
                    "sessionId": sid
                }
            });
            let _ = self.write_json(&notif);
        }
    }
}

enum RunnerTransport<W = ChildStdin> {
    PiRpc(RpcInput<W>),
    Acp(AcpInput<W>),
}

impl<W: Write> RunnerTransport<W> {
    fn write_line(&mut self, line: &str) -> bool {
        match self {
            Self::PiRpc(rpc) => rpc.write(line),
            Self::Acp(acp) => acp.write(line),
        }
    }
}

fn prepare_acp_prompt_blocks(
    trimmed_text: &str,
    attachments: &[AgentImageAttachment],
) -> Vec<Value> {
    let mut blocks = Vec::new();
    let mut fallback_paths = Vec::new();
    let mut image_blocks = Vec::new();

    for att in attachments {
        if let Some(encoded) = encode_attachment_for_rpc(att) {
            image_blocks.push(encoded);
        } else {
            fallback_paths.push(&att.path);
        }
    }

    let mut text = if trimmed_text.is_empty() && !attachments.is_empty() {
        default_prompt_for_attachments(attachments.len()).to_string()
    } else {
        trimmed_text.to_string()
    };
    for path in fallback_paths {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!("[Attached image: {}]", path.display()));
    }
    if !text.is_empty() {
        blocks.push(serde_json::json!({
            "type": "text",
            "text": text,
        }));
    }
    blocks.extend(image_blocks);
    blocks
}

fn extract_jsonrpc_error_message(err: &Value) -> String {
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

/// Handles one stdout line from an ACP 1.0 stdio server, progressing `initialize` ->
/// `session/load|new` -> `session/prompt` and applying streaming `session/update` /
/// `session/request_permission` events to `state`.
fn handle_acp_stdout_line<W: Write>(
    transport: &mut Option<RunnerTransport<W>>,
    state: &mut MutexGuard<'_, AgentTranscriptState>,
    raw_line: &str,
) -> bool {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };

    // 1. Incoming notifications & server-to-client requests (`method` present).
    if json.get("method").is_some() {
        let events = parse_acp_jsonrpc(&json);
        let changed = !events.is_empty();
        for ev in events {
            apply_stream_event(state, ev);
        }
        return changed;
    }

    // 2. JSON-RPC responses matching our outgoing requests (`id` present, no `method`).
    let Some(resp_id) = json.get("id").and_then(Value::as_u64) else {
        return false;
    };
    let Some(RunnerTransport::Acp(acp)) = transport.as_mut() else {
        return false;
    };

    if acp.init_req_id == Some(resp_id) {
        acp.init_req_id = None;
        if let Some(err) = json.get("error") {
            let msg = format!("ACP initialize failed: {}", extract_jsonrpc_error_message(err));
            apply_stream_event(state, AgentStreamEvent::Error(msg));
            *transport = None;
            return true;
        }
        let result = json.get("result").unwrap_or(&Value::Null);
        let caps = result
            .get("agentCapabilities")
            .or_else(|| result.get("agent_capabilities"))
            .unwrap_or(&Value::Null);
        let supports_load = caps
            .get("loadSession")
            .or_else(|| caps.get("load_session"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let existing_sid = acp.existing_session_id.clone();
        let sent = if supports_load
            && let Some(ref sid) = existing_sid
            && !sid.trim().is_empty()
        {
            acp.send_session_load(sid)
        } else {
            acp.send_session_new()
        };
        if !sent {
            apply_stream_event(
                state,
                AgentStreamEvent::Error("ACP stdin closed during session setup.".to_string()),
            );
            *transport = None;
        }
        return true;
    }

    if acp.session_req_id == Some(resp_id) {
        acp.session_req_id = None;
        if let Some(err) = json.get("error") {
            if acp.tried_load_session {
                // Saved session not found on server; seamlessly create a fresh session instead.
                acp.existing_session_id = None;
                if !acp.send_session_new() {
                    apply_stream_event(
                        state,
                        AgentStreamEvent::Error("ACP stdin closed creating new session.".to_string()),
                    );
                    *transport = None;
                }
                return true;
            }
            let msg = format!(
                "ACP session setup failed: {}",
                extract_jsonrpc_error_message(err)
            );
            apply_stream_event(state, AgentStreamEvent::Error(msg));
            *transport = None;
            return true;
        }

        let result = json.get("result").unwrap_or(&Value::Null);
        let sid = result
            .get("sessionId")
            .or_else(|| result.get("session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| acp.existing_session_id.clone());
        let model = result
            .get("models")
            .and_then(|m| {
                m.get("currentModelId")
                    .or_else(|| m.get("current_model_id"))
                    .and_then(Value::as_str)
            })
            .or_else(|| result.get("model").and_then(Value::as_str))
            .map(str::to_string);

        if let Some(ref s) = sid {
            acp.session_id = Some(s.clone());
            apply_stream_event(
                state,
                AgentStreamEvent::SessionStarted {
                    session_id: s.clone(),
                    model,
                },
            );
        }

        if let Some(blocks) = acp.pending_prompt_blocks.take()
            && !acp.send_prompt_blocks(blocks)
        {
            apply_stream_event(
                state,
                AgentStreamEvent::Error("ACP stdin closed sending prompt.".to_string()),
            );
            *transport = None;
        }
        return true;
    }

    if acp.active_prompt_id == Some(resp_id) {
        acp.active_prompt_id = None;
        if let Some(err) = json.get("error") {
            let msg = extract_jsonrpc_error_message(err);
            apply_stream_event(state, AgentStreamEvent::Error(msg));
            return true;
        }
        if let Some(result) = json.get("result") {
            let usage_val = result
                .get("usage")
                .or_else(|| result.get("_meta").and_then(|m| m.get("usage")))
                .or_else(|| result.get("_meta").and_then(|m| m.get("turnUsage")));
            if let Some(u) = usage_val
                && let Some(usage) = parse_token_usage(u, None, None)
            {
                apply_stream_event(state, AgentStreamEvent::UsageUpdated(usage));
            }
        }
        apply_stream_event(state, AgentStreamEvent::TurnComplete);
        return true;
    }

    false
}

#[derive(PartialEq)]
enum PiPreflight {
    Initial,
    Message(Uuid),
    Ready,
}

/// Scoped to one child. Closing its stdin also drops every not-yet-written RPC line.
struct RpcInput<W = ChildStdin> {
    writer: W,
    is_omp: bool,
    preflight: PiPreflight,
    waiting: VecDeque<(Uuid, String)>,
    initial_echo: bool,
    settled: bool,
}

impl<W: Write> RpcInput<W> {
    fn new(writer: W, is_omp: bool) -> Self {
        Self {
            writer,
            is_omp,
            preflight: PiPreflight::Initial,
            waiting: VecDeque::new(),
            initial_echo: !is_omp,
            settled: false,
        }
    }

    fn write(&mut self, line: &str) -> bool {
        self.writer.write_all(line.as_bytes()).is_ok() && self.writer.flush().is_ok()
    }

    fn submit(
        &mut self,
        state: &mut MutexGuard<'_, AgentTranscriptState>,
        message: PiQueuedMessage,
        images: &[Value],
    ) -> bool {
        if !matches!(state.status, AgentRunStatus::Running) {
            return false;
        }
        // The caller holds active_stdin across submission, so echoes and run changes
        // cannot overtake us while snapshots remain readable during a large image write.
        let ready = self.can_submit(state);
        if !MutexGuard::unlocked(state, || self.write_or_defer(&message, images, ready)) {
            return false;
        }
        state.pi_queued.push(message);
        true
    }

    fn write_or_defer(&mut self, message: &PiQueuedMessage, images: &[Value], ready: bool) -> bool {
        let id = message.id;
        let text = &message.rpc_message;
        if self.is_omp {
            let line = match message.kind {
                PiQueueKind::Steer => format_pi_steer_command_with_images(text, images),
                PiQueueKind::FollowUp => format_pi_follow_up_command_with_images(text, images),
            };
            self.write(&line)
        } else {
            let behavior = match message.kind {
                PiQueueKind::Steer => "steer",
                PiQueueKind::FollowUp => "followUp",
            };
            let line = format_pi_streaming_prompt_command_with_images(
                &format!("mid-queue-{id}"),
                text,
                behavior,
                images,
            );
            if ready {
                if !self.write(&line) {
                    return false;
                }
                self.preflight = PiPreflight::Message(id);
            } else {
                self.waiting.push_back((id, line));
            }
            true
        }
    }

    fn can_submit(&self, state: &AgentTranscriptState) -> bool {
        // Manual compaction rejects prompts. Wait for its end rather than using a queue-only
        // command, which would strand the message if the run settled during compaction.
        self.preflight == PiPreflight::Ready
            && !state.pi_compaction.as_ref().is_some_and(|c| c.active)
    }

    fn acknowledge(&mut self, state: &mut AgentTranscriptState, reply: PiPromptReply) {
        let (id, rejection) = match reply {
            PiPromptReply::InitialReady => {
                if self.preflight == PiPreflight::Initial {
                    self.preflight = PiPreflight::Ready;
                }
                return;
            }
            PiPromptReply::Accepted(id) => {
                if self.preflight == PiPreflight::Message(id) {
                    self.preflight = PiPreflight::Ready;
                    // An echo already followed by settlement needs no second settlement.
                    if self.settled && state.pi_queued.iter().any(|q| q.id == id) {
                        self.settled = false;
                    }
                }
                return;
            }
            PiPromptReply::Handled(id) => (id, None),
            PiPromptReply::Rejected(id, error) => (id, Some(error)),
        };
        if self.preflight == PiPreflight::Message(id) {
            self.preflight = PiPreflight::Ready;
            if let Some(pos) = state.pi_queued.iter().position(|q| q.id == id) {
                let message = state.pi_queued.remove(pos);
                if let Some(error) = rejection {
                    report_unsent(state, message, &format!("Message rejected: {error}"));
                }
            }
        }
    }

    fn advance(&mut self, state: &mut MutexGuard<'_, AgentTranscriptState>) {
        if self.waiting.is_empty() || !self.can_submit(state) {
            return;
        }
        while let Some((id, line)) = self.waiting.pop_front() {
            if MutexGuard::unlocked(state, || self.write(&line)) {
                self.preflight = PiPreflight::Message(id);
                return;
            }
            if let Some(pos) = state.pi_queued.iter().position(|q| q.id == id) {
                let message = state.pi_queued.remove(pos);
                report_unsent(state, message, "Message not sent: Emu RPC stdin closed");
            }
        }
    }
}

fn report_unsent(state: &mut AgentTranscriptState, message: PiQueuedMessage, reason: &str) {
    let content = append_attachment_paths_to_prompt(&message.text, &message.attachments);
    state.items.push(TranscriptItem::SystemNotice {
        id: message.id,
        text: format!("{reason}\n{content}"),
        is_error: true,
        is_info: false,
    });
}

fn report_unconfirmed(state: &mut AgentTranscriptState) {
    for message in std::mem::take(&mut state.pi_queued) {
        report_unsent(state, message, "Message delivery not confirmed:");
    }
}

/// Apply a complete frame before deciding whether to close the pipe. The same lock protects
/// submission and settlement, so no sender can register a message between those decisions.
fn apply_agent_frame<W: Write>(
    input: &mut Option<RpcInput<W>>,
    state: &mut MutexGuard<'_, AgentTranscriptState>,
    is_omp: bool,
    events: Vec<AgentStreamEvent>,
    reply: Option<PiPromptReply>,
) {
    if let (Some(rpc), Some(reply)) = (input.as_mut(), reply) {
        rpc.acknowledge(state, reply);
    }
    let mut fatal = false;
    for mut event in events {
        if let AgentStreamEvent::SessionStatsSynced { includes_subagents, .. } = &mut event {
            *includes_subagents |= is_omp;
        }
        if let Some(rpc) = input.as_mut() {
            match &event {
                AgentStreamEvent::TurnComplete => {
                    rpc.settled = true;
                    rpc.initial_echo = false;
                    if rpc.preflight == PiPreflight::Initial {
                        rpc.preflight = PiPreflight::Ready;
                    }
                    continue;
                }
                AgentStreamEvent::AgentStarted => {
                    rpc.settled = false;
                    if rpc.preflight == PiPreflight::Initial {
                        rpc.preflight = PiPreflight::Ready;
                    }
                }
                AgentStreamEvent::UserMessageInjected(text) if !rpc.is_omp => {
                    let submitted = state.pi_queued.len() - rpc.waiting.len();
                    apply_user_echo(state, text, submitted, std::mem::take(&mut rpc.initial_echo));
                    continue;
                }
                AgentStreamEvent::Error(_) => fatal = true,
                _ => {}
            }
        }
        apply_stream_event(state, event);
    }
    let Some(rpc) = input.as_mut() else {
        return;
    };
    if fatal {
        report_unconfirmed(state);
        *input = None;
        return;
    }
    rpc.advance(state);
    // A preflight still running when the old run settles may start a fresh run or be
    // handled/rejected without one. Never resend it or close stdin before its disposition.
    if rpc.settled && rpc.can_submit(state) && rpc.waiting.is_empty() {
        if matches!(state.status, AgentRunStatus::Running) {
            apply_stream_event(state, AgentStreamEvent::TurnComplete);
        }
        // Background jobs can still stream progress after the foreground run ends.
        if !state.subagents.iter().any(|s| s.status == ToolCallStatus::Running) {
            *input = None;
        }
    }
}

/// Manages spawning and streaming structured coding agent turns in a background thread.
pub struct AgentRunner {
    state: Arc<Mutex<AgentTranscriptState>>,
    active_child: Arc<Mutex<Option<Child>>>,
    active_stdin: Arc<Mutex<Option<RunnerTransport>>>,
    active_control_dir: Arc<Mutex<Option<PathBuf>>>,
    run_generation: Arc<AtomicU64>,
    extra_env: Arc<Mutex<Vec<(String, String)>>>,
    wakeup_cb: Arc<dyn Fn() + Send + Sync>,
}

impl AgentRunner {
    pub fn new(initial_session_id: Option<String>, wakeup_cb: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            state: Arc::new(Mutex::new(AgentTranscriptState {
                session_id: initial_session_id,
                ..AgentTranscriptState::default()
            })),
            active_child: Arc::new(Mutex::new(None)),
            active_stdin: Arc::new(Mutex::new(None)),
            active_control_dir: Arc::new(Mutex::new(None)),
            run_generation: Arc::new(AtomicU64::new(0)),
            extra_env: Arc::new(Mutex::new(Vec::new())),
            wakeup_cb,
        }
    }

    fn cleanup_control_dir(&self) {
        if let Some(dir) = self.active_control_dir.lock().take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Injects extra environment variables (e.g. `TERM_EMU_BROWSER_URL` and `TERM_EMU_BROWSER_TOKEN`)
    /// into every spawned coding agent turn.
    pub fn set_extra_env(&self, env: Vec<(String, String)>) {
        *self.extra_env.lock() = env;
    }

    /// Key routing needs the current dialog, not a clone of the entire transcript.
    pub fn pending_dialog(&self, dismissed: &HashSet<String>) -> Option<PiExtensionUiRequest> {
        self.state.lock().pending_dialog(dismissed).cloned()
    }

    pub fn snapshot(&self) -> AgentTranscriptState {
        self.state.lock().clone()
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state.lock().status, AgentRunStatus::Running)
    }

    pub fn has_running_workers(&self) -> bool {
        self.state
            .lock()
            .subagents
            .iter()
            .any(|w| w.status == ToolCallStatus::Running)
    }

    pub fn session_id(&self) -> Option<String> {
        self.state.lock().session_id.clone()
    }

    /// Clears the active CLI session ID while preserving existing transcript items
    /// (e.g. when handing off a thread to a different coding agent provider).
    pub fn clear_session_id(&self) {
        let mut state = self.state.lock();
        state.session_id = None;
        drop(state);
        (self.wakeup_cb)();
    }

    pub fn toggle_item_collapsed(&self, item_id: Uuid) {
        let mut state = self.state.lock();
        for item in &mut state.items {
            match item {
                TranscriptItem::Thinking { id, collapsed, .. } if *id == item_id => {
                    *collapsed = !*collapsed;
                    break;
                }
                TranscriptItem::ToolCall { id, collapsed, .. } if *id == item_id => {
                    *collapsed = !*collapsed;
                    break;
                }
                _ => {}
            }
        }
        (self.wakeup_cb)();
    }

    /// Marks an active permission prompt as resolved (e.g. `"allow_once"`, `"allow_always"`,
    /// or `"deny"`), writes the JSON-RPC 2.0 response line to the active child's stdin pipe if
    /// connected, clears `last_activity_label` when no unresolved prompts remain, and wakes
    /// listeners.
    pub fn resolve_permission(&self, prompt_id: &str, resolution: impl Into<String>) {
        let res = resolution.into();
        let matched = {
            let mut state = self.state.lock();
            let mut matched_info = None;
            if let Some(prompt) = state
                .active_permissions
                .iter_mut()
                .find(|p| p.id == prompt_id)
            {
                prompt.resolved = Some(res.clone());
                let rpc_id = prompt
                    .rpc_id
                    .clone()
                    .or_else(|| Some(Value::String(prompt.id.clone())));
                matched_info = rpc_id.map(|id| (id, prompt.options.clone()));
            }
            let has_unresolved = state
                .active_permissions
                .iter()
                .any(|p| p.resolved.is_none());
            if !has_unresolved {
                state.last_activity_label = None;
            }
            matched_info
        };

        if let Some((rpc_id, options)) = matched {
            let payload = build_permission_rpc_response(&rpc_id, &res, &options);
            if let Ok(mut line) = serde_json::to_string(&payload) {
                line.push('\n');
                let _ = self.write_stdin_line(&line);
            }
        }
        (self.wakeup_cb)();
    }

    fn write_stdin_line(&self, line: &str) -> bool {
        self.active_stdin
            .lock()
            .as_mut()
            .is_some_and(|transport| transport.write_line(line))
    }

    fn send_queued_message(
        &self,
        kind: PiQueueKind,
        text: &str,
        attachments: Vec<AgentImageAttachment>,
    ) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() && attachments.is_empty() {
            return false;
        }
        let generation = self.run_generation.load(Ordering::Acquire);
        let (rpc_message, images) = prepare_pi_rpc_message_and_images(trimmed, &attachments);
        let message = PiQueuedMessage {
            id: Uuid::new_v4(),
            kind,
            text: trimmed.to_owned(),
            rpc_message,
            attachments,
        };
        let sent = self.active_stdin.lock().as_mut().is_some_and(|transport| {
            let RunnerTransport::PiRpc(rpc) = transport else {
                return false;
            };
            self.run_generation.load(Ordering::Acquire) == generation
                && rpc.submit(&mut self.state.lock(), message, &images)
        });
        (self.wakeup_cb)();
        sent
    }

    /// Returns true if the active RPC session took responsibility for this steer.
    pub fn send_steer(&self, text: &str) -> bool {
        self.send_queued_message(PiQueueKind::Steer, text, Vec::new())
    }

    /// Queues a steer with optional images; only a user-message echo confirms delivery.
    pub fn send_pi_steer_with_images(
        &self,
        text: String,
        attachments: Vec<AgentImageAttachment>,
    ) -> bool {
        self.send_queued_message(PiQueueKind::Steer, &text, attachments)
    }

    /// Sends a mid-turn slash command (e.g. `/mcp`, `/todos`, `/goal`, `/btw`) over `pi --mode rpc`
    /// using `prompt` with `streamingBehavior` (`"steer"` or `"followUp"`). Unlike `steer`,
    /// stock `pi` executes extension commands immediately during streaming without rejecting them.
    pub fn send_pi_mid_turn_command_with_images(
        &self,
        text: String,
        streaming_behavior: &str,
        attachments: Vec<AgentImageAttachment>,
    ) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() && attachments.is_empty() {
            return false;
        }
        let (rpc_message, rpc_images) = prepare_pi_rpc_message_and_images(trimmed, &attachments);
        let id = format!("mid-cmd-{}", now_unix_ms());
        let line = format_pi_streaming_prompt_command_with_images(
            &id,
            &rpc_message,
            streaming_behavior,
            &rpc_images,
        );
        let sent = self.write_stdin_line(&line);
        (self.wakeup_cb)();
        sent
    }

    /// Runs a `!` or `!!` bash command concurrently while a Pi RPC session is already active,
    /// inserting an expanded Bash tool block and streaming output via `bash_execution_update`.
    pub fn send_pi_mid_turn_bash(&self, command: &str, exclude_from_context: bool) -> bool {
        let cmd_trimmed = command.trim();
        if cmd_trimmed.is_empty() {
            return false;
        }
        let call_id = format!("mid-bash-{}", now_unix_ms());
        let line = format_pi_bash_command(&call_id, cmd_trimmed, exclude_from_context);
        let sent = self.write_stdin_line(&line);
        if sent {
            let item_id = Uuid::new_v4();
            let mut state = self.state.lock();
            state.items.push(TranscriptItem::ToolCall {
                id: item_id,
                call_id: Some(call_id),
                name: "bash".to_string(),
                summary: cmd_trimmed.to_string(),
                input: serde_json::json!({
                    "command": cmd_trimmed,
                    "excludeFromContext": exclude_from_context,
                })
                .to_string(),
                output: None,
                status: ToolCallStatus::Running,
                collapsed: false,
                started_ms: now_unix_ms(),
                duration_ms: None,
            });
            state.tool_metadata.insert(
                item_id,
                ToolCallMetadata {
                    category: ToolCategory::Bash,
                    duration_ms: None,
                    exit_code: None,
                    file_path: None,
                    inline_diff: None,
                    subagent_role: None,
                },
            );
            state.last_activity_label = Some(format!("Running {cmd_trimmed}"));
        }
        (self.wakeup_cb)();
        sent
    }

    /// Steers a specific running subagent. On stock `pi` (`emu-subagents`), drops an atomic JSON
    /// command file into `$TERMEMU_EMU_CONTROL_DIR/in/`; on `omp` fallback, also sends the native
    /// `steer_subagent` RPC command over stdin.
    pub fn send_steer_subagent(&self, subagent_id: &str, message: &str) -> bool {
        let trimmed_id = subagent_id.trim();
        let trimmed = message.trim();
        if trimmed_id.is_empty() || trimmed.is_empty() {
            return false;
        }
        let mut delivered = false;
        if let Some(ctrl_dir) = self.active_control_dir.lock().clone() {
            let inbox = ctrl_dir.join("in");
            if std::fs::create_dir_all(&inbox).is_ok() {
                let id_token = format!("{}-{}", now_unix_ms(), Uuid::new_v4().simple());
                let tmp_path = inbox.join(format!("{id_token}.json.tmp"));
                let final_path = inbox.join(format!("{id_token}.json"));
                let payload = serde_json::json!({
                    "type": "steer_subagent",
                    "subagentId": trimmed_id,
                    "message": trimmed,
                });
                if let Ok(bytes) = serde_json::to_vec(&payload)
                    && std::fs::write(&tmp_path, bytes).is_ok()
                    && std::fs::rename(&tmp_path, &final_path).is_ok()
                {
                    delivered = true;
                }
            }
        }
        if let Some(RunnerTransport::PiRpc(rpc)) = self.active_stdin.lock().as_mut()
            && rpc.is_omp
        {
            delivered |= rpc.write(&format_pi_steer_subagent_command(trimmed_id, trimmed));
        }
        (self.wakeup_cb)();
        delivered
    }

    /// Returns true if the active RPC session took responsibility for this follow-up.
    pub fn send_follow_up(&self, text: &str) -> bool {
        self.send_queued_message(PiQueueKind::FollowUp, text, Vec::new())
    }

    /// Queues a follow-up with optional images; only a user-message echo confirms delivery.
    pub fn send_pi_follow_up_with_images(
        &self,
        text: String,
        attachments: Vec<AgentImageAttachment>,
    ) -> bool {
        self.send_queued_message(PiQueueKind::FollowUp, &text, attachments)
    }

    /// Sends a `compact` JSON-RPC command to `active_stdin` to trim conversation context.
    /// Returns `true` if delivered to the active child stdin pipe.
    pub fn send_compact(&self) -> bool {
        self.send_compact_with_instructions(None)
    }

    /// Sends a `compact` JSON-RPC command with optional custom instructions to `active_stdin`.
    pub fn send_compact_with_instructions(&self, custom_instructions: Option<&str>) -> bool {
        let generation = self.run_generation.load(Ordering::Acquire);
        let line = format_pi_compact_command(custom_instructions);
        // Publish the gate before the reader can apply a fast compaction_end/rejection
        // or another sender can submit a prompt to the compacting child.
        let sent = self.active_stdin.lock().as_mut().is_some_and(|transport| {
            let RunnerTransport::PiRpc(rpc) = transport else {
                return false;
            };
            if self.run_generation.load(Ordering::Acquire) != generation || !rpc.write(&line) {
                return false;
            }
            apply_stream_event(
                &mut self.state.lock(),
                AgentStreamEvent::PiCompactionUpdated(PiCompactionStatus {
                    active: true,
                    summary: Some("Compacting context...".to_string()),
                    tokens_before: None,
                    tokens_after: None,
                }),
            );
            true
        });
        (self.wakeup_cb)();
        sent
    }

    /// Sends a `set_thinking_level` JSON-RPC command to `active_stdin` to adjust reasoning
    /// effort mid-session. Returns `true` if delivered to the active child stdin pipe.
    pub fn send_pi_thinking_level(&self, level: PiThinkingLevel) -> bool {
        let line = format_pi_thinking_level_command(level);
        let sent = self.write_stdin_line(&line);
        if sent {
            (self.wakeup_cb)();
        }
        sent
    }

    /// Sends a `set_steering_mode` JSON-RPC command to `active_stdin` mid-session.
    pub fn send_pi_steering_mode(&self, mode: PiQueueMode) -> bool {
        let line = format_pi_set_steering_mode_command(mode);
        self.write_stdin_line(&line)
    }

    /// Sends a `set_follow_up_mode` JSON-RPC command to `active_stdin` mid-session.
    pub fn send_pi_follow_up_mode(&self, mode: PiQueueMode) -> bool {
        let line = format_pi_set_follow_up_mode_command(mode);
        self.write_stdin_line(&line)
    }

    /// Sends a `set_auto_compaction` JSON-RPC command to `active_stdin` mid-session.
    pub fn send_pi_auto_compaction(&self, enabled: bool) -> bool {
        let line = format_pi_set_auto_compaction_command(enabled);
        self.write_stdin_line(&line)
    }

    /// Sends a `set_auto_retry` JSON-RPC command to `active_stdin` mid-session.
    pub fn send_pi_auto_retry(&self, enabled: bool) -> bool {
        let line = format_pi_set_auto_retry_command(enabled);
        self.write_stdin_line(&line)
    }

    /// Sends a `set_model` JSON-RPC command to `active_stdin` to switch provider/model live
    /// during an active Pi/OMP RPC session.
    pub fn send_pi_set_model(&self, provider: &str, model_id: &str) -> Result<(), String> {
        let provider = provider.trim();
        let model_id = model_id.trim();
        if provider.is_empty() || model_id.is_empty() {
            return Err("Provider and model ID must both be non-empty.".to_string());
        }
        let line = format_pi_set_model_command(provider, model_id);
        if self.write_stdin_line(&line) {
            {
                let mut state = self.state.lock();
                state.active_model = Some(model_id.to_string());
                state.model_name = Some(model_id.to_string());
            }
            (self.wakeup_cb)();
            Ok(())
        } else {
            Err("No active Emu RPC session to switch models on.".to_string())
        }
    }

    /// Resolves a pending [`PiExtensionUiRequest`] by `id` and writes the corresponding
    /// `extension_ui_response` JSON-RPC line to `active_stdin` if connected (for dialog methods).
    /// Returns `true` if delivered to the active child stdin pipe (or if the request is a
    /// fire-and-forget notification/status that requires no RPC reply).
    pub fn respond_extension_ui(&self, id: &str, value: Option<String>) -> bool {
        let mut is_dialog = true;
        {
            let mut state = self.state.lock();
            let resolved_label = value
                .clone()
                .unwrap_or_else(|| "cancelled".to_string());
            if let Some(req) = state.pi_ui_requests.iter_mut().find(|r| r.id == id) {
                is_dialog = req.method.is_interactive_dialog();
                req.resolved = Some(resolved_label);
            }
            let has_unresolved = state
                .pi_ui_requests
                .iter()
                .any(|r| r.resolved.is_none() && r.method.is_interactive_dialog());
            if !has_unresolved
                && state
                    .last_activity_label
                    .as_deref()
                    .is_some_and(|l| l.starts_with("Awaiting input:"))
            {
                state.last_activity_label = None;
            }
        }
        let sent = if is_dialog {
            let line = format_pi_extension_ui_response(id, value.as_deref());
            self.write_stdin_line(&line)
        } else {
            true
        };
        (self.wakeup_cb)();
        sent
    }

    /// Updates the live permission policy mode (`policy-mode.json`) in the active Emu control
    /// directory so mid-turn switches to `Bypass` / `Yolo` / `Accept Edits` take effect
    /// immediately without restarting the turn.
    pub fn update_active_policy_mode(&self, mode: AgentMode, tool_approval: &str) {
        let Some(ctrl_dir) = self.active_control_dir.lock().clone() else {
            return;
        };
        let payload = serde_json::json!({
            "mode": agent_mode_env_value(mode),
            "toolApproval": effective_tool_approval_value(mode, tool_approval),
        });
        let tmp_path = ctrl_dir.join(format!("policy-mode-{}.tmp", Uuid::new_v4().simple()));
        let final_path = ctrl_dir.join("policy-mode.json");
        if std::fs::write(&tmp_path, payload.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp_path, &final_path);
        }
    }

    pub fn clear_thread(&self) {
        self.replace_transcript(AgentTranscriptState::default());
    }

    fn replace_transcript(&self, state: AgentTranscriptState) {
        let mut input = self.active_stdin.lock();
        self.retire_run(&mut input, "Stopped by user");
        *self.state.lock() = state;
        drop(input);
        (self.wakeup_cb)();
    }

    /// Stops any active turn and restores a persisted transcript snapshot so the user
    /// can inspect and resume a prior session cleanly.
    pub fn load_history_snapshot(
        &self,
        session_id: Option<String>,
        items: Vec<TranscriptItem>,
        total_turns: u32,
        total_cost_usd: Option<f64>,
    ) {
        self.load_history_snapshot_with_plan(
            session_id,
            items,
            total_turns,
            total_cost_usd,
            Vec::new(),
        );
    }

    /// Stops any active turn and restores a persisted transcript snapshot along with that
    /// session's own saved todo/plan checklist steps.
    pub fn load_history_snapshot_with_plan(
        &self,
        session_id: Option<String>,
        items: Vec<TranscriptItem>,
        total_turns: u32,
        total_cost_usd: Option<f64>,
        plan_steps: Vec<PlanStep>,
    ) {
        let mut tool_metadata = HashMap::new();
        for item in &items {
            if let Some(meta) = item.tool_metadata() {
                tool_metadata.insert(item.id(), meta);
            }
        }
        self.replace_transcript(AgentTranscriptState {
            items,
            status: AgentRunStatus::Idle,
            session_id,
            total_turns,
            total_cost_usd,
            token_usage: AgentTokenUsage {
                cost_usd: total_cost_usd
                    .filter(|c| c.is_finite() && *c > 0.0)
                    .unwrap_or(0.0),
                ..AgentTokenUsage::default()
            },
            tool_metadata,
            plan_steps,
            ..AgentTranscriptState::default()
        });
    }

    pub fn stop(&self) {
        self.retire_run(&mut self.active_stdin.lock(), "Stopped by user");
        (self.wakeup_cb)();
    }

    // Invalidate the old reader even when the foreground is idle: a lingering RPC
    // child can still emit worker frames or finalize its turn on EOF.
    fn retire_run(&self, input: &mut Option<RunnerTransport>, worker_reason: &str) -> u64 {
        let generation = self.run_generation.fetch_add(1, Ordering::AcqRel) + 1;
        match input.take() {
            Some(RunnerTransport::PiRpc(mut rpc)) => {
                rpc.write(&format_pi_abort_bash_command());
            }
            Some(RunnerTransport::Acp(mut acp)) => {
                acp.send_cancel();
            }
            None => {}
        }
        if let Some(mut child) = self.active_child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.cleanup_control_dir();
        let mut state = self.state.lock();
        let now = now_unix_ms();
        finalize_orphaned_running_workers(&mut state.subagents, now, worker_reason);
        cancel_pending_interactive_pi_ui(&mut state);
        report_unconfirmed(&mut state);
        state.pi_retry = None;
        if let Some(compaction) = &mut state.pi_compaction {
            compaction.active = false;
        }
        if matches!(state.status, AgentRunStatus::Running) {
            state.freeze_turn_duration_at(now);
            state.status = AgentRunStatus::Idle;
            state.last_activity_label = None;
            state.items.push(TranscriptItem::SystemNotice {
                id: Uuid::new_v4(),
                text: "Stopped by user.".to_string(),
                is_error: false,
                is_info: false,
            });
        }
        generation
    }

    /// Sends a user prompt turn to the selected local coding agent CLI using default harness
    /// settings and streams structured output.
    pub fn send_prompt(
        &self,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        cwd: &Path,
        prompt: String,
    ) -> Result<()> {
        self.send_prompt_with_config(
            backend,
            mode,
            effort,
            cwd,
            prompt,
            &AgentHarnessSettings::default(),
        )
    }

    /// Sends a user prompt turn to the selected local coding agent CLI honoring
    /// [`AgentHarnessSettings`] (custom binaries, model override, protocol mode, extra CLI flags)
    /// and streams structured output.
    #[allow(clippy::too_many_arguments)]
    pub fn send_prompt_with_config(
        &self,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        cwd: &Path,
        prompt: String,
        config: &AgentHarnessSettings,
    ) -> Result<()> {
        self.send_prompt_with_attachments(
            backend,
            mode,
            effort,
            cwd,
            prompt,
            Vec::new(),
            config,
        )
    }

    /// Sends a user prompt turn with optional image attachments to the selected local coding
    /// agent CLI honoring [`AgentHarnessSettings`] and streams structured output.
    #[allow(clippy::too_many_arguments)]
    pub fn send_prompt_with_attachments(
        &self,
        backend: AgentBackend,
        mode: AgentMode,
        effort: AgentEffort,
        cwd: &Path,
        prompt: String,
        attachments: Vec<AgentImageAttachment>,
        config: &AgentHarnessSettings,
    ) -> Result<()> {
        let trimmed = prompt.trim().to_string();
        if trimmed.is_empty() && attachments.is_empty() {
            return Ok(());
        }

        let transport_kind =
            resolve_effective_transport(backend, config.protocol_mode, config);

        // Fast path: reuse an already-initialized idle ACP stdio session for the same backend & cwd!
        if transport_kind == EffectiveAgentTransport::Acp {
            let mut input = self.active_stdin.lock();
            let can_reuse = matches!(
                input.as_ref(),
                Some(RunnerTransport::Acp(acp))
                    if acp.backend == backend
                        && acp.cwd == cwd
                        && acp.session_id.is_some()
                        && acp.active_prompt_id.is_none()
            ) && self
                .active_child
                .lock()
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)));

            if can_reuse {
                let blocks = prepare_acp_prompt_blocks(&trimmed, &attachments);
                {
                    let mut state = self.state.lock();
                    state.items.push(TranscriptItem::UserPrompt {
                        id: Uuid::new_v4(),
                        text: trimmed.clone(),
                        timestamp_ms: now_unix_ms(),
                        attachments: attachments.clone(),
                    });
                    state.total_turns += 1;
                    state.status = AgentRunStatus::Running;
                    state.run_started_ms = Some(now_unix_ms());
                    state.last_turn_duration_ms = None;
                    state.last_activity_label = Some("Thinking...".to_string());
                    state.pending_turn_error = None;
                }
                let sent = if let Some(RunnerTransport::Acp(acp)) = input.as_mut() {
                    acp.send_prompt_blocks(blocks)
                } else {
                    false
                };
                drop(input);
                if sent {
                    (self.wakeup_cb)();
                    return Ok(());
                }
            }
        }

        let mut input = self.active_stdin.lock();
        let my_gen = self.retire_run(&mut input, "Stopped when next turn started");

        // --- ACP 1.0 Bidirectional Stdio Path ---
        if transport_kind == EffectiveAgentTransport::Acp {
            let Some((acp_program, acp_base_args)) = resolve_acp_command(backend, config) else {
                let mut state = self.state.lock();
                state.items.push(TranscriptItem::UserPrompt {
                    id: Uuid::new_v4(),
                    text: trimmed,
                    timestamp_ms: now_unix_ms(),
                    attachments,
                });
                let msg = format!(
                    "{} ACP server was not found on PATH. Install `{}` (or switch protocol to CLI) to run {}.",
                    backend.display_name(),
                    backend.binary_name(),
                    backend.display_name(),
                );
                state.items.push(TranscriptItem::SystemNotice {
                    id: Uuid::new_v4(),
                    text: msg.clone(),
                    is_error: true,
                    is_info: false,
                });
                state.status = AgentRunStatus::Error(msg);
                drop(state);
                drop(input);
                (self.wakeup_cb)();
                return Ok(());
            };

            let existing_session_id = {
                let mut state = self.state.lock();
                state.items.push(TranscriptItem::UserPrompt {
                    id: Uuid::new_v4(),
                    text: trimmed.clone(),
                    timestamp_ms: now_unix_ms(),
                    attachments: attachments.clone(),
                });
                state.total_turns += 1;
                state.status = AgentRunStatus::Running;
                state.run_started_ms = Some(now_unix_ms());
                state.last_turn_duration_ms = None;
                state.last_activity_label = Some("Connecting via ACP...".to_string());
                state.pi_ui_requests.clear();
                state.pi_retry = None;
                state.pending_turn_error = None;
                state.session_id.clone()
            };
            drop(input);
            (self.wakeup_cb)();

            let mut cmd = build_acp_command(
                backend,
                &acp_program,
                &acp_base_args,
                mode,
                effort,
                cwd,
                config,
            );
            let mut input = self.active_stdin.lock();
            if self.run_generation.load(Ordering::Acquire) != my_gen {
                return Ok(());
            }
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for (k, v) in self.extra_env.lock().iter() {
                cmd.env(k, v);
            }

            let mut child = match cmd
                .spawn()
                .with_context(|| format!("failed to spawn ACP server {}", acp_program.display()))
            {
                Ok(child) => child,
                Err(err) => {
                    apply_stream_event(
                        &mut self.state.lock(),
                        AgentStreamEvent::Error(format!("{err:#}")),
                    );
                    drop(input);
                    (self.wakeup_cb)();
                    return Err(err);
                }
            };

            let stdin = child.stdin.take();
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let prompt_blocks = prepare_acp_prompt_blocks(&trimmed, &attachments);

            let Some(writer) = stdin else {
                let _ = child.kill();
                apply_stream_event(
                    &mut self.state.lock(),
                    AgentStreamEvent::Error("ACP child process did not expose stdin.".to_string()),
                );
                drop(input);
                (self.wakeup_cb)();
                return Ok(());
            };

            let mut acp = AcpInput::new(
                writer,
                backend,
                cwd.to_path_buf(),
                existing_session_id,
                prompt_blocks,
            );
            if !acp.send_initialize() {
                let _ = child.kill();
                apply_stream_event(
                    &mut self.state.lock(),
                    AgentStreamEvent::Error(
                        "Failed to write ACP initialize handshake to stdin.".to_string(),
                    ),
                );
                drop(input);
                (self.wakeup_cb)();
                return Ok(());
            }

            *input = Some(RunnerTransport::Acp(acp));
            *self.active_child.lock() = Some(child);
            drop(input);

            let stderr_buf = Arc::new(Mutex::new(String::new()));
            if let Some(err_stream) = stderr {
                let stderr_buf = Arc::clone(&stderr_buf);
                thread::Builder::new()
                    .name("agent-acp-stderr".to_string())
                    .spawn(move || {
                        let reader = BufReader::new(err_stream);
                        for line in reader.lines().map_while(Result::ok) {
                            if line.starts_with("WARNING:") {
                                continue;
                            }
                            let mut buf = stderr_buf.lock();
                            if buf.len() < 4096 {
                                if !buf.is_empty() {
                                    buf.push('\n');
                                }
                                buf.push_str(&line);
                            }
                        }
                    })
                    .ok();
            }

            let state_arc = Arc::clone(&self.state);
            let child_arc = Arc::clone(&self.active_child);
            let stdin_arc = Arc::clone(&self.active_stdin);
            let run_gen_arc = Arc::clone(&self.run_generation);
            let wakeup_cb = Arc::clone(&self.wakeup_cb);

            thread::Builder::new()
                .name("agent-acp-stdout".to_string())
                .spawn(move || {
                    if let Some(out_stream) = stdout {
                        let reader = BufReader::new(out_stream);
                        for line in reader.lines().map_while(Result::ok) {
                            if run_gen_arc.load(Ordering::Acquire) != my_gen {
                                return;
                            }
                            let changed = {
                                let mut input = stdin_arc.lock();
                                let mut state = state_arc.lock();
                                if run_gen_arc.load(Ordering::Acquire) != my_gen {
                                    return;
                                }
                                handle_acp_stdout_line(&mut input, &mut state, &line)
                            };
                            if changed {
                                (wakeup_cb)();
                            }
                        }
                    }

                    if run_gen_arc.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    {
                        let mut stdin_guard = stdin_arc.lock();
                        if run_gen_arc.load(Ordering::Acquire) == my_gen {
                            let _ = stdin_guard.take();
                        }
                    }
                    let exit_status = {
                        let mut guard = child_arc.lock();
                        if run_gen_arc.load(Ordering::Acquire) != my_gen {
                            return;
                        }
                        guard.take()
                    }
                    .and_then(|mut c| c.wait().ok());

                    let mut state = state_arc.lock();
                    if run_gen_arc.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    if matches!(state.status, AgentRunStatus::Running) {
                        let now = now_unix_ms();
                        state.freeze_turn_duration_at(now);
                        state.last_activity_label = None;
                        if let Some(st) = exit_status
                            && !st.success()
                        {
                            let err_text = stderr_buf.lock().trim().to_string();
                            let msg = if err_text.is_empty() {
                                format!("ACP agent exited with status {st}")
                            } else {
                                err_text
                            };
                            state.items.push(TranscriptItem::SystemNotice {
                                id: Uuid::new_v4(),
                                text: msg.clone(),
                                is_error: true,
                                is_info: false,
                            });
                            state.status = AgentRunStatus::Error(msg);
                        } else {
                            state.status = AgentRunStatus::Idle;
                        }
                    }
                    drop(state);
                    (wakeup_cb)();
                })
                .context("failed to spawn ACP reader thread")?;

            return Ok(());
        }

        // --- Pi/OMP RPC & Structured CLI JSON Path ---
        let Some(binary_path) = resolve_agent_binary_with_config(backend, config) else {
            let mut state = self.state.lock();
            state.items.push(TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: trimmed,
                timestamp_ms: now_unix_ms(),
                attachments,
            });
            let msg = format!(
                "{} CLI (`{}`) was not found on PATH. Install it or pick another installed backend above.",
                backend.display_name(),
                backend.binary_name()
            );
            state.items.push(TranscriptItem::SystemNotice {
                id: Uuid::new_v4(),
                text: msg.clone(),
                is_error: true,
                is_info: false,
            });
            state.status = AgentRunStatus::Error(msg);
            drop(state);
            drop(input);
            (self.wakeup_cb)();
            return Ok(());
        };

        let is_pi_rpc = transport_kind == EffectiveAgentTransport::PiRpc;
        let slash_compact_instructions = if is_pi_rpc && attachments.is_empty() {
            parse_slash_compact_command(&trimmed).map(|inst| inst.map(str::to_string))
        } else {
            None
        };
        let is_slash_compact = slash_compact_instructions.is_some();

        let existing_session_id = {
            let mut state = self.state.lock();
            if !is_slash_compact {
                state.items.push(TranscriptItem::UserPrompt {
                    id: Uuid::new_v4(),
                    text: trimmed.clone(),
                    timestamp_ms: now_unix_ms(),
                    attachments: attachments.clone(),
                });
                state.total_turns += 1;
            }
            state.status = AgentRunStatus::Running;
            state.run_started_ms = Some(now_unix_ms());
            state.last_turn_duration_ms = None;
            state.last_activity_label = Some(if is_slash_compact {
                "Compacting context...".to_string()
            } else {
                "Thinking...".to_string()
            });
            state.pi_ui_requests.clear();
            state.pi_retry = None;
            state.pending_turn_error = None;
            if is_slash_compact {
                state.pi_compaction = Some(PiCompactionStatus {
                    active: true,
                    summary: Some("Compacting context...".to_string()),
                    tokens_before: None,
                    tokens_after: None,
                });
            } else if let Some(compaction) = &mut state.pi_compaction {
                compaction.active = false;
            }
            state.turn_step_assistant_cost_recorded = false;
            state.current_turn_accumulated_cost_usd = 0.0;
            state.session_id.clone()
        };
        drop(input);
        (self.wakeup_cb)();

        let is_omp = is_omp_binary(&binary_path);
        let uses_rpc_stdin = is_pi_rpc;

        let mut cmd = build_agent_command_with_attachments(
            backend,
            &binary_path,
            mode,
            effort,
            cwd,
            existing_session_id.as_deref(),
            &trimmed,
            &attachments,
            config,
        );
        // Stop, history restore, or a different launch may have won during setup.
        // Publish and initialize only this generation's child, under the same gate.
        let mut input = self.active_stdin.lock();
        if self.run_generation.load(Ordering::Acquire) != my_gen {
            return Ok(());
        }
        if is_pi_rpc {
            let dir = std::env::temp_dir().join(format!("termemu-emu-ctrl-{}", Uuid::new_v4().simple()));
            if std::fs::create_dir_all(dir.join("in")).is_ok() {
                cmd.env("TERMEMU_EMU_CONTROL_DIR", &dir);
                *self.active_control_dir.lock() = Some(dir);
            }
        }
        cmd.stdin(if uses_rpc_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        for (k, v) in self.extra_env.lock().iter() {
            cmd.env(k, v);
        }

        let mut child = match cmd
            .spawn()
            .with_context(|| format!("failed to spawn {}", binary_path.display()))
        {
            Ok(child) => child,
            Err(err) => {
                self.cleanup_control_dir();
                apply_stream_event(
                    &mut self.state.lock(),
                    AgentStreamEvent::Error(format!("{err:#}")),
                );
                drop(input);
                (self.wakeup_cb)();
                return Err(err);
            }
        };

        let stdin = if uses_rpc_stdin {
            child.stdin.take()
        } else {
            None
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        *input = stdin.map(|writer| RunnerTransport::PiRpc(RpcInput::new(writer, is_omp)));
        *self.active_child.lock() = Some(child);

        if let Some(RunnerTransport::PiRpc(rpc)) = input.as_mut() {
            rpc.write("{\"id\":\"init-state\",\"type\":\"get_state\"}\n");
            rpc.write("{\"id\":\"init-stats\",\"type\":\"get_session_stats\"}\n");
            if is_omp {
                rpc.write(&format_pi_subagent_subscription_command("progress"));
            }
            let rpc_line = if let Some(custom_instructions) = slash_compact_instructions {
                format_pi_turn_compact_command("turn-compact", custom_instructions.as_deref())
            } else if attachments.is_empty()
                && let Some((bash_cmd, exclude_ctx)) = parse_bang_bash_command(&trimmed)
            {
                let item_id = Uuid::new_v4();
                {
                    let mut state = self.state.lock();
                    state.items.push(TranscriptItem::ToolCall {
                        id: item_id,
                        call_id: Some("turn-bash".to_string()),
                        name: "bash".to_string(),
                        summary: bash_cmd.to_string(),
                        input: serde_json::json!({
                            "command": bash_cmd,
                            "excludeFromContext": exclude_ctx,
                        })
                        .to_string(),
                        output: None,
                        status: ToolCallStatus::Running,
                        collapsed: false,
                        started_ms: now_unix_ms(),
                        duration_ms: None,
                    });
                    state.tool_metadata.insert(
                        item_id,
                        ToolCallMetadata {
                            category: ToolCategory::Bash,
                            duration_ms: None,
                            exit_code: None,
                            file_path: None,
                            inline_diff: None,
                            subagent_role: None,
                        },
                    );
                    state.last_activity_label = Some(format!("Running {bash_cmd}"));
                }
                format_pi_bash_command("turn-bash", bash_cmd, exclude_ctx)
            } else {
                let (rpc_message, rpc_images) =
                    prepare_pi_rpc_message_and_images(&trimmed, &attachments);
                format_pi_turn_prompt_command_with_images("turn-prompt", &rpc_message, &rpc_images)
            };
            if !rpc.write(&rpc_line) {
                let msg = "Failed to send prompt to Emu RPC stdin.".to_string();
                apply_stream_event(&mut self.state.lock(), AgentStreamEvent::Error(msg));
                input.take();
                if let Some(mut c) = self.active_child.lock().take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                self.cleanup_control_dir();
                drop(input);
                (self.wakeup_cb)();
                return Ok(());
            }
        }
        drop(input);

        // Background stderr collector
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        if let Some(err_stream) = stderr {
            let stderr_buf = Arc::clone(&stderr_buf);
            thread::Builder::new()
                .name("agent-stderr".to_string())
                .spawn(move || {
                    let reader = BufReader::new(err_stream);
                    for line in reader.lines().map_while(Result::ok) {
                        if line.starts_with("WARNING:") {
                            continue;
                        }
                        let mut buf = stderr_buf.lock();
                        if buf.len() < 4096 {
                            if !buf.is_empty() {
                                buf.push('\n');
                            }
                            buf.push_str(&line);
                        }
                    }
                })
                .ok();
        }

        // Background stdout NDJSON reader
        let state_arc = Arc::clone(&self.state);
        let child_arc = Arc::clone(&self.active_child);
        let stdin_arc = Arc::clone(&self.active_stdin);
        let run_gen_arc = Arc::clone(&self.run_generation);
        let wakeup_cb = Arc::clone(&self.wakeup_cb);

        thread::Builder::new()
            .name("agent-stdout".to_string())
            .spawn(move || {
                if let Some(out_stream) = stdout {
                    let reader = BufReader::new(out_stream);
                    for line in reader.lines().map_while(Result::ok) {
                        if run_gen_arc.load(Ordering::Acquire) != my_gen {
                            return;
                        }
                        let (events, reply) =
                            parse_agent_frame(backend, &line, uses_rpc_stdin && !is_omp);
                        if !events.is_empty() || reply.is_some() {
                            {
                                let mut input_guard = stdin_arc.lock();
                                let mut state = state_arc.lock();
                                if run_gen_arc.load(Ordering::Acquire) != my_gen {
                                    return;
                                }
                                let mut rpc_opt = match input_guard.take() {
                                    Some(RunnerTransport::PiRpc(r)) => Some(r),
                                    other => {
                                        *input_guard = other;
                                        None
                                    }
                                };
                                apply_agent_frame(
                                    &mut rpc_opt,
                                    &mut state,
                                    is_omp,
                                    events,
                                    reply,
                                );
                                if let Some(r) = rpc_opt {
                                    *input_guard = Some(RunnerTransport::PiRpc(r));
                                }
                            }
                            (wakeup_cb)();
                        }
                    }
                }

                if run_gen_arc.load(Ordering::Acquire) != my_gen {
                    return;
                }

                {
                    let mut stdin_guard = stdin_arc.lock();
                    if run_gen_arc.load(Ordering::Acquire) == my_gen {
                        let _ = stdin_guard.take();
                    }
                }

                let exit_status = {
                    let mut guard = child_arc.lock();
                    if run_gen_arc.load(Ordering::Acquire) != my_gen {
                        return;
                    }
                    guard.take()
                }
                .and_then(|mut c| c.wait().ok());

                if run_gen_arc.load(Ordering::Acquire) != my_gen {
                    return;
                }

                let mut state = state_arc.lock();
                if run_gen_arc.load(Ordering::Acquire) != my_gen {
                    return;
                }
                // Mark any still-running tool calls complete on EOF
                let now = now_unix_ms();
                for item in &mut state.items {
                    if let TranscriptItem::ToolCall {
                        status,
                        started_ms,
                        duration_ms,
                        ..
                    } = item
                        && *status == ToolCallStatus::Running
                    {
                        *status = ToolCallStatus::Succeeded;
                        *duration_ms = Some(now.saturating_sub(*started_ms));
                    }
                }
                finalize_orphaned_running_workers(
                    &mut state.subagents,
                    now,
                    "Agent process exited before job completed",
                );
                cancel_pending_interactive_pi_ui(&mut state);

                report_unconfirmed(&mut state);
                state.pi_retry = None;
                if let Some(compaction) = &mut state.pi_compaction {
                    compaction.active = false;
                }

                if matches!(state.status, AgentRunStatus::Running) {
                    state.freeze_turn_duration_at(now);
                    state.last_activity_label = None;
                    if let Some(err) = state.pending_turn_error.take() {
                        state.items.push(TranscriptItem::SystemNotice {
                            id: Uuid::new_v4(),
                            text: err.clone(),
                            is_error: true,
                            is_info: false,
                        });
                        state.status = AgentRunStatus::Error(err);
                    } else if let Some(st) = exit_status
                        && !st.success()
                    {
                        let err_text = stderr_buf.lock().trim().to_string();
                        let msg = if err_text.is_empty() {
                            format!("Agent exited with status {}", st)
                        } else {
                            err_text
                        };
                        state.items.push(TranscriptItem::SystemNotice {
                            id: Uuid::new_v4(),
                            text: msg.clone(),
                            is_error: true,
                            is_info: false,
                        });
                        state.status = AgentRunStatus::Error(msg);
                    } else {
                        state.status = AgentRunStatus::Idle;
                    }
                }
                drop(state);
                (wakeup_cb)();
            })
            .context("failed to spawn agent reader thread")?;

        Ok(())
    }
}

impl Drop for AgentRunner {
    fn drop(&mut self) {
        let _ = self.active_stdin.lock().take();
        if let Some(mut child) = self.active_child.lock().take() {
            let _ = child.kill();
        }
    }
}

struct ToolStartPayload {
    call_id: Option<String>,
    name: String,
    category: ToolCategory,
    summary: String,
    input: String,
    file_path: Option<String>,
    inline_diff: Option<ToolInlineDiff>,
    subagent_role: Option<String>,
}

struct ToolFinishedPayload {
    call_id: Option<String>,
    name: Option<String>,
    output: String,
    failed: bool,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    inline_diff: Option<ToolInlineDiff>,
}

fn apply_tool_start(state: &mut AgentTranscriptState, payload: ToolStartPayload) {
    let pretty_action = format_tool_verb(&payload.name);
    state.last_activity_label = Some(
        if payload.summary.is_empty() || payload.summary == payload.name {
            pretty_action
        } else {
            format!("{pretty_action} {}", payload.summary)
        },
    );

    // If a matching call_id already exists (e.g. ACP `tool_call_update` while running),
    // update it in place instead of pushing a duplicate transcript item.
    if let Some(ref cid) = payload.call_id
        && let Some(existing_item) = state.items.iter_mut().rev().find(|item| {
            matches!(
                item,
                TranscriptItem::ToolCall {
                    call_id: Some(existing_cid),
                    ..
                } if existing_cid == cid
            )
        })
    {
        let item_id = existing_item.id();
        if let TranscriptItem::ToolCall {
            summary, input, ..
        } = existing_item
        {
            if !payload.summary.is_empty() {
                *summary = payload.summary;
            }
            if !payload.input.is_empty() {
                *input = payload.input;
            }
        }
        let meta = state.tool_metadata.entry(item_id).or_default();
        if payload.category != ToolCategory::Other {
            meta.category = payload.category;
        }
        if payload.file_path.is_some() {
            meta.file_path = payload.file_path;
        }
        if payload.inline_diff.is_some() {
            meta.inline_diff = payload.inline_diff;
        }
        if payload.subagent_role.is_some() {
            meta.subagent_role = payload.subagent_role;
        }
        return;
    }

    let id = Uuid::new_v4();
    state.items.push(TranscriptItem::ToolCall {
        id,
        call_id: payload.call_id,
        name: payload.name,
        summary: payload.summary,
        input: payload.input,
        output: None,
        status: ToolCallStatus::Running,
        collapsed: true,
        started_ms: now_unix_ms(),
        duration_ms: None,
    });
    state.tool_metadata.insert(
        id,
        ToolCallMetadata {
            category: payload.category,
            duration_ms: None,
            exit_code: None,
            file_path: payload.file_path,
            inline_diff: payload.inline_diff,
            subagent_role: payload.subagent_role,
        },
    );
}

fn apply_tool_finished(state: &mut AgentTranscriptState, payload: ToolFinishedPayload) {
    let now = now_unix_ms();
    let matched_idx = state.items.iter().rposition(|item| match item {
        TranscriptItem::ToolCall {
            call_id: cid,
            status,
            ..
        } => {
            if payload.call_id.is_some() && cid == &payload.call_id {
                true
            } else {
                payload.call_id.is_none() && *status == ToolCallStatus::Running
            }
        }
        _ => false,
    });

    if let Some(idx) = matched_idx {
        let mut computed_duration = None;
        let item_id = state.items[idx].id();
        let mut matched_call_id = None;
        let mut matched_command = None;
        if let TranscriptItem::ToolCall {
            call_id,
            name: item_name,
            summary: item_summary,
            input: item_input,
            output: existing_out,
            status,
            started_ms,
            duration_ms,
            ..
        } = &mut state.items[idx]
        {
            matched_call_id = call_id.clone();
            matched_command = extract_command_from_tool_input_json(item_input).or_else(|| {
                let s = item_summary.trim();
                (!s.is_empty() && !s.eq_ignore_ascii_case(item_name.trim()))
                    .then(|| s.to_string())
            });
            if !payload.output.is_empty() || existing_out.is_none() {
                *existing_out = Some(payload.output.clone());
            }
            *status = if payload.failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Succeeded
            };
            let dur = payload
                .duration_ms
                .unwrap_or_else(|| now.saturating_sub(*started_ms));
            *duration_ms = Some(dur);
            computed_duration = Some(dur);
        }

        let meta = state.tool_metadata.entry(item_id).or_default();
        if computed_duration.is_some() {
            meta.duration_ms = computed_duration;
        }
        if payload.exit_code.is_some() {
            meta.exit_code = payload.exit_code;
        }
        if let Some(diff) = payload.inline_diff {
            if meta.file_path.is_none() {
                meta.file_path = Some(diff.path.clone());
            }
            meta.inline_diff = Some(diff);
        }

        if let Some(ref cid) = payload.call_id.clone().or(matched_call_id) {
            let bg_job_id = extract_backgrounded_job_id(&payload.output);
            let child_ids: Vec<String> = state
                .subagents
                .iter()
                .filter(|s| s.parent_tool_call_id.as_deref() == Some(cid.as_str()))
                .map(|s| s.id.clone())
                .collect();
            let has_children = !child_ids.is_empty();
            if has_children {
                // Remove any temporary wrapper entry matching the parent `task` / `bg_run` tool call id,
                // harvesting its metadata into the live child first.
                let removed_placeholder = state
                    .subagents
                    .iter()
                    .position(|s| s.id == *cid)
                    .map(|pos| state.subagents.remove(pos));
                if child_ids.len() == 1 {
                    let only_child_id = &child_ids[0];
                    if only_child_id != cid {
                        state
                            .worker_id_aliases
                            .insert(cid.clone(), only_child_id.clone());
                    }
                    if let Some(child) = state.subagents.iter_mut().find(|s| s.id == *only_child_id)
                    {
                        if let Some(ref ph) = removed_placeholder {
                            harvest_bg_placeholder_fields(child, ph);
                        }
                        if child.prompt.is_none() && matched_command.is_some() {
                            child.prompt = matched_command.clone();
                        }
                    }
                }
                if bg_job_id.is_none() {
                    let terminal = if payload.failed {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Succeeded
                    };
                    for sub in &mut state.subagents {
                        // Background jobs & background subagents intentionally outlive their launcher
                        // tool call (`bg_run`, `task { background: true }`) and report exit via worker events.
                        if sub.parent_tool_call_id.as_deref() == Some(cid.as_str())
                            && sub.status == ToolCallStatus::Running
                            && !sub.is_background
                            && sub.kind != AgentWorkerKind::BackgroundJob
                        {
                            sub.status = terminal;
                            if sub.duration_ms.is_none() {
                                sub.duration_ms = payload
                                    .duration_ms
                                    .or(computed_duration)
                                    .or_else(|| {
                                        (sub.started_ms > 0)
                                            .then(|| now.saturating_sub(sub.started_ms))
                                    });
                            }
                        }
                    }
                }
            } else if let Some(ref bg_id) = bg_job_id
                && state.subagents.iter().any(|s| s.id == *bg_id)
            {
                // Live worker already exists for `bg_id`; drop the launcher placeholder card and
                // preserve its command/prompt + alias so inspectors stay attached.
                let removed_placeholder = state
                    .subagents
                    .iter()
                    .position(|s| s.id == *cid && s.id != *bg_id)
                    .map(|pos| state.subagents.remove(pos));
                if cid != bg_id {
                    state.worker_id_aliases.insert(cid.clone(), bg_id.clone());
                }
                if let Some(live) = state.subagents.iter_mut().find(|s| s.id == *bg_id) {
                    if let Some(ref ph) = removed_placeholder {
                        harvest_bg_placeholder_fields(live, ph);
                    }
                    if live.parent_tool_call_id.is_none() && cid != bg_id {
                        live.parent_tool_call_id = Some(cid.clone());
                    }
                    if live.prompt.is_none() && matched_command.is_some() {
                        live.prompt = matched_command.clone();
                    }
                }
            } else if let Some(sub) = state.subagents.iter_mut().find(|s| &s.id == cid) {
                if let Some(ref bg_id) = bg_job_id {
                    // Migrate launcher placeholder `cid` to authoritative `bg_id` in place so
                    // subsequent `wait` / `bg_status` / `emu.worker` updates merge cleanly instead
                    // of splitting the job into two cards.
                    if cid != bg_id {
                        sub.parent_tool_call_id = Some(cid.clone());
                        sub.id = bg_id.clone();
                        state.worker_id_aliases.insert(cid.clone(), bg_id.clone());
                    }
                    sub.kind = AgentWorkerKind::BackgroundJob;
                    sub.is_background = true;
                    sub.status = ToolCallStatus::Running;
                    if sub.prompt.is_none() && matched_command.is_some() {
                        sub.prompt = matched_command.clone();
                    }
                    if sub.label.is_none() {
                        sub.label = matched_command
                            .as_deref()
                            .map(|c| truncate_summary(c, 72))
                            .or_else(|| Some(bg_id.clone()));
                    }
                    if !payload.output.is_empty() && !is_task_wrapper_text(&payload.output) {
                        if !is_bg_launcher_boilerplate(&payload.output) {
                            append_bounded_worker_output(&mut sub.output_log, &payload.output);
                        }
                        if sub.preview.is_none() {
                            sub.preview = Some(truncate_summary(&payload.output, 140));
                        }
                    }
                } else {
                    sub.status = if payload.failed {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Succeeded
                    };
                    if sub.duration_ms.is_none() {
                        sub.duration_ms = payload
                            .duration_ms
                            .or(computed_duration)
                            .or_else(|| {
                                (sub.started_ms > 0).then(|| now.saturating_sub(sub.started_ms))
                            });
                    }
                    if !payload.output.is_empty() && !is_task_wrapper_text(&payload.output) {
                        append_bounded_worker_output(&mut sub.output_log, &payload.output);
                        sub.preview = Some(truncate_summary(&payload.output, 140));
                    }
                }
            } else if let Some(bg_id) = bg_job_id {
                let mut sub = AgentSubagentSummary::new(
                    bg_id.clone(),
                    payload.name.clone().unwrap_or_else(|| "bash".to_string()),
                    ToolCallStatus::Running,
                );
                sub.kind = AgentWorkerKind::BackgroundJob;
                sub.is_background = true;
                if cid != &bg_id {
                    sub.parent_tool_call_id = Some(cid.clone());
                    state.worker_id_aliases.insert(cid.clone(), bg_id.clone());
                }
                sub.prompt = matched_command.clone();
                sub.label = matched_command
                    .as_deref()
                    .map(|c| truncate_summary(c, 72))
                    .or(Some(bg_id));
                sub.started_ms = now;
                if !is_bg_launcher_boilerplate(&payload.output) {
                    append_bounded_worker_output(&mut sub.output_log, &payload.output);
                }
                sub.preview = Some(truncate_summary(&payload.output, 140));
                state.subagents.push(sub);
            }
        }
    } else if let Some(tool_name) = payload.name {
        let cid_for_worker = payload.call_id.clone();
        let bg_job_id = extract_backgrounded_job_id(&payload.output);
        let id = Uuid::new_v4();
        let category = classify_tool_category(&tool_name);
        let dur = payload.duration_ms.unwrap_or(0);
        let file_path = payload.inline_diff.as_ref().map(|d| d.path.clone());
        let output_for_worker = payload.output.clone();
        state.items.push(TranscriptItem::ToolCall {
            id,
            call_id: payload.call_id,
            name: tool_name.clone(),
            summary: tool_name,
            input: String::new(),
            output: Some(payload.output),
            status: if payload.failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Succeeded
            },
            collapsed: true,
            started_ms: now,
            duration_ms: Some(dur),
        });
        state.tool_metadata.insert(
            id,
            ToolCallMetadata {
                category,
                duration_ms: Some(dur),
                exit_code: payload.exit_code,
                file_path,
                inline_diff: payload.inline_diff,
                subagent_role: None,
            },
        );
        if let Some(ref cid) = cid_for_worker
            && bg_job_id.is_none()
            && let Some(sub) = state.subagents.iter_mut().find(|s| &s.id == cid)
        {
            sub.status = if payload.failed {
                ToolCallStatus::Failed
            } else {
                ToolCallStatus::Succeeded
            };
            if sub.duration_ms.is_none() {
                sub.duration_ms = Some(dur);
            }
            if !output_for_worker.is_empty() && !is_task_wrapper_text(&output_for_worker) {
                append_bounded_worker_output(&mut sub.output_log, &output_for_worker);
                sub.preview = Some(truncate_summary(&output_for_worker, 140));
            }
        }
    }
}

fn add_main_session_cost(state: &mut AgentTranscriptState, delta_usd: f64) {
    if !delta_usd.is_finite() || delta_usd <= 0.0 {
        return;
    }
    let next = state
        .total_cost_usd
        .filter(|c| c.is_finite() && *c >= 0.0)
        .unwrap_or(0.0)
        + delta_usd;
    state.total_cost_usd = Some(next);
    state.token_usage.cost_usd = next;
    state.current_turn_accumulated_cost_usd += delta_usd;
}

/// Applies a normalized [`AgentStreamEvent`] to an [`AgentTranscriptState`].
pub fn apply_stream_event(state: &mut AgentTranscriptState, event: AgentStreamEvent) {
    match event {
        AgentStreamEvent::SessionStarted { session_id, model } => {
            if !session_id.is_empty() {
                state.session_id = Some(session_id);
            }
            if let Some(m) = model {
                state.model_name = Some(m.clone());
                state.active_model = Some(m);
            }
        }
        AgentStreamEvent::ThinkingDelta(delta) => {
            state.pending_turn_error = None;
            let now = now_unix_ms();
            state.last_activity_label = Some("Thinking...".to_string());
            if let Some(TranscriptItem::Thinking {
                text,
                started_ms,
                duration_ms,
                ..
            }) = state.items.last_mut()
            {
                text.push_str(&delta);
                *duration_ms = Some(now.saturating_sub(*started_ms));
            } else {
                state.items.push(TranscriptItem::Thinking {
                    id: Uuid::new_v4(),
                    text: delta,
                    collapsed: true,
                    started_ms: now,
                    duration_ms: Some(0),
                });
            }
        }
        AgentStreamEvent::TextDelta(delta) => {
            state.pending_turn_error = None;
            state.last_activity_label = Some("Responding...".to_string());
            if let Some(TranscriptItem::AssistantText { text, .. }) = state.items.last_mut() {
                text.push_str(&delta);
            } else {
                state.items.push(TranscriptItem::AssistantText {
                    id: Uuid::new_v4(),
                    text: delta,
                });
            }
        }
        AgentStreamEvent::TextReplace(full) => {
            state.pending_turn_error = None;
            state.last_activity_label = Some("Responding...".to_string());
            if let Some(TranscriptItem::AssistantText { text, .. }) = state.items.last_mut() {
                *text = full;
            } else {
                state.items.push(TranscriptItem::AssistantText {
                    id: Uuid::new_v4(),
                    text: full,
                });
            }
        }
        AgentStreamEvent::ToolStart {
            call_id,
            name,
            summary,
            input,
            category,
            file_path,
            inline_diff,
            subagent_role,
        }
        | AgentStreamEvent::ToolCallStarted {
            call_id,
            name,
            category,
            summary,
            input,
            file_path,
            inline_diff,
            subagent_role,
        } => {
            apply_tool_start(
                state,
                ToolStartPayload {
                    call_id,
                    name,
                    category,
                    summary,
                    input,
                    file_path,
                    inline_diff,
                    subagent_role,
                },
            );
        }
        AgentStreamEvent::ToolFinished {
            call_id,
            name,
            output,
            failed,
            exit_code,
            duration_ms,
            inline_diff,
        }
        | AgentStreamEvent::ToolCallFinished {
            call_id,
            name,
            output,
            failed,
            exit_code,
            duration_ms,
            inline_diff,
        } => {
            apply_tool_finished(
                state,
                ToolFinishedPayload {
                    call_id,
                    name,
                    output,
                    failed,
                    exit_code,
                    duration_ms,
                    inline_diff,
                },
            );
        }
        AgentStreamEvent::BashOutputDelta { call_id, delta } => {
            if let Some(TranscriptItem::ToolCall { output, .. }) =
                state.items.iter_mut().rev().find(|item| {
                    matches!(
                        item,
                        TranscriptItem::ToolCall {
                            call_id: Some(cid),
                            ..
                        } if cid == &call_id
                    )
                })
            {
                const MAX_STREAM_OUTPUT_BYTES: usize = 256 * 1024;
                let buf = output.get_or_insert_with(String::new);
                if buf.len() < MAX_STREAM_OUTPUT_BYTES {
                    let remaining = MAX_STREAM_OUTPUT_BYTES - buf.len();
                    if delta.len() <= remaining {
                        buf.push_str(&delta);
                    } else {
                        let mut cut = remaining;
                        while cut > 0 && !delta.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        buf.push_str(&delta[..cut]);
                    }
                }
            }
        }
        AgentStreamEvent::PlanUpdated(steps) => {
            state.plan_steps = steps;
        }
        AgentStreamEvent::PlanStepUpserted(mut step) => {
            if step.id.trim().is_empty() {
                step.id = (state.plan_steps.len() + 1).to_string();
            }
            if let Some(existing) = state.plan_steps.iter_mut().find(|s| s.id == step.id) {
                existing.status = step.status;
                if !step.label.trim().is_empty() {
                    existing.label = step.label;
                }
            } else if !step.label.trim().is_empty() {
                state.plan_steps.push(step);
            }
        }
        AgentStreamEvent::TurnStepStarted => {
            state.turn_step_assistant_cost_recorded = false;
            state.pending_turn_error = None;
        }
        AgentStreamEvent::MessageCostDelta {
            cost_usd,
            is_tool_result,
        } => {
            if cost_usd.is_finite() && cost_usd > 0.0 {
                add_main_session_cost(state, cost_usd);
                if !is_tool_result {
                    state.turn_step_assistant_cost_recorded = true;
                }
            }
        }
        AgentStreamEvent::SessionStatsSynced {
            total_cost_usd,
            context_tokens,
            context_window,
            includes_subagents,
        } => {
            if let Some(raw_cost) = total_cost_usd.filter(|c| c.is_finite() && *c > 0.0) {
                let main_cost = if includes_subagents {
                    (raw_cost - state.total_subagent_cost_usd()).max(0.0)
                } else {
                    raw_cost
                };
                if main_cost > 0.0 {
                    let reconciled = if state.current_turn_accumulated_cost_usd == 0.0 {
                        main_cost
                    } else {
                        main_cost.max(state.total_cost_usd.unwrap_or(0.0))
                    };
                    state.total_cost_usd = Some(reconciled);
                    state.token_usage.cost_usd = reconciled;
                }
            }
            if let Some(cw) = context_window.filter(|&v| v > 0) {
                state.context_window = Some(cw);
                state.token_usage.context_window = cw;
            }
            if let Some(tok) = context_tokens.filter(|&v| v > 0)
                && state.token_usage.total_context_tokens() == 0
            {
                state.last_tokens_in = Some(tok);
                state.token_usage.input_tokens = tok;
            }
        }
        AgentStreamEvent::Usage {
            input_tokens,
            output_tokens,
            cost_usd,
            context_window,
        } => {
            if let Some(v) = input_tokens {
                state.last_tokens_in = Some(v);
                state.token_usage.input_tokens = v;
            }
            if let Some(v) = output_tokens {
                state.last_tokens_out = Some(v);
                state.token_usage.output_tokens = v;
            }
            if let Some(cost) = cost_usd.filter(|c| c.is_finite() && *c > 0.0)
                && !state.turn_step_assistant_cost_recorded
            {
                add_main_session_cost(state, cost);
            }
            state.turn_step_assistant_cost_recorded = false;
            if let Some(cw) = context_window {
                state.context_window = Some(cw);
                state.token_usage.context_window = cw;
            }
        }
        AgentStreamEvent::UsageUpdated(usage) => {
            if usage.input_tokens > 0 {
                state.last_tokens_in = Some(usage.input_tokens);
                state.token_usage.input_tokens = usage.input_tokens;
            }
            if usage.output_tokens > 0 {
                state.last_tokens_out = Some(usage.output_tokens);
                state.token_usage.output_tokens = usage.output_tokens;
            }
            if usage.cache_read_tokens > 0 {
                state.token_usage.cache_read_tokens = usage.cache_read_tokens;
            }
            if usage.cache_write_tokens > 0 {
                state.token_usage.cache_write_tokens = usage.cache_write_tokens;
            }
            if usage.context_window > 0 {
                state.context_window = Some(usage.context_window);
                state.token_usage.context_window = usage.context_window;
            }
            if usage.cost_usd.is_finite() && usage.cost_usd > 0.0 {
                add_main_session_cost(state, usage.cost_usd);
            }
        }
        AgentStreamEvent::PermissionRequested(prompt) => {
            state.last_activity_label = Some(format!("Awaiting approval: {}", prompt.tool_name));
            if let Some(existing) = state
                .active_permissions
                .iter_mut()
                .find(|p| p.id == prompt.id)
            {
                *existing = prompt;
            } else {
                state.active_permissions.push(prompt);
            }
        }
        AgentStreamEvent::SubagentUpdated(mut summary) => {
            let now = now_unix_ms();
            // If this update targets a launcher placeholder ID that was already migrated to a live
            // worker ID, harvest any missing command/prompt into the live worker and drop the placeholder.
            if is_bg_launcher_placeholder(&summary)
                && let Some(aliased_id) = state.worker_id_aliases.get(&summary.id).cloned()
                && let Some(live) = state.subagents.iter_mut().find(|s| s.id == aliased_id)
            {
                harvest_bg_placeholder_fields(live, &summary);
                return;
            }
            // When a child subagent or background job arrives with a parent tool call id, remove any
            // placeholder wrapper entry whose id equals that parent tool call id, harvesting its
            // prompt/command and recording an alias so an open inspector stays attached.
            if let Some(ref pid) = summary.parent_tool_call_id
                && pid != &summary.id
            {
                if let Some(pos) = state.subagents.iter().position(|s| s.id == *pid) {
                    let placeholder = state.subagents.remove(pos);
                    harvest_bg_placeholder_fields(&mut summary, &placeholder);
                    state
                        .worker_id_aliases
                        .insert(placeholder.id, summary.id.clone());
                } else {
                    state
                        .worker_id_aliases
                        .insert(pid.clone(), summary.id.clone());
                }
            }
            // Also deduplicate orphaned `bg_run` / background `bash` launcher placeholders when
            // the live `bg-*` / `bash-*` worker arrives (e.g. from `emu-background` or `wait`).
            if summary.kind == AgentWorkerKind::BackgroundJob && !is_bg_launcher_placeholder(&summary)
            {
                let summary_id = summary.id.clone();
                let summary_label = summary.label.clone();
                let summary_prompt = summary.prompt.clone();
                let matched_indices: Vec<usize> = state
                    .subagents
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        if s.id == summary_id || !is_bg_launcher_candidate(s, state) {
                            return None;
                        }
                        let mentions_id = s.output_log.contains(&summary_id)
                            || s.preview
                                .as_deref()
                                .is_some_and(|p| p.contains(&summary_id));
                        let same_cmd = bg_commands_match(
                            s.prompt.as_deref().or(s.label.as_deref()),
                            summary_prompt.as_deref().or(summary_label.as_deref()),
                        );
                        (mentions_id || same_cmd).then_some(i)
                    })
                    .collect();
                for idx in matched_indices.into_iter().rev() {
                    let placeholder = state.subagents.remove(idx);
                    harvest_bg_placeholder_fields(&mut summary, &placeholder);
                    state
                        .worker_id_aliases
                        .insert(placeholder.id, summary_id.clone());
                }
            }
            // Ignore late `bg_run` placeholder updates once a live child worker already took over.
            if is_bg_launcher_placeholder(&summary)
                && let Some(live) = state.subagents.iter_mut().find(|s| {
                    s.id != summary.id
                        && (s.parent_tool_call_id.as_deref() == Some(summary.id.as_str())
                            || (!is_bg_launcher_placeholder(s)
                                && s.kind == AgentWorkerKind::BackgroundJob
                                && bg_commands_match(
                                    s.prompt.as_deref().or(s.label.as_deref()),
                                    summary.prompt.as_deref().or(summary.label.as_deref()),
                                )))
                })
            {
                harvest_bg_placeholder_fields(live, &summary);
                let live_id = live.id.clone();
                state.worker_id_aliases.insert(summary.id, live_id);
                return;
            }
            // Ignore late generic `"task"` wrapper updates if children for this call already exist
            // or if the update is just a bare wrapper card with no real subagent content.
            if is_generic_task_wrapper(&summary)
                && (state
                    .subagents
                    .iter()
                    .any(|s| s.parent_tool_call_id.as_deref() == Some(summary.id.as_str()))
                    || is_task_wrapper_text(&summary.output_log)
                    || summary
                        .preview
                        .as_deref()
                        .is_some_and(is_task_wrapper_text))
            {
                return;
            }
            if let Some(existing) = state.subagents.iter_mut().find(|s| s.id == summary.id) {
                merge_worker_summary_fields(existing, summary, now);
            } else {
                if summary.started_ms == 0 {
                    summary.started_ms = now;
                }
                if summary.status != ToolCallStatus::Running && summary.duration_ms.is_none() {
                    summary.duration_ms = Some(0);
                }
                summary.step_count = summary.step_count.max(summary.steps.len() as u32);
                state.subagents.push(summary);
            }
        }
        AgentStreamEvent::SubagentProgress(summary) => {
            let now = now_unix_ms();
            let resolved_id = state.resolve_worker_id(&summary.id).to_string();
            if let Some(existing) = state.subagents.iter_mut().find(|s| s.id == resolved_id) {
                merge_worker_summary_fields(existing, summary, now);
            } else if !summary.output_log.is_empty()
                && let Some(TranscriptItem::ToolCall {
                    output,
                    status: ToolCallStatus::Running,
                    ..
                }) = state.items.iter_mut().rev().find(|item| {
                    matches!(
                        item,
                        TranscriptItem::ToolCall {
                            call_id: Some(cid),
                            ..
                        } if cid == &summary.id
                    )
                })
            {
                let buf = output.get_or_insert_with(String::new);
                append_bounded_worker_output(buf, &summary.output_log);
            }
        }
        AgentStreamEvent::AgentStarted => {
            state.status = AgentRunStatus::Running;
            if state.run_started_ms.is_none() || state.last_turn_duration_ms.is_some() {
                state.run_started_ms = Some(now_unix_ms());
            }
            state.last_turn_duration_ms = None;
            state.pi_retry = None;
            state.pending_turn_error = None;
            if state.last_activity_label.is_none() {
                state.last_activity_label = Some("Thinking...".to_string());
            }
        }
        AgentStreamEvent::PiExtensionUiRequested(req) => {
            if req.method == PiExtensionUiMethod::SetStatus {
                let text = req
                    .message
                    .filter(|m| !m.trim().is_empty())
                    .or_else(|| (!req.title.trim().is_empty()).then_some(req.title));
                state.pi_status_text = text;
            } else {
                if matches!(
                    req.method,
                    PiExtensionUiMethod::Select
                        | PiExtensionUiMethod::Confirm
                        | PiExtensionUiMethod::Input
                        | PiExtensionUiMethod::Editor
                ) {
                    let title = if req.title.trim().is_empty() {
                        "Extension"
                    } else {
                        req.title.trim()
                    };
                    state.last_activity_label = Some(format!("Awaiting input: {title}"));
                }
                if let Some(existing) = state.pi_ui_requests.iter_mut().find(|r| r.id == req.id) {
                    *existing = req;
                } else {
                    state.pi_ui_requests.push(req);
                }
            }
        }
        AgentStreamEvent::PiExtensionUiCancelled(target_id) => {
            if let Some(existing) = state.pi_ui_requests.iter_mut().find(|r| r.id == target_id)
                && existing.resolved.is_none()
            {
                existing.resolved = Some("cancelled".to_string());
            }
            let has_unresolved = state.pi_ui_requests.iter().any(|r| {
                r.resolved.is_none()
                    && matches!(
                        r.method,
                        PiExtensionUiMethod::Select
                            | PiExtensionUiMethod::Confirm
                            | PiExtensionUiMethod::Input
                            | PiExtensionUiMethod::Editor
                    )
            });
            if !has_unresolved
                && state
                    .last_activity_label
                    .as_deref()
                    .is_some_and(|l| l.starts_with("Awaiting input:"))
            {
                state.last_activity_label = None;
            }
        }
        AgentStreamEvent::EmuExtensionAnnounced(ext) => {
            if let Some(existing) = state.emu_extensions.iter_mut().find(|e| e.id == ext.id) {
                existing.version = ext.version;
            } else {
                state.emu_extensions.push(ext);
            }
        }
        AgentStreamEvent::PiCompactionUpdated(compaction) => {
            if compaction.active {
                state.last_activity_label = Some("Compacting context...".to_string());
            } else {
                if state.last_activity_label.as_deref() == Some("Compacting context...") {
                    state.last_activity_label = None;
                }
                if compaction.summary.is_some() {
                    state.pending_turn_error = None;
                }
                if let Some(tokens_after) = compaction.tokens_after {
                    state.last_tokens_in = Some(tokens_after);
                    state.last_tokens_out = Some(0);
                    state.token_usage.input_tokens = tokens_after;
                    state.token_usage.output_tokens = 0;
                    state.token_usage.cache_read_tokens = 0;
                    state.token_usage.cache_write_tokens = 0;
                }
            }
            state.pi_compaction = Some(compaction);
        }
        AgentStreamEvent::PiRetryUpdated(retry) => {
            if let Some(ref r) = retry {
                state.last_activity_label =
                    Some(format!("Retrying ({}/{})...", r.attempt, r.max_retries));
            } else if state
                .last_activity_label
                .as_deref()
                .is_some_and(|l| l.starts_with("Retrying ("))
            {
                state.last_activity_label = None;
            }
            state.pi_retry = retry;
        }
        AgentStreamEvent::PiStatusUpdated(text) => {
            state.pi_status_text = text;
        }
        AgentStreamEvent::PiExtensionNotify {
            text,
            is_error,
            is_info,
        } => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                // Avoid repeating the exact same MCP startup attention banner on every turn.
                let is_repeated_mcp_banner = trimmed.starts_with("MCP servers need attention:")
                    && state.items.iter().any(|item| {
                        matches!(
                            item,
                            TranscriptItem::SystemNotice { text: existing, .. }
                                if existing.trim() == trimmed
                        )
                    });
                if !is_repeated_mcp_banner {
                    state.items.push(TranscriptItem::SystemNotice {
                        id: Uuid::new_v4(),
                        text: trimmed.to_string(),
                        is_error,
                        is_info,
                    });
                }
            }
        }
        AgentStreamEvent::Notice(msg) => {
            state.pi_status_text = Some(msg.clone());
            state.items.push(TranscriptItem::SystemNotice {
                id: Uuid::new_v4(),
                text: msg,
                is_error: false,
                is_info: false,
            });
        }
        AgentStreamEvent::TurnErrorRecorded(msg) => {
            state.pending_turn_error = Some(msg);
        }
        AgentStreamEvent::Error(msg) => {
            state.pending_turn_error = None;
            state.freeze_turn_duration_at(now_unix_ms());
            let already_recorded = matches!(
                state.items.last(),
                Some(TranscriptItem::SystemNotice {
                    text,
                    is_error: true,
                    ..
                }) if text == &msg
            );
            if !already_recorded {
                state.items.push(TranscriptItem::SystemNotice {
                    id: Uuid::new_v4(),
                    text: msg.clone(),
                    is_error: true,
                    is_info: false,
                });
            }
            state.status = AgentRunStatus::Error(msg);
            state.last_activity_label = None;
            state.pi_retry = None;
            if let Some(compaction) = &mut state.pi_compaction {
                compaction.active = false;
            }
            cancel_pending_interactive_pi_ui(state);
        }
        AgentStreamEvent::IrcMessage {
            from,
            to,
            body,
            kind,
        } => {
            state.items.push(TranscriptItem::IrcMessage {
                id: Uuid::new_v4(),
                from,
                to,
                body,
                channel: kind,
                timestamp_ms: now_unix_ms(),
            });
        }
        AgentStreamEvent::UserMessageInjected(text) => {
            let submitted = state.pi_queued.len();
            apply_user_echo(state, &text, submitted, false);
        }
        AgentStreamEvent::TurnComplete => {
            state.freeze_turn_duration_at(now_unix_ms());
            if let Some(err) = state.pending_turn_error.take() {
                let already_recorded = matches!(
                    state.items.last(),
                    Some(TranscriptItem::SystemNotice {
                        text,
                        is_error: true,
                        ..
                    }) if text == &err
                );
                if !already_recorded {
                    state.items.push(TranscriptItem::SystemNotice {
                        id: Uuid::new_v4(),
                        text: err.clone(),
                        is_error: true,
                        is_info: false,
                    });
                }
                state.status = AgentRunStatus::Error(err);
            } else if matches!(state.status, AgentRunStatus::Running) {
                state.status = AgentRunStatus::Idle;
            }
            state.last_activity_label = None;
            state.pi_retry = None;
            report_unconfirmed(state);
            cancel_pending_interactive_pi_ui(state);
        }
    }
}

fn cancel_pending_interactive_pi_ui(state: &mut AgentTranscriptState) {
    for req in &mut state.pi_ui_requests {
        if req.resolved.is_none() && req.method.is_interactive_dialog() {
            req.resolved = Some("cancelled".to_string());
        }
    }
    if state
        .last_activity_label
        .as_deref()
        .is_some_and(|l| l.starts_with("Awaiting input:"))
    {
        state.last_activity_label = None;
    }
}

fn format_tool_verb(name: &str) -> String {
    match classify_tool_category(name) {
        ToolCategory::Read => "Reading".to_string(),
        ToolCategory::Edit => "Editing".to_string(),
        ToolCategory::Bash => "Running".to_string(),
        ToolCategory::Search => "Searching".to_string(),
        ToolCategory::Web => "Fetching".to_string(),
        ToolCategory::Mcp => format!("MCP {name}"),
        ToolCategory::Subagent => "Delegating".to_string(),
        ToolCategory::Plan => "Planning".to_string(),
        ToolCategory::Other => name.to_string(),
    }
}

fn apply_user_echo(state: &mut AgentTranscriptState, text: &str, submitted: usize, initial: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    // Pi echoes the initial prompt after preflight. An identical steer may already be
    // pending, but that first echo still belongs to the prompt recorded at launch.
    if initial && state.items.iter().rev().find_map(|item| match item {
        TranscriptItem::UserPrompt { text, attachments, .. } => {
            Some(matches_prompt_echo(text, trimmed, attachments))
        }
        _ => None,
    }) == Some(true) {
        return;
    }
    // Never consume an unsent message. Pi drains steering before explicit follow-ups.
    if let Some((pos, _)) = state.pi_queued[..submitted]
        .iter()
        .enumerate()
        .filter(|(_, q)| matches_prompt_echo(&q.rpc_message, trimmed, &q.attachments))
        .min_by_key(|(_, q)| q.kind == PiQueueKind::FollowUp)
    {
        let queued = state.pi_queued.remove(pos);
        state.items.push(TranscriptItem::UserPrompt {
            id: queued.id,
            text: queued.text,
            timestamp_ms: now_unix_ms(),
            attachments: queued.attachments,
        });
        return;
    }
    let already_present = state.items.iter().rev().take(3).any(|item| {
        matches!(item, TranscriptItem::UserPrompt { text: existing, attachments, .. }
            if matches_prompt_echo(existing, trimmed, attachments))
    });
    if !already_present {
        state.items.push(TranscriptItem::UserPrompt {
            id: Uuid::new_v4(),
            text: trimmed.to_string(),
            timestamp_ms: now_unix_ms(),
            attachments: Vec::new(),
        });
    }
}

fn matches_prompt_echo(text: &str, echo: &str, attachments: &[AgentImageAttachment]) -> bool {
    let text = text.trim();
    if attachments.is_empty() {
        return text == echo;
    }
    let expected = if text.is_empty() {
        default_prompt_for_attachments(attachments.len())
    } else {
        text
    };
    echo == expected || echo.strip_prefix(expected).is_some_and(|rest| {
        rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with("[Image: original ")
    })
}

impl PiQueuedMessage {
    pub fn display_text(&self) -> String {
        format_queued_message_display(&self.text, self.attachments.len())
    }
}

fn format_queued_message_display(trimmed: &str, attachment_count: usize) -> String {
    if attachment_count == 0 {
        return trimmed.to_string();
    }
    let suffix = if attachment_count == 1 { "" } else { "s" };
    if trimmed.is_empty() {
        format!("[{attachment_count} attached image{suffix}]")
    } else {
        format!("{trimmed} [+{attachment_count} image{suffix}]")
    }
}

pub(crate) fn add_pi_skill_args(cmd: &mut Command, skills: &[String]) {
    for skill in skills {
        let trimmed = skill.trim();
        if !trimmed.is_empty() {
            cmd.arg("--skill").arg(trimmed);
        }
    }
    // Use the same skill paths for the live pane and its slash command catalog.
    if let Some(dir) = resolve_emu_extensions_dir() {
        let bundled = dir.join("skills");
        if bundled.is_dir() && !skills.iter().any(|s| Path::new(s.trim()) == bundled) {
            cmd.arg("--skill").arg(bundled);
        }
    }
    // Auto-bridge existing `~/.omp/agent/skills` into stock `pi` without copying files.
    if let Some(home) = dirs::home_dir() {
        let omp_skills = home.join(".omp").join("agent").join("skills");
        if omp_skills.is_dir()
            && !skills
                .iter()
                .any(|s| Path::new(s.trim()) == omp_skills)
        {
            cmd.arg("--skill").arg(omp_skills);
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
fn build_agent_command(
    backend: AgentBackend,
    binary_path: &Path,
    mode: AgentMode,
    effort: AgentEffort,
    cwd: &Path,
    session_id: Option<&str>,
    prompt: &str,
    config: &AgentHarnessSettings,
) -> Command {
    build_agent_command_with_attachments(
        backend,
        binary_path,
        mode,
        effort,
        cwd,
        session_id,
        prompt,
        &[],
        config,
    )
}

fn configure_agent_command_env(cmd: &mut Command, cwd: &Path, config: &AgentHarnessSettings) {
    cmd.current_dir(cwd);

    // Ensure common macOS user binary directories are on PATH for child tools
    let base_path = std::env::var("PATH").unwrap_or_default();
    let mut extra = vec!["/opt/homebrew/bin".to_string(), "/usr/local/bin".to_string()];
    if let Some(home) = dirs::home_dir() {
        extra.push(home.join(".local/bin").display().to_string());
        extra.push(home.join(".bun/bin").display().to_string());
        extra.push(home.join(".cargo/bin").display().to_string());
        extra.push(home.join(".opencode/bin").display().to_string());
        extra.push(
            home.join("Library/Application Support/Tern/omp/bin")
                .display()
                .to_string(),
        );
    }
    let full_path = if base_path.is_empty() {
        extra.join(":")
    } else {
        format!("{}:{}", extra.join(":"), base_path)
    };
    cmd.env("PATH", full_path);

    // Inject non-secret cloud provider routing overrides (Google Vertex AI, Amazon Bedrock,
    // Azure OpenAI) configured in `/settings -> Providers`.
    for (env_k, env_v) in config.pi.providers.provider_env_overrides() {
        cmd.env(env_k, env_v);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_acp_command(
    backend: AgentBackend,
    program: &Path,
    base_args: &[String],
    mode: AgentMode,
    effort: AgentEffort,
    cwd: &Path,
    config: &AgentHarnessSettings,
) -> Command {
    let mut cmd = Command::new(program);
    configure_agent_command_env(&mut cmd, cwd, config);
    cmd.args(base_args);

    let extra_flags = tokenize_cli_flags(&config.extra_cli_flags);
    match backend {
        AgentBackend::Omp | AgentBackend::Emu => {
            cmd.arg("--allow-home")
                .arg("--cwd")
                .arg(cwd)
                .arg("--no-title");
            let effective_approval =
                effective_tool_approval_value(mode, &config.pi.interaction.tool_approval);
            cmd.arg("--approval-mode").arg(effective_approval);
            if effective_approval == "yolo" {
                cmd.arg("--auto-approve");
            }
            let pi_model = config.pi.default_model.trim();
            let model_override = config.default_model.trim();
            if !pi_model.is_empty() {
                cmd.arg("--model").arg(pi_model);
            } else if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            let thinking_val = if config.pi.default_thinking_level != PiThinkingLevel::default() {
                config.pi.default_thinking_level.cli_value()
            } else {
                match effort {
                    AgentEffort::Low => "low",
                    AgentEffort::Medium => "medium",
                    AgentEffort::High => "high",
                    AgentEffort::XHigh => "xhigh",
                }
            };
            cmd.arg("--thinking").arg(thinking_val);
            if matches!(mode, AgentMode::Plan) {
                cmd.arg("--no-tools");
            }
        }
        AgentBackend::Antigravity => {
            if matches!(mode, AgentMode::Bypass) {
                cmd.arg("--dangerously-skip-permissions");
            }
        }
        AgentBackend::GeminiCli => {
            if matches!(mode, AgentMode::Bypass) {
                cmd.arg("--yolo");
            }
            let model_override = config.default_model.trim();
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
        }
        AgentBackend::ClaudeCode | AgentBackend::Codex | AgentBackend::OpenCode => {}
    }

    if !extra_flags.is_empty() {
        cmd.args(extra_flags);
    }
    cmd
}

#[allow(clippy::too_many_arguments)]
fn build_agent_command_with_attachments(
    backend: AgentBackend,
    binary_path: &Path,
    mode: AgentMode,
    effort: AgentEffort,
    cwd: &Path,
    session_id: Option<&str>,
    prompt: &str,
    attachments: &[AgentImageAttachment],
    config: &AgentHarnessSettings,
) -> Command {
    let mut cmd = Command::new(binary_path);
    configure_agent_command_env(&mut cmd, cwd, config);

    let model_override = config.default_model.trim();
    let extra_flags = tokenize_cli_flags(&config.extra_cli_flags);
    let effective_prompt = if prompt.trim().is_empty() && !attachments.is_empty() {
        default_prompt_for_attachments(attachments.len()).to_string()
    } else {
        prompt.to_string()
    };
    let cli_prompt_with_attachments =
        append_attachment_paths_to_prompt(&effective_prompt, attachments);
    let sid = session_id.map(str::trim).filter(|s| !s.is_empty());

    match backend {
        AgentBackend::Omp | AgentBackend::Emu => {
            build_pi_or_omp_command(
                &mut cmd,
                binary_path,
                matches!(backend, AgentBackend::Emu),
                mode,
                effort,
                cwd,
                sid,
                &cli_prompt_with_attachments,
                model_override,
                &extra_flags,
                config,
            );
        }
        AgentBackend::ClaudeCode => {
            cmd.arg("-p")
                .arg("--verbose")
                .arg("--output-format")
                .arg("stream-json");
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            match mode {
                AgentMode::Plan => {
                    cmd.arg("--permission-mode").arg("plan");
                }
                AgentMode::AcceptEdits => {
                    cmd.arg("--permission-mode").arg("acceptEdits");
                }
                AgentMode::Bypass => {
                    cmd.arg("--dangerously-skip-permissions");
                }
                AgentMode::Auto => {}
            }
            if let Some(id) = sid {
                cmd.arg("--resume").arg(id);
            }
            cmd.args(&extra_flags);
            cmd.arg(&cli_prompt_with_attachments);
        }
        AgentBackend::Codex => {
            cmd.arg("exec");
            if let Some(id) = sid {
                cmd.arg("resume").arg(id);
            }
            cmd.arg("--json").arg("-C").arg(cwd);
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            if matches!(mode, AgentMode::Bypass | AgentMode::AcceptEdits) {
                cmd.arg("--full-auto");
            }
            cmd.args(&extra_flags);
            cmd.arg(&cli_prompt_with_attachments);
        }
        AgentBackend::GeminiCli => {
            cmd.arg("-p")
                .arg(&cli_prompt_with_attachments)
                .arg("--output-format")
                .arg("stream-json");
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            if matches!(mode, AgentMode::Bypass) {
                cmd.arg("--yolo");
            }
            if let Some(id) = sid {
                cmd.arg("--resume").arg(id);
            }
            cmd.args(&extra_flags);
        }
        AgentBackend::Antigravity => {
            cmd.arg("--print")
                .arg("--output-format")
                .arg("stream-json");
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            let effort_val = match effort {
                AgentEffort::Low => "low",
                AgentEffort::Medium => "medium",
                AgentEffort::High => "high",
                AgentEffort::XHigh => "xhigh",
            };
            cmd.arg("--effort").arg(effort_val);
            match mode {
                AgentMode::Auto => {
                    cmd.arg("--mode").arg("auto");
                }
                AgentMode::AcceptEdits => {
                    cmd.arg("--mode").arg("accept-edits");
                }
                AgentMode::Plan => {
                    cmd.arg("--mode").arg("plan");
                }
                AgentMode::Bypass => {
                    cmd.arg("--mode").arg("auto");
                    cmd.arg("--dangerously-skip-permissions");
                }
            }
            if let Some(id) = sid {
                cmd.arg("--resume").arg(id);
            }
            cmd.args(&extra_flags);
            cmd.arg(&cli_prompt_with_attachments);
        }
        AgentBackend::OpenCode => {
            cmd.arg("run").arg("--format").arg("json");
            if !model_override.is_empty() {
                cmd.arg("--model").arg(model_override);
            }
            if let Some(id) = sid {
                cmd.arg("--session").arg(id);
            }
            cmd.args(&extra_flags);
            cmd.arg(&cli_prompt_with_attachments);
        }
    }

    cmd
}

fn agent_mode_env_value(mode: AgentMode) -> &'static str {
    match mode {
        AgentMode::Auto => "auto",
        AgentMode::AcceptEdits => "accept_edits",
        AgentMode::Plan => "plan",
        AgentMode::Bypass => "bypass",
    }
}

fn effective_tool_approval_value(mode: AgentMode, tool_approval: &str) -> &'static str {
    match mode {
        AgentMode::Bypass => "yolo",
        AgentMode::Plan => "always-ask",
        AgentMode::AcceptEdits => {
            if tool_approval.trim().eq_ignore_ascii_case("yolo") {
                "yolo"
            } else {
                "write"
            }
        }
        AgentMode::Auto => omp_approval_mode_value(tool_approval),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_pi_or_omp_command(
    cmd: &mut Command,
    binary_path: &Path,
    load_emu_extensions: bool,
    mode: AgentMode,
    effort: AgentEffort,
    cwd: &Path,
    session_id: Option<&str>,
    prompt: &str,
    model_override: &str,
    extra_flags: &[String],
    config: &AgentHarnessSettings,
) {
    let is_omp = is_omp_binary(binary_path);
    // `Auto` and `Acp` select bidirectional `--mode rpc` (sending `prompt` over stdin so
    // steer/follow-up/compact/set_model/thinking/extension-UI work out of the box);
    // `JsonStream` selects one-shot `-p --mode json <prompt>`.
    let is_rpc = !matches!(config.protocol_mode, AgentProtocolMode::JsonStream);
    let mode_val = if is_rpc { "rpc" } else { "json" };

    if !is_rpc {
        cmd.arg("-p");
    }
    cmd.arg("--mode").arg(mode_val);

    if is_omp {
        cmd.arg("--allow-home")
            .arg("--cwd")
            .arg(cwd)
            .arg("--no-title");
        // Omit `--no-ui` in RPC mode: `omp --mode rpc` is already headless over stdin/stdout,
        // while `--no-ui` forces `ctx.hasUI = false` and suppresses `extension_ui_request`
        // dialogs/statuses needed by bundled `emu-*` extensions.
    }

    let effective_approval =
        effective_tool_approval_value(mode, &config.pi.interaction.tool_approval);
    cmd.env("TERMEMU_AGENT_MODE", agent_mode_env_value(mode));
    cmd.env("TERMEMU_TOOL_APPROVAL", effective_approval);

    // Never emit `--provider anthropic` when no model is explicitly configured.
    let pi_model = config.pi.default_model.trim();
    let pi_provider = config.pi.default_provider.trim();
    if !pi_model.is_empty() {
        if is_omp {
            if pi_model.contains('/') || pi_provider.is_empty() {
                cmd.arg("--model").arg(pi_model);
            } else {
                cmd.arg("--model").arg(format!("{pi_provider}/{pi_model}"));
            }
        } else {
            if !pi_provider.is_empty() && !pi_model.contains('/') {
                cmd.arg("--provider").arg(pi_provider);
            }
            cmd.arg("--model").arg(pi_model);
        }
    } else if !model_override.is_empty() {
        cmd.arg("--model").arg(model_override);
    }

    // Honor explicit non-default PiThinkingLevel, otherwise honor the composer effort pill.
    let thinking_val = if config.pi.default_thinking_level != PiThinkingLevel::default() {
        config.pi.default_thinking_level.cli_value()
    } else {
        match effort {
            AgentEffort::Low => "low",
            AgentEffort::Medium => "medium",
            AgentEffort::High => "high",
            AgentEffort::XHigh => "xhigh",
        }
    };
    cmd.arg("--thinking").arg(thinking_val);

    if load_emu_extensions {
        if let Some(prompts_path) = write_emu_prompts_overlay(&config.pi.model) {
            cmd.env(TERMEMU_EMU_PROMPTS_FILE_ENV, prompts_path);
        }
        if let Some(settings_path) = write_emu_settings_overlay(&config.pi) {
            cmd.env(TERMEMU_EMU_SETTINGS_FILE_ENV, settings_path);
        }
    }

    if is_omp {
        if config.pi.hide_thinking_block {
            cmd.arg("--hide-thinking");
        }
        if !config.pi.files.lsp_enabled
            || (!config.pi.files.diagnostics_on_write
                && !config.pi.files.diagnostics_on_edit
                && !config.pi.files.format_on_write)
        {
            cmd.arg("--no-lsp");
        }
        if !config.pi.context.built_in_rules && !config.pi.context.ttsr_enabled {
            cmd.arg("--no-rules");
        }
        cmd.arg("--approval-mode").arg(effective_approval);
        if effective_approval == "yolo" {
            cmd.arg("--auto-approve");
        }
        if let Some(tier) = omp_service_tier_cli_value(&config.pi.model.service_tier_openai) {
            cmd.arg("--service-tier").arg(tier);
        }
        if config.pi.model.enable_prewalk {
            cmd.arg("--prewalk");
            let target = config.pi.model.prewalk_target.trim();
            if !target.is_empty() && target != "@smol" {
                cmd.arg("--prewalk-into").arg(target);
            }
        }
        if config.pi.model.enable_advisor {
            cmd.arg("--advisor");
        }
        if config.pi.model.external_thinking {
            cmd.arg("--external-thinking");
        }
        if !config.pi.skills.is_empty() {
            cmd.arg("--skills").arg(config.pi.skills.join(","));
        }
        if let Some(overlay_path) = write_omp_overlay_config(&config.pi) {
            cmd.arg("--config").arg(overlay_path);
        }
    } else {
        cmd.env("TERMEMU_PI_BIN", binary_path);
        add_pi_skill_args(cmd, &config.pi.skills);
    }

    if load_emu_extensions
        && let Some(emu_dir) = resolve_emu_extensions_dir()
    {
        for ext_path in enabled_emu_extension_paths_for_runtime(
            &emu_dir,
            &config.emu_extensions_disabled,
            is_omp,
        ) {
            cmd.arg("-e").arg(ext_path);
        }
    }

    for ext in &config.pi.extensions {
        let trimmed = ext.trim();
        if !trimmed.is_empty() && (is_omp || !is_omp_only_extension_path(trimmed)) {
            cmd.arg("-e").arg(trimmed);
        }
    }

    if let Some(shell) = config
        .pi
        .shell_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.env("SHELL", shell);
    }

    if matches!(mode, AgentMode::Plan) {
        cmd.arg("--no-tools");
    }
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        if is_omp {
            cmd.arg("--resume").arg(sid);
        } else {
            // In stock `pi`, `--session-id <id>` opens the matching project session if it exists
            // on disk OR creates a new session with that exact ID (avoiding errors when a prior
            // turn failed before flushing its first assistant message).
            cmd.arg("--session-id").arg(sid);
        }
    }
    cmd.args(extra_flags);
    if !is_rpc {
        cmd.arg(prompt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;

    #[test]
    fn load_history_snapshot_replaces_state_and_wakes_listener() {
        let wakeups = Arc::new(AtomicUsize::new(0));
        let wakeups_cb = Arc::clone(&wakeups);
        let runner = AgentRunner::new(
            Some("old-session".to_string()),
            Arc::new(move || {
                wakeups_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        let restored_items = vec![
            TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Explain the split tree".to_string(),
                timestamp_ms: 1_700_000_000_000,
                attachments: Vec::new(),
            },
            TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: "The split tree is a binary layout tree.".to_string(),
            },
        ];

        runner.load_history_snapshot(
            Some("sess-42".to_string()),
            restored_items.clone(),
            3,
            Some(0.12),
        );

        let snap = runner.snapshot();
        assert_eq!(snap.session_id.as_deref(), Some("sess-42"));
        assert_eq!(snap.items, restored_items);
        assert_eq!(snap.total_turns, 3);
        assert_eq!(snap.total_cost_usd, Some(0.12));
        assert_eq!(snap.status, AgentRunStatus::Idle);
        assert!(wakeups.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn mode_and_effort_cycle_and_cli_flags_handle_bypass_and_xhigh() {
        assert_eq!(AgentMode::Auto.next(), AgentMode::AcceptEdits);
        assert_eq!(AgentMode::AcceptEdits.next(), AgentMode::Plan);
        assert_eq!(AgentMode::Plan.next(), AgentMode::Bypass);
        assert_eq!(AgentMode::Bypass.next(), AgentMode::Auto);
        assert_eq!(AgentMode::Bypass.label(), "Bypass");

        assert_eq!(AgentEffort::Low.next(), AgentEffort::Medium);
        assert_eq!(AgentEffort::Medium.next(), AgentEffort::High);
        assert_eq!(AgentEffort::High.next(), AgentEffort::XHigh);
        assert_eq!(AgentEffort::XHigh.next(), AgentEffort::Low);
        assert_eq!(AgentEffort::XHigh.label(), "XHigh");

        let cwd = Path::new("/tmp");
        let default_cfg = AgentHarnessSettings::default();
        let omp_cmd = build_agent_command(
            AgentBackend::Emu,
            Path::new("/usr/local/bin/omp"),
            AgentMode::Bypass,
            AgentEffort::XHigh,
            cwd,
            None,
            "analyze",
            &default_cfg,
        );
        let omp_args: Vec<String> = omp_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(omp_args.contains(&"xhigh".to_string()));
        assert!(omp_args.windows(2).any(|w| w == ["--approval-mode", "yolo"]));

        let pi_cmd = build_agent_command(
            AgentBackend::Emu,
            Path::new("/usr/local/bin/pi"),
            AgentMode::Plan,
            AgentEffort::XHigh,
            cwd,
            None,
            "inspect",
            &default_cfg,
        );
        let pi_args: Vec<String> = pi_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(pi_args.contains(&"xhigh".to_string()));
        assert!(pi_args.contains(&"--no-tools".to_string()));
    }

    #[test]
    fn tool_classification_inline_diff_and_token_usage_helpers() {
        assert_eq!(classify_tool_category("Bash"), ToolCategory::Bash);
        assert_eq!(classify_tool_category("run_command"), ToolCategory::Bash);
        assert_eq!(classify_tool_category("Edit"), ToolCategory::Edit);
        assert_eq!(classify_tool_category("MultiEdit"), ToolCategory::Edit);
        assert_eq!(classify_tool_category("apply_patch"), ToolCategory::Edit);
        assert_eq!(classify_tool_category("view_file"), ToolCategory::Read);
        assert_eq!(classify_tool_category("Grep"), ToolCategory::Search);
        assert_eq!(classify_tool_category("Glob"), ToolCategory::Search);
        assert_eq!(classify_tool_category("WebFetch"), ToolCategory::Web);
        assert_eq!(classify_tool_category("mcp__github__list_prs"), ToolCategory::Mcp);
        assert_eq!(classify_tool_category("Task"), ToolCategory::Subagent);
        assert_eq!(classify_tool_category("TodoWrite"), ToolCategory::Plan);
        assert_eq!(classify_tool_category("TaskUpdate"), ToolCategory::Plan);
        assert_eq!(classify_tool_category("custom_widget"), ToolCategory::Other);

        let diff = build_inline_diff(
            "src/lib.rs",
            "fn a() {}\nfn b() {\n    old();\n}\nfn c() {}\n",
            "fn a() {}\nfn b() {\n    new_one();\n    new_two();\n}\nfn c() {}\n",
        );
        assert_eq!(diff.path, "src/lib.rs");
        assert_eq!(diff.deletions, 1);
        assert_eq!(diff.additions, 2);
        assert!(diff.unified_diff.contains("--- a/src/lib.rs"));
        assert!(diff.unified_diff.contains("+++ b/src/lib.rs"));
        assert!(diff.unified_diff.contains("-    old();"));
        assert!(diff.unified_diff.contains("+    new_one();"));
        assert!(diff.unified_diff.contains("+    new_two();"));

        let usage = AgentTokenUsage {
            input_tokens: 10_000,
            output_tokens: 2_500,
            cache_read_tokens: 30_000,
            cache_write_tokens: 7_500,
            context_window: 0,
            cost_usd: 0.14,
        };
        assert_eq!(usage.total_context_tokens(), 50_000);
        assert!((usage.context_ratio() - 0.25).abs() < 1e-5);
    }

    #[test]
    fn parse_claude_stream_json_edit_diff_todowrite_plan_subagent_bash_and_usage() {
        let mut state = AgentTranscriptState::default();

        // 1. TodoWrite + Edit + Task + assistant.message.usage
        let assistant_line = r#"{"type":"assistant","session_id":"claude-s1","message":{"model":"claude-opus-4-6","usage":{"input_tokens":1200,"output_tokens":450,"cache_read_input_tokens":8000,"cache_creation_input_tokens":350},"content":[{"type":"tool_use","id":"tu-plan","name":"TodoWrite","input":{"todos":[{"id":"1","content":"Parse ACP updates","status":"completed"},{"id":"2","content":"Render inline diffs","status":"in_progress"}]}},{"type":"tool_use","id":"tu-edit","name":"Edit","input":{"file_path":"crates/term_core/src/agent.rs","old_string":"let a = 1;","new_string":"let a = 2;\nlet b = 3;"}},{"type":"tool_use","id":"tu-sub","name":"Task","input":{"subagent_type":"explorer","description":"Inspect agent_view.rs"}}]}}"#;
        let events = parse_agent_jsonl_line(AgentBackend::Emu, assistant_line);
        assert!(events.iter().any(|e| matches!(
            e,
            AgentStreamEvent::PlanUpdated(steps)
                if steps.len() == 2
                    && steps[0].status == PlanStepStatus::Completed
                    && steps[1].status == PlanStepStatus::InProgress
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AgentStreamEvent::ToolStart {
                name,
                category: ToolCategory::Edit,
                inline_diff: Some(diff),
                ..
            } if name == "Edit" && diff.additions == 2 && diff.deletions == 1
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AgentStreamEvent::SubagentUpdated(sub) if sub.role == "explorer" && sub.status == ToolCallStatus::Running
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AgentStreamEvent::UsageUpdated(u)
                if u.input_tokens == 1200
                    && u.output_tokens == 450
                    && u.cache_read_tokens == 8000
                    && u.cache_write_tokens == 350
        )));

        for ev in events {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.active_model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(state.plan_steps.len(), 2);
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.token_usage.total_context_tokens(), 10_000);

        // Verify enriched metadata lookup on the Edit tool call
        let edit_item = state
            .items
            .iter()
            .find(|i| matches!(i, TranscriptItem::ToolCall { name, .. } if name == "Edit"))
            .expect("edit tool item");
        let meta = state.tool_metadata_for(edit_item.id()).expect("edit metadata");
        assert_eq!(meta.category, ToolCategory::Edit);
        assert_eq!(meta.file_path.as_deref(), Some("crates/term_core/src/agent.rs"));
        assert!(meta.inline_diff.is_some());

        // 2. Bash start + tool_result with exit code
        let bash_start = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu-bash","name":"Bash","input":{"command":"cargo test"}}]}}"#;
        let bash_done = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu-bash","is_error":true,"content":"test failed\nExit code: 101"}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, bash_start) {
            apply_stream_event(&mut state, ev);
        }
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, bash_done) {
            apply_stream_event(&mut state, ev);
        }
        let bash_item = state
            .items
            .iter()
            .find(|i| matches!(i, TranscriptItem::ToolCall { name, .. } if name == "Bash"))
            .expect("bash item");
        let bash_meta = state.tool_metadata_for(bash_item.id()).expect("bash metadata");
        assert_eq!(bash_meta.category, ToolCategory::Bash);
        assert_eq!(bash_meta.exit_code, Some(101));

        // 3. Result usage & cost
        let result_line = r#"{"type":"result","total_cost_usd":0.23,"usage":{"input_tokens":5000,"output_tokens":900,"cache_read_input_tokens":15000},"modelUsage":{"claude-opus-4-6":{"contextWindow":200000}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, result_line) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.token_usage.context_window, 200_000);
        assert!((state.token_usage.cost_usd - 0.23).abs() < 1e-6);
    }

    #[test]
    fn parse_acp_jsonrpc_session_updates_and_permission_prompt() {
        let mut state = AgentTranscriptState::default();

        // 1. Plan update (also emits SessionStarted even without `model`)
        let plan_line = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-1","update":{"sessionUpdate":"plan","entries":[{"id":"p1","content":"Audit core types","status":"completed"},{"id":"p2","content":"Implement ACP parser","status":"in_progress"}]}}}"#;
        let plan_evs = parse_agent_jsonl_line(AgentBackend::Emu, plan_line);
        assert!(plan_evs.iter().any(|e| matches!(
            e,
            AgentStreamEvent::SessionStarted { session_id, model: None } if session_id == "acp-1"
        )));
        assert!(plan_evs.iter().any(|e| matches!(
            e,
            AgentStreamEvent::PlanUpdated(steps) if steps.len() == 2
        )));
        for ev in plan_evs {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.session_id.as_deref(), Some("acp-1"));

        // 2. Thought & message chunks (Thinking starts collapsed by default)
        let thought_line = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Checking diff..."}}}}"#;
        let msg_line = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Updated file cleanly."}}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, thought_line) {
            apply_stream_event(&mut state, ev);
        }
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, msg_line) {
            apply_stream_event(&mut state, ev);
        }
        assert!(state.items.iter().any(|i| matches!(
            i,
            TranscriptItem::Thinking { text, collapsed: true, .. } if text == "Checking diff..."
        )));
        assert!(state.items.iter().any(|i| matches!(i, TranscriptItem::AssistantText { text, .. } if text == "Updated file cleanly.")));

        // 3. tool_call + tool_call_update with diff
        let tc_start = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"acp-tc-1","kind":"edit","title":"Edit src/main.rs","status":"in_progress","locations":[{"path":"src/main.rs"}]}}}"#;
        let tc_done = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"acp-tc-1","kind":"edit","title":"Edit src/main.rs","status":"completed","durationMs":145,"content":[{"type":"diff","path":"src/main.rs","oldText":"fn main() {}\n","newText":"fn main() {\n    println!(\"hi\");\n}\n"}]}}}"#;
        let start_evs = parse_agent_jsonl_line(AgentBackend::Emu, tc_start);
        assert!(start_evs.iter().any(|e| matches!(
            e,
            AgentStreamEvent::ToolCallStarted {
                category: ToolCategory::Edit,
                file_path: Some(p),
                ..
            } if p == "src/main.rs"
        )));
        for ev in start_evs {
            apply_stream_event(&mut state, ev);
        }

        let done_evs = parse_agent_jsonl_line(AgentBackend::Emu, tc_done);
        assert!(done_evs.iter().any(|e| matches!(
            e,
            AgentStreamEvent::ToolCallFinished {
                failed: false,
                duration_ms: Some(145),
                inline_diff: Some(diff),
                ..
            } if diff.path == "src/main.rs" && diff.additions == 3 && diff.deletions == 1
        )));
        for ev in done_evs {
            apply_stream_event(&mut state, ev);
        }
        let tc_item = state
            .items
            .iter()
            .find(|i| matches!(i, TranscriptItem::ToolCall { call_id: Some(c), .. } if c == "acp-tc-1"))
            .expect("acp tool item");
        let tc_meta = state.tool_metadata_for(tc_item.id()).expect("acp meta");
        assert_eq!(tc_meta.duration_ms, Some(145));
        assert!(tc_meta.inline_diff.is_some());

        // 4. session/request_permission
        let perm_line = r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"perm-tc","kind":"execute","title":"Run cargo publish","rawInput":{"command":"cargo publish"}}}}"#;
        let perm_evs = parse_agent_jsonl_line(AgentBackend::Emu, perm_line);
        assert!(matches!(
            perm_evs.first(),
            Some(AgentStreamEvent::PermissionRequested(p))
                if p.id == "7"
                    && p.rpc_id == Some(serde_json::json!(7))
                    && p.tool_name == "execute"
                    && p.summary == "Run cargo publish"
                    && p.resolved.is_none()
        ));
        for ev in perm_evs {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.active_permissions.len(), 1);
    }

    #[test]
    fn parse_omp_plan_subagents_deltas_tools_and_usage() {
        let mut state = AgentTranscriptState::default();

        let lines = [
            r#"{"type":"thinking_delta","delta":"Mapping workspace"}"#,
            r#"{"type":"text_delta","delta":"Starting refactor"}"#,
            r#"{"type":"plan_update","steps":[{"id":"1","label":"Update core","status":"in_progress"}]}"#,
            r#"{"type":"subagent_start","subagentId":"sa-1","role":"reviewer","task":"Check clippy"}"#,
            r#"{"type":"tool_execution_start","toolCallId":"omp-t1","toolName":"edit","args":{"path":"src/app.rs","old_string":"x","new_string":"y"}}"#,
            r#"{"type":"tool_execution_end","toolCallId":"omp-t1","toolName":"edit","isError":false,"durationMs":80,"result":"ok"}"#,
            r#"{"type":"subagent_end","subagentId":"sa-1","role":"reviewer","isError":false,"summary":"Zero warnings"}"#,
            r#"{"type":"turn_end","message":{"model":"claude-sonnet-4","usage":{"input":3000,"output":600,"cacheRead":4000,"contextWindow":200000,"cost":{"total":0.09}}}}"#,
        ];

        for line in lines {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }

        assert_eq!(state.active_model.as_deref(), Some("claude-sonnet-4"));
        assert_eq!(state.plan_steps.len(), 1);
        assert_eq!(state.plan_steps[0].label, "Update core");
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);
        assert_eq!(state.subagents[0].preview.as_deref(), Some("Zero warnings"));
        assert_eq!(state.token_usage.input_tokens, 3000);
        assert_eq!(state.token_usage.cache_read_tokens, 4000);
        assert_eq!(state.token_usage.context_window, 200_000);
        assert!((state.token_usage.cost_usd - 0.09).abs() < 1e-6);
    }

    #[test]
    fn discover_agent_configs_reads_omp_claude_instructions_and_mcp() {
        let tmp = tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        fs::create_dir_all(home.join(".omp/agent")).expect("omp home");
        fs::create_dir_all(home.join(".claude")).expect("claude home");
        fs::create_dir_all(project.join(".omp")).expect("omp proj");
        fs::create_dir_all(project.join(".claude")).expect("claude proj");

        fs::write(
            home.join(".omp/agent/config.yml"),
            "# OMP global\nprovider: anthropic # default\nmodel: \"claude-sonnet-4\"\n",
        )
        .expect("write global omp");
        fs::write(
            project.join(".omp/config.yml"),
            "model: claude-opus-4-6\n",
        )
        .expect("write project omp");
        fs::write(
            home.join(".claude/settings.json"),
            r#"{"model":"claude-sonnet-4","hooks":{"PreToolUse":[{"matcher":"Bash"}]},"permissions":{"allow":["Read","Grep"],"deny":["Bash(rm -rf *)"]}}"#,
        )
        .expect("write global claude");
        fs::write(
            project.join(".claude/settings.json"),
            r#"{"hooks":{"PostToolUse":[{"matcher":"Edit"},{"matcher":"Write"}]},"permissions":{"allow":["Bash(cargo test)"]}}"#,
        )
        .expect("write project claude");
        fs::write(
            project.join("CLAUDE.md"),
            "# Project Instructions\nFollow AGENTS.md.\n",
        )
        .expect("write claude md");
        fs::write(
            project.join("AGENTS.md"),
            "# Workspace Rules\nNo unwrap.\n",
        )
        .expect("write agents md");
        fs::write(
            project.join(".mcp.json"),
            r#"{"mcpServers":{"filesystem":{},"github":{}}}"#,
        )
        .expect("write project mcp");

        let disc = discover_agent_configs_with_home(&project, Some(&home));
        assert_eq!(disc.entries.len(), 11);
        assert_eq!(disc.entries[0].kind, AgentConfigKind::PiSettings);
        assert_eq!(disc.entries[0].scope, AgentConfigScope::Global);
        assert_eq!(disc.entries[1].kind, AgentConfigKind::PiSettings);
        assert_eq!(disc.entries[1].scope, AgentConfigScope::Project);
        assert_eq!(disc.detected_model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(disc.detected_provider.as_deref(), Some("anthropic"));
        assert_eq!(disc.hooks_count, 3);
        assert_eq!(disc.permissions_count, 4);

        let proj_mcp = disc
            .entries
            .iter()
            .find(|e| e.kind == AgentConfigKind::McpConfig && e.scope == AgentConfigScope::Project)
            .expect("project mcp entry");
        assert!(proj_mcp.exists);
        assert_eq!(proj_mcp.summary, "2 MCP servers");

        let global_mcp = disc
            .entries
            .iter()
            .find(|e| e.kind == AgentConfigKind::McpConfig && e.scope == AgentConfigScope::Global)
            .expect("global mcp entry");
        assert!(!global_mcp.exists);
    }

    #[test]
    fn discover_agent_configs_deduplicates_when_cwd_equals_home() {
        let tmp = tempdir().expect("tempdir");
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join(".claude")).expect("claude dir");
        fs::write(
            home.join(".claude/settings.json"),
            r#"{"model":"claude-sonnet-4","hooks":{"PreToolUse":[{"matcher":"Bash"}]},"permissions":{"allow":["Read","Grep"]}}"#,
        )
        .expect("write claude settings");
        fs::write(
            home.join(".mcp.json"),
            r#"{"mcpServers":{"github":{}}}"#,
        )
        .expect("write mcp");

        let disc = discover_agent_configs_with_home(&home, Some(&home));
        // Duplicate project `.claude/settings.json` and `.mcp.json` must be skipped
        assert_eq!(disc.entries.len(), 9);
        assert_eq!(disc.hooks_count, 1);
        assert_eq!(disc.permissions_count, 2);
        let claude_entries: Vec<_> = disc
            .entries
            .iter()
            .filter(|e| e.kind == AgentConfigKind::ClaudeSettings)
            .collect();
        assert_eq!(claude_entries.len(), 1);
        let mcp_entries: Vec<_> = disc
            .entries
            .iter()
            .filter(|e| e.kind == AgentConfigKind::McpConfig)
            .collect();
        assert_eq!(mcp_entries.len(), 1);
    }

    #[test]
    fn build_agent_command_honors_custom_binary_model_protocol_and_extra_flags() {
        let tmp = tempdir().expect("tempdir");
        let custom_omp = tmp.path().join("my-omp");
        let custom_pi = tmp.path().join("my-pi");
        fs::write(&custom_omp, "#!/bin/sh\n").expect("write custom omp");
        fs::write(&custom_pi, "#!/bin/sh\n").expect("write custom pi");

        // Verify safe leading `~/` expansion helper
        let expanded = expand_leading_tilde_with_home("~/bin/custom-omp", Some(tmp.path()));
        assert_eq!(expanded, tmp.path().join("bin/custom-omp"));

        let config = AgentHarnessSettings {
            default_model: "claude-opus-4-6".to_string(),
            protocol_mode: AgentProtocolMode::Acp,
            custom_omp_binary: Some(custom_omp.display().to_string()),
            custom_pi_binary: Some(custom_pi.display().to_string()),
            extra_cli_flags: r#"--max-turns 4 --append-system-prompt "be concise" '--tag=sprint 4'"#
                .to_string(),
            ..AgentHarnessSettings::default()
        };

        // `custom_pi_binary` takes priority over `custom_omp_binary` for Emu (stock pi primary)
        assert_eq!(
            resolve_agent_binary_with_config(AgentBackend::Emu, &config),
            Some(custom_pi.clone())
        );

        let omp_only_cfg = AgentHarnessSettings {
            custom_omp_binary: Some(custom_omp.display().to_string()),
            ..AgentHarnessSettings::default()
        };
        assert_eq!(
            resolve_agent_binary_with_config(AgentBackend::Emu, &omp_only_cfg),
            Some(custom_omp.clone())
        );

        let omp_cmd = build_agent_command(
            AgentBackend::Emu,
            &custom_omp,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "inspect",
            &config,
        );
        let omp_args: Vec<String> = omp_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(omp_args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(omp_args.contains(&"--allow-home".to_string()));
        assert!(!omp_args.contains(&"--no-ui".to_string()));
        assert!(omp_args.contains(&"--no-title".to_string()));
        assert!(!omp_args.contains(&"-p".to_string()));
        assert!(!omp_args.contains(&"inspect".to_string()));
        assert!(omp_args.windows(2).any(|w| w == ["--model", "claude-opus-4-6"]));
        assert!(omp_args.windows(2).any(|w| w == ["--max-turns", "4"]));
        assert!(
            omp_args
                .windows(2)
                .any(|w| w == ["--append-system-prompt", "be concise"])
        );
        assert!(omp_args.contains(&"--tag=sprint 4".to_string()));
    }

    #[test]
    fn incremental_task_create_and_status_only_task_update_merge_without_clobbering() {
        let mut state = AgentTranscriptState::default();

        // Two sequential TaskCreate calls (without explicit IDs -> assigned "1", "2")
        let tc1 = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"TaskCreate","input":{"subject":"Wire config flags"}}]}}"#;
        let tc2 = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"TaskCreate","input":{"subject":"Add unit tests"}}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tc1) {
            apply_stream_event(&mut state, ev);
        }
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tc2) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 2);
        assert_eq!(state.plan_steps[0].id, "1");
        assert_eq!(state.plan_steps[0].label, "Wire config flags");
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Pending);
        assert_eq!(state.plan_steps[1].id, "2");
        assert_eq!(state.plan_steps[1].label, "Add unit tests");

        // Status-only TaskUpdate omitting `subject` must update existing step in place
        let tu1 = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"TaskUpdate","input":{"taskId":"1","status":"completed"}}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tu1) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 2);
        assert_eq!(state.plan_steps[0].label, "Wire config flags");
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Completed);
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::Pending);

        // TodoWrite still performs full replacement
        let todo_replace = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t4","name":"TodoWrite","input":{"todos":[{"id":"x","content":"Final polish","status":"in_progress"}]}}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, todo_replace) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 1);
        assert_eq!(state.plan_steps[0].label, "Final polish");
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::InProgress);
    }

    #[test]
    fn clear_session_id_and_resolve_permission_and_history_metadata_and_diff_caps() {
        let runner = AgentRunner::new(Some("claude-session-123".to_string()), Arc::new(|| {}));
        let edit_id = Uuid::new_v4();
        let items = vec![
            TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Edit main.rs".to_string(),
                timestamp_ms: 1,
                attachments: Vec::new(),
            },
            TranscriptItem::ToolCall {
                id: edit_id,
                call_id: Some("call-1".to_string()),
                name: "Edit".to_string(),
                summary: "main.rs".to_string(),
                input: r#"{"file_path":"src/main.rs","old_string":"a","new_string":"b"}"#
                    .to_string(),
                output: Some("ok".to_string()),
                status: ToolCallStatus::Succeeded,
                collapsed: true,
                started_ms: 2,
                duration_ms: Some(40),
            },
        ];
        runner.load_history_snapshot(Some("claude-session-123".to_string()), items, 1, None);

        // Pre-populated tool_metadata in snapshot
        let snap = runner.snapshot();
        assert!(snap.tool_metadata.contains_key(&edit_id));
        assert_eq!(
            snap.tool_metadata[&edit_id].file_path.as_deref(),
            Some("src/main.rs")
        );

        // clear_session_id preserves items while clearing session_id
        runner.clear_session_id();
        let snap_after = runner.snapshot();
        assert!(snap_after.session_id.is_none());
        assert_eq!(snap_after.items.len(), 2);

        // load_history_snapshot_with_plan restores plan_steps, and clear_thread wipes both
        // session_id and plan_steps so a fresh thread never inherits prior todos.
        runner.load_history_snapshot_with_plan(
            Some("sess-with-plan".to_string()),
            Vec::new(),
            1,
            None,
            vec![PlanStep {
                id: "task-1".to_string(),
                label: "Audit diffs".to_string(),
                status: PlanStepStatus::InProgress,
            }],
        );
        let snap_plan = runner.snapshot();
        assert_eq!(snap_plan.session_id.as_deref(), Some("sess-with-plan"));
        assert_eq!(snap_plan.plan_steps.len(), 1);
        runner.clear_thread();
        let snap_cleared = runner.snapshot();
        assert!(snap_cleared.session_id.is_none());
        assert!(snap_cleared.plan_steps.is_empty());

        // Permission RPC response encoding & clearing last_activity_label
        let allow_rpc = build_permission_rpc_response(&serde_json::json!(7), "allow_once", &[]);
        assert_eq!(allow_rpc["jsonrpc"], "2.0");
        assert_eq!(allow_rpc["id"], 7);
        assert_eq!(allow_rpc["result"]["outcome"]["outcome"], "selected");
        assert_eq!(allow_rpc["result"]["outcome"]["optionId"], "allow_once");

        let deny_rpc = build_permission_rpc_response(&serde_json::json!("req-2"), "deny", &[]);
        assert_eq!(deny_rpc["id"], "req-2");
        assert_eq!(deny_rpc["result"]["outcome"]["outcome"], "cancelled");

        // Resolve permission clears last_activity_label when no unresolved prompts remain
        {
            let mut st = runner.state.lock();
            apply_stream_event(
                &mut st,
                AgentStreamEvent::PermissionRequested(AgentPermissionPrompt {
                    id: "7".to_string(),
                    rpc_id: Some(serde_json::json!(7)),
                    tool_name: "Bash".to_string(),
                    summary: "cargo test".to_string(),
                    detail: None,
                    options: Vec::new(),
                    resolved: None,
                }),
            );
            assert!(st.last_activity_label.is_some());
        }
        runner.resolve_permission("7", "allow_once");
        let after_perm = runner.snapshot();
        assert!(after_perm.last_activity_label.is_none());
        assert_eq!(
            after_perm.active_permissions[0].resolved.as_deref(),
            Some("allow_once")
        );

        // ACP terminal subagent update preserves subagent_role
        let acp_sub_done = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","toolCallId":"sub-9","kind":"subagent","title":"Task","status":"completed","rawInput":{"role":"security-auditor"},"rawOutput":"clean"}}}"#;
        let sub_evs = parse_agent_jsonl_line(AgentBackend::Emu, acp_sub_done);
        assert!(sub_evs.iter().any(|e| matches!(
            e,
            AgentStreamEvent::SubagentUpdated(s)
                if s.id == "sub-9" && s.role == "security-auditor" && s.status == ToolCallStatus::Succeeded
        )));

        // build_inline_diff caps lines and long UTF-8 lines safely
        let long_utf8 = "é".repeat(MAX_INLINE_DIFF_LINE_CHARS + 50);
        let many_lines = (0..260)
            .map(|i| format!("line-{i}-{long_utf8}"))
            .collect::<Vec<_>>()
            .join("\n");
        let diff = build_inline_diff("big.txt", "", &many_lines);
        assert_eq!(diff.additions, 260);
        assert!(diff.unified_diff.contains("... (60 more lines truncated)"));
        for line in diff.unified_diff.lines().skip(3) {
            assert!(line.chars().count() <= MAX_INLINE_DIFF_LINE_CHARS + 2);
        }
    }

    #[test]
    fn pi_backend_default_cli_command_fallback_resolution_and_queue_helpers() {
        use crate::pi_runtime::{PiSettings, PiThinkingLevel};

        // OMP is the default backend, with Emu (Pi) and all major coding agents available
        assert_eq!(AgentBackend::default(), AgentBackend::Omp);
        assert_eq!(AgentBackend::ALL.len(), 7);
        assert_eq!(AgentBackend::ENABLED, AgentBackend::ALL);
        assert_eq!(AgentBackend::Omp.display_name(), "OMP");
        assert_eq!(AgentBackend::Omp.binary_name(), "omp");
        assert_eq!(AgentBackend::Emu.display_name(), "Emu");
        assert_eq!(AgentBackend::Emu.binary_name(), "pi");
        assert_eq!(AgentBackend::Emu.short_label(), "Emu");

        // Shell command interception supports all 7 main coding agents
        assert_eq!(
            parse_raw_agent_command("omp"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Omp,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("emu"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Emu,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("pi"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Emu,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command(r#"pi "fix clippy warnings""#),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Emu,
                initial_prompt: Some("fix clippy warnings".to_string()),
            })
        );
        assert_eq!(
            parse_raw_agent_command("claude"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::ClaudeCode,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("codex"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Codex,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("gemini"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::GeminiCli,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("agy"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::Antigravity,
                initial_prompt: None,
            })
        );
        assert_eq!(
            parse_raw_agent_command("opencode"),
            Some(DetectedAgentCommand {
                backend: AgentBackend::OpenCode,
                initial_prompt: None,
            })
        );

        // Fallback binary resolution: prefers `pi` when present, falls back to `omp` when absent
        let tmp = tempdir().expect("tempdir");
        let dir_omp_only = tmp.path().join("omp_only");
        let dir_both = tmp.path().join("both");
        fs::create_dir_all(&dir_omp_only).expect("mkdir omp_only");
        fs::create_dir_all(&dir_both).expect("mkdir both");
        fs::write(dir_omp_only.join("omp"), "#!/bin/sh\n").expect("write omp");
        fs::write(dir_both.join("omp"), "#!/bin/sh\n").expect("write omp2");
        fs::write(dir_both.join("pi"), "#!/bin/sh\n").expect("write pi");

        assert_eq!(
            resolve_binary_in_dirs(&["pi", "omp"], std::slice::from_ref(&dir_omp_only)),
            Some(dir_omp_only.join("omp"))
        );
        assert_eq!(
            resolve_binary_in_dirs(&["pi", "omp"], std::slice::from_ref(&dir_both)),
            Some(dir_both.join("pi"))
        );

        // Custom pi binary override wins in resolve_agent_binary_with_config
        let custom_pi = tmp.path().join("custom-pi");
        fs::write(&custom_pi, "#!/bin/sh\n").expect("write custom pi");
        let config = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::Acp,
            custom_pi_binary: Some(custom_pi.display().to_string()),
            pi: PiSettings {
                default_provider: "anthropic".to_string(),
                default_model: "claude-opus-4-6".to_string(),
                default_thinking_level: PiThinkingLevel::High,
                ..PiSettings::default()
            },
            ..AgentHarnessSettings::default()
        };
        assert_eq!(
            resolve_agent_binary_with_config(AgentBackend::Emu, &config),
            Some(custom_pi.clone())
        );

        // CLI command honors --mode rpc (omitting -p & positional prompt), --provider, --model, --thinking, --no-tools, --resume
        let pi_cmd = build_agent_command(
            AgentBackend::Emu,
            &custom_pi,
            AgentMode::Plan,
            AgentEffort::Medium,
            tmp.path(),
            Some("pi-sess-7"),
            "audit crates",
            &config,
        );
        let pi_args: Vec<String> = pi_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(pi_args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(!pi_args.contains(&"-p".to_string()));
        assert!(!pi_args.contains(&"audit crates".to_string()));
        assert!(pi_args.windows(2).any(|w| w == ["--provider", "anthropic"]));
        assert!(pi_args.windows(2).any(|w| w == ["--model", "claude-opus-4-6"]));
        assert!(pi_args.windows(2).any(|w| w == ["--thinking", "high"]));
        assert!(pi_args.contains(&"--no-tools".to_string()));
        assert!(pi_args.windows(2).any(|w| w == ["--session-id", "pi-sess-7"]));
        assert!(!pi_args.contains(&"--resume".to_string()));

        // Auto mode selects `--mode rpc` without `-p` or positional prompt; JsonStream uses `-p --mode json <prompt>`
        let auto_cfg = AgentHarnessSettings::default();
        let rpc_cmd = build_agent_command(
            AgentBackend::Emu,
            &custom_pi,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "hi",
            &auto_cfg,
        );
        let rpc_args: Vec<String> = rpc_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(rpc_args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(!rpc_args.contains(&"-p".to_string()));
        assert!(!rpc_args.contains(&"hi".to_string()));
        assert!(!rpc_args.contains(&"--provider".to_string()));
        assert!(!rpc_args.contains(&"--model".to_string()));
        assert!(rpc_args.windows(2).any(|w| w == ["--thinking", "medium"]));

        let json_cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::JsonStream,
            ..AgentHarnessSettings::default()
        };
        let json_cmd = build_agent_command(
            AgentBackend::Emu,
            &custom_pi,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "hi",
            &json_cfg,
        );
        let json_args: Vec<String> = json_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(json_args.contains(&"-p".to_string()));
        assert!(json_args.windows(2).any(|w| w == ["--mode", "json"]));
        assert_eq!(json_args.last().map(String::as_str), Some("hi"));

        // Without an active RPC stdin pipe, steer/follow_up return false and do not enqueue ghost pills
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        assert!(!runner.send_steer("tighten types"));
        assert!(!runner.send_follow_up("run clippy"));
        {
            let mut st = runner.state.lock();
            apply_stream_event(
                &mut st,
                AgentStreamEvent::PiExtensionUiRequested(PiExtensionUiRequest {
                    id: "ext-1".to_string(),
                    method: PiExtensionUiMethod::Confirm,
                    title: "Proceed?".to_string(),
                    message: None,
                    options: Vec::new(),
                    option_descriptions: Vec::new(),
                    placeholder: None,
                    prefill: None,
                    initial_index: None,
                    secret: false,
                    resolved: None,
                }),
            );
            st.pi_queued.push(PiQueuedMessage {
                id: Uuid::new_v4(),
                kind: PiQueueKind::Steer,
                text: "queued steer".to_string(),
                rpc_message: "queued steer".into(),
                attachments: Vec::new(),
            });
            st.pi_retry = Some(PiRetryStatus {
                attempt: 1,
                max_retries: 3,
                delay_ms: 2000,
                reason: "rate limit".to_string(),
            });
            st.pi_compaction = Some(PiCompactionStatus {
                active: true,
                summary: None,
                tokens_before: None,
                tokens_after: None,
            });
        }
        assert_eq!(runner.pending_dialog(&Default::default()).unwrap().id, "ext-1");
        assert!(runner.pending_dialog(&["ext-1".to_string()].into()).is_none());
        let _ = runner.respond_extension_ui("ext-1", Some("true".to_string()));
        assert!(runner.pending_dialog(&Default::default()).is_none());
        let snap = runner.snapshot();
        assert_eq!(snap.pi_queued.len(), 1);
        assert_eq!(snap.pi_queued[0].kind, PiQueueKind::Steer);
        assert_eq!(snap.pi_ui_requests[0].resolved.as_deref(), Some("true"));
        assert!(snap.last_activity_label.is_none());

        // Stopping clears transient queue, retry, active compaction, and unresolved dialogs cleanly
        {
            let mut st = runner.state.lock();
            apply_stream_event(
                &mut st,
                AgentStreamEvent::PiExtensionUiRequested(PiExtensionUiRequest {
                    id: "ext-pending".to_string(),
                    method: PiExtensionUiMethod::Input,
                    title: "Project name?".to_string(),
                    message: None,
                    options: Vec::new(),
                    option_descriptions: Vec::new(),
                    placeholder: Some("my-app".to_string()),
                    prefill: None,
                    initial_index: None,
                    secret: false,
                    resolved: None,
                }),
            );
        }
        runner.stop();
        let after_stop = runner.snapshot();
        assert!(after_stop.pi_queued.is_empty());
        assert!(after_stop.items.iter().any(|item| matches!(item,
            TranscriptItem::SystemNotice { text, is_error: true, .. }
                if text.contains("not confirmed") && text.contains("queued steer")
        )));
        assert!(after_stop.pi_retry.is_none());
        assert_eq!(
            after_stop
                .pi_ui_requests
                .iter()
                .find(|r| r.id == "ext-pending")
                .and_then(|r| r.resolved.as_deref()),
            Some("cancelled")
        );
        assert!(
            after_stop
                .pi_compaction
                .as_ref()
                .is_some_and(|c| !c.active)
        );
    }

    #[test]
    fn pi_and_omp_unified_command_omits_spurious_provider_and_forwards_verified_flags() {
        use crate::pi_runtime::{PiSettings, PiThinkingLevel};

        let tmp = tempdir().expect("tempdir");
        let omp_bin = tmp.path().join("omp");
        fs::write(&omp_bin, "#!/bin/sh\n").expect("write omp");

        // 1. Default settings with `Pi` resolved to `omp`: NO `--provider anthropic`, NO `--model`,
        // includes `--allow-home`, `--cwd`, `--no-title`, `--mode rpc`, NO `--no-ui` (so bundled
        // emu-* extensions have RPC UI), NO `-p` / positional prompt.
        let default_cfg = AgentHarnessSettings::default();
        let default_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "check repo",
            &default_cfg,
        );
        let default_args: Vec<String> = default_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!default_args.contains(&"--provider".to_string()));
        assert!(!default_args.contains(&"--model".to_string()));
        assert!(!default_args.contains(&"-p".to_string()));
        assert!(!default_args.contains(&"check repo".to_string()));
        assert!(default_args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(default_args.contains(&"--allow-home".to_string()));
        assert!(!default_args.contains(&"--no-ui".to_string()));
        assert!(default_args.contains(&"--no-title".to_string()));

        // 2. JsonStream mode on `omp` omits `--no-ui` (since omp rejects --no-ui in json mode)
        // and passes `-p --mode json <prompt>`.
        let json_cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::JsonStream,
            ..AgentHarnessSettings::default()
        };
        let json_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::High,
            tmp.path(),
            None,
            "one-shot",
            &json_cfg,
        );
        let json_args: Vec<String> = json_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(json_args.contains(&"-p".to_string()));
        assert!(json_args.windows(2).any(|w| w == ["--mode", "json"]));
        assert!(!json_args.contains(&"--no-ui".to_string()));
        assert_eq!(json_args.last().map(String::as_str), Some("one-shot"));

        // 3. Verified `config.pi.*` flags are forwarded cleanly
        let mut rich_pi = PiSettings {
            default_provider: "openai".to_string(),
            default_model: "gpt-5.4".to_string(),
            default_thinking_level: PiThinkingLevel::Max,
            hide_thinking_block: true,
            shell_path: Some("/bin/zsh".to_string()),
            extensions: vec!["./ext-a.ts".to_string()],
            skills: vec!["rust-*".to_string(), "git-*".to_string()],
            ..PiSettings::default()
        };
        rich_pi.files.lsp_enabled = false;
        rich_pi.context.built_in_rules = false;
        rich_pi.context.ttsr_enabled = false;
        rich_pi.interaction.tool_approval = "Always ask".to_string();
        rich_pi.model.service_tier_openai = "Priority".to_string();
        rich_pi.model.enable_prewalk = true;
        rich_pi.model.prewalk_target = "@fast".to_string();
        rich_pi.model.enable_advisor = true;
        rich_pi.model.external_thinking = true;

        let rich_cfg = AgentHarnessSettings {
            pi: rich_pi,
            ..AgentHarnessSettings::default()
        };
        let rich_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::Low,
            tmp.path(),
            None,
            "run",
            &rich_cfg,
        );
        let rich_args: Vec<String> = rich_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(rich_args.windows(2).any(|w| w == ["--model", "openai/gpt-5.4"]));
        assert!(!rich_args.contains(&"--provider".to_string()));
        assert!(rich_args.windows(2).any(|w| w == ["--thinking", "max"]));
        assert!(rich_args.contains(&"--hide-thinking".to_string()));
        assert!(rich_args.contains(&"--no-lsp".to_string()));
        assert!(rich_args.contains(&"--no-rules".to_string()));
        assert!(rich_args.windows(2).any(|w| w == ["--approval-mode", "always-ask"]));
        assert!(rich_args.windows(2).any(|w| w == ["--service-tier", "priority"]));
        assert!(rich_args.contains(&"--prewalk".to_string()));
        assert!(rich_args.windows(2).any(|w| w == ["--prewalk-into", "@fast"]));
        assert!(rich_args.contains(&"--advisor".to_string()));
        assert!(rich_args.contains(&"--external-thinking".to_string()));
        assert!(rich_args.windows(2).any(|w| w == ["-e", "./ext-a.ts"]));
        assert!(rich_args.windows(2).any(|w| w == ["--skills", "rust-*,git-*"]));
        assert!(rich_args.contains(&"--config".to_string()));
        let shell_env = rich_cmd
            .get_envs()
            .find(|(k, _)| *k == "SHELL")
            .and_then(|(_, v)| v)
            .map(|v| v.to_string_lossy().into_owned());
        assert_eq!(shell_env.as_deref(), Some("/bin/zsh"));
    }

    #[test]
    fn omp_backend_parses_pi_rpc_events_and_runner_handles_rpc_prompt_and_set_model() {
        // 1. AgentBackend::Emu routes through parse_pi_rpc_value identically to AgentBackend::Emu
        let rpc_lines = [
            r#"{"type":"agent_start","sessionId":"omp-rpc-1","model":"gpt-5.4"}"#,
            r#"{"type":"extension_ui_request","id":"req-1","method":"confirm","title":"Approve?"}"#,
            r#"{"type":"compaction_start","reason":"limit","tokensBefore":150000}"#,
            r#"{"type":"compaction_end","summary":"done","tokensBefore":150000,"tokensAfter":30000}"#,
            r#"{"type":"retry","attempt":1,"maxRetries":3,"delayMs":1000,"reason":"429"}"#,
            r#"{"type":"agent_settled"}"#,
        ];
        for line in rpc_lines {
            assert_eq!(
                parse_agent_jsonl_line(AgentBackend::Emu, line),
                parse_agent_jsonl_line(AgentBackend::Emu, line)
            );
        }

        // 2. AgentRunner::send_pi_set_model validates inputs and errors cleanly when idle
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        assert!(runner.send_pi_set_model("", "gpt-5.4").is_err());
        assert!(runner.send_pi_set_model("openai", "").is_err());
        assert!(runner.send_pi_set_model("openai", "gpt-5.4").is_err());

        // 3. End-to-end RPC stdin prompt delivery + clean EOF exit on agent_end (Unix)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::time::{Duration, Instant};

            let tmp = tempdir().expect("tempdir");
            let fake_omp = tmp.path().join("omp");
            let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      printf '{"id":"init-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"live-rpc-42","model":{"id":"gpt-5.4"}}}\n'
      ;;
    *'"type":"prompt"'*)
      printf '{"type":"agent_start","sessionId":"live-rpc-42","model":"gpt-5.4"}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"RPC OK"}}\n'
      printf '{"type":"agent_end"}\n'
      ;;
  esac
done
"#;
            fs::write(&fake_omp, script).expect("write fake omp");
            let mut perms = fs::metadata(&fake_omp).expect("meta").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_omp, perms).expect("chmod");

            let cfg = AgentHarnessSettings {
                protocol_mode: AgentProtocolMode::Auto,
                custom_omp_binary: Some(fake_omp.display().to_string()),
                ..AgentHarnessSettings::default()
            };

            runner
                .send_prompt_with_config(
                    AgentBackend::Emu,
                    AgentMode::Auto,
                    AgentEffort::Medium,
                    tmp.path(),
                    "hello rpc".to_string(),
                    &cfg,
                )
                .expect("spawn fake omp rpc");

            let deadline = Instant::now() + Duration::from_secs(3);
            while runner.is_running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }

            let snap = runner.snapshot();
            assert_eq!(snap.status, AgentRunStatus::Idle);
            assert_eq!(snap.session_id.as_deref(), Some("live-rpc-42"));
            assert_eq!(snap.active_model.as_deref(), Some("gpt-5.4"));
            assert!(snap.items.iter().any(|item| matches!(
                item,
                TranscriptItem::AssistantText { text, .. } if text == "RPC OK"
            )));
        }
    }

    #[test]
    fn rpc_non_fatal_set_model_error_preserves_stdin_and_session_settled_completes_turn() {
        // Verify approval-mode CLI flag mapping for "Ask and remember" and unknown fallback
        let tmp = tempdir().expect("tempdir");
        let omp_bin = tmp.path().join("omp");
        fs::write(&omp_bin, "#!/bin/sh\n").expect("write omp");

        let mut cached_cfg = AgentHarnessSettings::default();
        cached_cfg.pi.interaction.tool_approval = "Ask and remember".to_string();
        let cached_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "run",
            &cached_cfg,
        );
        let cached_args: Vec<String> = cached_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            cached_args
                .windows(2)
                .any(|w| w == ["--approval-mode", "always-ask-cached"])
        );

        let mut unknown_cfg = AgentHarnessSettings::default();
        unknown_cfg.pi.interaction.tool_approval = "weird-custom-mode".to_string();
        let unknown_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "run",
            &unknown_cfg,
        );
        let unknown_args: Vec<String> = unknown_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            unknown_args
                .windows(2)
                .any(|w| w == ["--approval-mode", "always-ask"])
        );

        // End-to-end RPC test: failed `set_model` response must NOT drop `active_stdin`
        // or abort the turn, and `session_settled` cleanly completes the turn.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::time::{Duration, Instant};

            let fake_omp = tmp.path().join("omp-nonfatal");
            let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      printf '{"id":"init-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"live-nf-1","model":{"id":"gpt-5.4"}}}\n'
      ;;
    *'"type":"prompt"'*)
      printf '{"type":"agent_start","sessionId":"live-nf-1","model":"gpt-5.4"}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Part 1 "}}\n'
      ;;
    *'"type":"set_model"'*)
      printf '{"type":"response","command":"set_model","success":false,"error":"model unavailable"}\n'
      ;;
    *'"type":"steer"'*)
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Part 2"}}\n'
      printf '{"type":"session_settled"}\n'
      ;;
  esac
done
"#;
            fs::write(&fake_omp, script).expect("write fake omp");
            let mut perms = fs::metadata(&fake_omp).expect("meta").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_omp, perms).expect("chmod");

            let runner = AgentRunner::new(None, Arc::new(|| {}));
            let cfg = AgentHarnessSettings {
                protocol_mode: AgentProtocolMode::Auto,
                custom_omp_binary: Some(fake_omp.display().to_string()),
                ..AgentHarnessSettings::default()
            };

            runner
                .send_prompt_with_config(
                    AgentBackend::Emu,
                    AgentMode::Auto,
                    AgentEffort::Medium,
                    tmp.path(),
                    "hello nonfatal".to_string(),
                    &cfg,
                )
                .expect("spawn fake omp");

            // Wait until Part 1 arrives
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let snap = runner.snapshot();
                if snap.items.iter().any(|i| matches!(i, TranscriptItem::AssistantText { text, .. } if text.contains("Part 1"))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            assert!(runner.is_running());

            // Trigger a failing `set_model` mid-turn
            runner
                .send_pi_set_model("openai", "missing-model")
                .expect("send_pi_set_model over live stdin");

            // Wait for the non-fatal SystemNotice to appear
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let snap = runner.snapshot();
                if snap.items.iter().any(|i| matches!(
                    i,
                    TranscriptItem::SystemNotice { text, is_error: false, .. }
                        if text.contains("set_model") && text.contains("model unavailable")
                )) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }

            // Streaming turn MUST still be running and `active_stdin` MUST still accept `steer`
            assert!(
                runner.is_running(),
                "non-fatal set_model error must not abort active turn"
            );
            assert!(
                runner.send_steer("continue"),
                "active_stdin must remain open after non-fatal set_model error"
            );

            // Wait for `session_settled` to finish the turn cleanly
            let deadline = Instant::now() + Duration::from_secs(3);
            while runner.is_running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(15));
            }

            let snap = runner.snapshot();
            assert_eq!(snap.status, AgentRunStatus::Idle);
            let combined_text: String = snap
                .items
                .iter()
                .filter_map(|i| match i {
                    TranscriptItem::AssistantText { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(combined_text, "Part 1 Part 2");
            // OMP settled without ever echoing the steer. Preserve it exactly once.
            assert!(snap.pi_queued.is_empty());
            assert_eq!(
                snap.items.iter().filter(|item| matches!(item,
                    TranscriptItem::SystemNotice { text, is_error: true, .. }
                        if text.contains("not confirmed") && text.contains("continue")
                )).count(),
                1
            );
        }
    }

    #[test]
    fn turn_duration_freezes_on_turn_complete_and_error_without_drifting() {
        let now = now_unix_ms();
        let started = now.saturating_sub(2_500);
        let mut state = AgentTranscriptState {
            status: AgentRunStatus::Running,
            run_started_ms: Some(started),
            ..AgentTranscriptState::default()
        };

        // While running, effective duration tracks live wall clock.
        assert_eq!(state.last_turn_duration_ms, None);
        assert_eq!(
            state.effective_turn_duration_ms(started + 1_200),
            Some(1_200)
        );

        apply_stream_event(
            &mut state,
            AgentStreamEvent::TextDelta("Completed answer.".to_string()),
        );
        let asst_id = state
            .items
            .iter()
            .find_map(|item| match item {
                TranscriptItem::AssistantText { id, .. } => Some(*id),
                _ => None,
            })
            .expect("assistant item id");

        apply_stream_event(&mut state, AgentStreamEvent::TurnComplete);
        assert_eq!(state.status, AgentRunStatus::Idle);
        let frozen = state
            .last_turn_duration_ms
            .expect("last_turn_duration_ms frozen on TurnComplete");
        assert!(frozen >= 2_500);
        assert_eq!(state.turn_duration_for(asst_id), Some(frozen));

        // Even 10 minutes later, effective_turn_duration_ms stays frozen instead of drifting.
        assert_eq!(
            state.effective_turn_duration_ms(now + 600_000),
            Some(frozen)
        );

        // Duplicate TurnComplete must not alter the frozen duration.
        state.run_started_ms = Some(0);
        apply_stream_event(&mut state, AgentStreamEvent::TurnComplete);
        assert_eq!(state.last_turn_duration_ms, Some(frozen));

        // Starting a new turn clears last_turn_duration_ms; Error freezes the new turn's duration.
        apply_stream_event(&mut state, AgentStreamEvent::AgentStarted);
        assert_eq!(state.status, AgentRunStatus::Running);
        assert_eq!(state.last_turn_duration_ms, None);
        state.run_started_ms = Some(now_unix_ms().saturating_sub(750));
        apply_stream_event(&mut state, AgentStreamEvent::Error("boom".to_string()));
        assert!(matches!(state.status, AgentRunStatus::Error(_)));
        let err_frozen = state
            .last_turn_duration_ms
            .expect("last_turn_duration_ms frozen on Error");
        assert!(err_frozen >= 750);
        assert_eq!(
            state.effective_turn_duration_ms(now + 900_000),
            Some(err_frozen)
        );
    }

    #[test]
    fn freeze_turn_duration_freezes_interrupted_thinking_blocks() {
        let mut state = AgentTranscriptState {
            status: AgentRunStatus::Running,
            run_started_ms: Some(1_000),
            items: vec![
                TranscriptItem::Thinking {
                    id: Uuid::new_v4(),
                    text: "already done".to_string(),
                    collapsed: true,
                    started_ms: 1_000,
                    duration_ms: Some(450),
                },
                TranscriptItem::Thinking {
                    id: Uuid::new_v4(),
                    text: "interrupted mid-thought".to_string(),
                    collapsed: true,
                    started_ms: 1_500,
                    duration_ms: None,
                },
            ],
            ..AgentTranscriptState::default()
        };

        state.freeze_turn_duration_at(2_800);
        assert_eq!(state.last_turn_duration_ms, Some(1_800));
        match &state.items[0] {
            TranscriptItem::Thinking { duration_ms, .. } => assert_eq!(*duration_ms, Some(450)),
            other => panic!("unexpected item 0: {other:?}"),
        }
        match &state.items[1] {
            TranscriptItem::Thinking { duration_ms, .. } => assert_eq!(*duration_ms, Some(1_300)),
            other => panic!("unexpected item 1: {other:?}"),
        }
    }

    #[test]
    fn encode_base64_matches_rfc_4648_vectors_and_png_header() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        // Standard 8-byte PNG signature
        let png_sig: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        assert_eq!(encode_base64(&png_sig), "iVBORw0KGgo=");
    }

    #[test]
    fn image_path_detection_and_mime_mapping_cover_supported_and_unsupported_extensions() {
        assert!(is_supported_image_path(Path::new("/tmp/shot.png")));
        assert!(is_supported_image_path(Path::new("/tmp/shot.PNG")));
        assert!(is_supported_image_path(Path::new("photo.jpg")));
        assert!(is_supported_image_path(Path::new("photo.JPEG")));
        assert!(is_supported_image_path(Path::new("anim.webp")));
        assert!(is_supported_image_path(Path::new("loop.gif")));
        assert!(is_supported_image_path(Path::new("bitmap.bmp")));
        assert!(is_supported_image_path(Path::new("scan.tiff")));
        assert!(is_supported_image_path(Path::new("scan.TIF")));
        assert!(is_supported_image_path(Path::new("iphone.HEIC")));

        assert!(!is_supported_image_path(Path::new("/tmp/notes.txt")));
        assert!(!is_supported_image_path(Path::new("/tmp/code.rs")));
        assert!(!is_supported_image_path(Path::new("/tmp/no_extension")));
        assert!(!is_supported_image_path(Path::new("/tmp/archive.tar.gz")));

        assert_eq!(mime_type_for_image_path(Path::new("a.png")), "image/png");
        assert_eq!(mime_type_for_image_path(Path::new("a.JPG")), "image/jpeg");
        assert_eq!(mime_type_for_image_path(Path::new("a.jpeg")), "image/jpeg");
        assert_eq!(mime_type_for_image_path(Path::new("a.webp")), "image/webp");
        assert_eq!(mime_type_for_image_path(Path::new("a.GIF")), "image/gif");
        assert_eq!(mime_type_for_image_path(Path::new("a.bmp")), "image/bmp");
        assert_eq!(mime_type_for_image_path(Path::new("a.tif")), "image/tiff");
        assert_eq!(mime_type_for_image_path(Path::new("a.tiff")), "image/tiff");
        assert_eq!(mime_type_for_image_path(Path::new("a.heic")), "image/heic");
        assert_eq!(mime_type_for_image_path(Path::new("a.unknown")), "image/png");
    }

    #[test]
    fn save_prepare_and_encode_image_attachment_round_trip() {
        let png_bytes: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

        // Empty payload rejected
        assert!(save_pasted_screenshot_bytes(&[], "image/png").is_err());

        // Save pasted PNG bytes
        let saved = save_pasted_screenshot_bytes(&png_bytes, "image/png")
            .expect("save pasted png bytes");
        assert!(saved.path.is_file());
        assert_eq!(saved.mime_type, "image/png");
        assert_eq!(saved.byte_len, png_bytes.len() as u64);
        assert!(saved.file_name.starts_with("screenshot-"));
        assert!(saved.file_name.ends_with(".png"));

        let encoded_saved = encode_attachment_for_rpc(&saved).expect("encode saved attachment");
        assert_eq!(encoded_saved["type"], "image");
        assert_eq!(encoded_saved["mimeType"], "image/png");
        assert_eq!(encoded_saved["data"], "iVBORw0KGgo=");

        // Clean up persisted cache file after assertions
        let _ = fs::remove_file(&saved.path);

        // Prepare from local file path
        let dir = tempdir().expect("tempdir");
        let img_path = dir.path().join("diagram.webp");
        fs::write(&img_path, b"RIFF1234WEBP").expect("write dummy webp");
        let prepared =
            prepare_image_attachment_from_path(&img_path).expect("prepare local image");
        assert!(prepared.path.is_absolute());
        assert_eq!(prepared.mime_type, "image/webp");
        assert_eq!(prepared.file_name, "diagram.webp");
        assert_eq!(prepared.byte_len, 12);

        let encoded_prepared =
            encode_attachment_for_rpc(&prepared).expect("encode prepared attachment");
        assert_eq!(encoded_prepared["type"], "image");
        assert_eq!(encoded_prepared["mimeType"], "image/webp");
        assert_eq!(encoded_prepared["data"], encode_base64(b"RIFF1234WEBP"));

        // Unsupported extension & empty file fail cleanly
        let txt_path = dir.path().join("notes.txt");
        fs::write(&txt_path, b"hello").expect("write txt");
        assert!(prepare_image_attachment_from_path(&txt_path).is_err());

        let empty_png = dir.path().join("empty.png");
        fs::write(&empty_png, b"").expect("write empty png");
        assert!(prepare_image_attachment_from_path(&empty_png).is_err());

        // Missing file returns None from RPC encoder
        let missing = AgentImageAttachment {
            path: dir.path().join("missing.png"),
            mime_type: "image/png".to_string(),
            file_name: "missing.png".to_string(),
            byte_len: 10,
        };
        assert!(encode_attachment_for_rpc(&missing).is_none());
    }

    #[test]
    fn build_agent_command_with_attachments_dispatches_for_emu_json_and_rpc() {
        let cwd = Path::new("/tmp");
        let att1 = AgentImageAttachment {
            path: PathBuf::from("/tmp/shot-1.png"),
            mime_type: "image/png".to_string(),
            file_name: "shot-1.png".to_string(),
            byte_len: 128,
        };

        // Emu JsonStream (`-p`) embeds `[Attached screenshot: ...]` in the trailing prompt arg
        let pi_json_cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::JsonStream,
            ..AgentHarnessSettings::default()
        };
        let pi_json_cmd = build_agent_command_with_attachments(
            AgentBackend::Emu,
            Path::new("/usr/local/bin/pi"),
            AgentMode::Auto,
            AgentEffort::Medium,
            cwd,
            None,
            "Explain diagram",
            std::slice::from_ref(&att1),
            &pi_json_cfg,
        );
        let pi_json_args: Vec<String> = pi_json_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let pi_json_prompt = pi_json_args.last().expect("pi json prompt arg");
        assert!(pi_json_prompt.contains("[Attached screenshot: /tmp/shot-1.png]"));

        // Empty text + image attachment falls back to default image prompt
        let image_only_cmd = build_agent_command_with_attachments(
            AgentBackend::Emu,
            Path::new("/usr/local/bin/omp"),
            AgentMode::Auto,
            AgentEffort::Medium,
            cwd,
            None,
            "",
            std::slice::from_ref(&att1),
            &pi_json_cfg,
        );
        let image_only_args: Vec<String> = image_only_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let image_only_prompt = image_only_args.last().expect("omp json prompt arg");
        assert!(image_only_prompt.contains("Analyze the attached image."));
        assert!(image_only_prompt.contains("[Attached screenshot: /tmp/shot-1.png]"));

        // Emu RPC mode does NOT put prompt in argv (images go over stdin JSON-RPC)
        let rpc_cmd = build_agent_command_with_attachments(
            AgentBackend::Emu,
            Path::new("/usr/local/bin/omp"),
            AgentMode::Auto,
            AgentEffort::Medium,
            cwd,
            None,
            "Explain diagram",
            std::slice::from_ref(&att1),
            &AgentHarnessSettings::default(),
        );
        let rpc_args: Vec<String> = rpc_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(rpc_args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(!rpc_args.iter().any(|a| a.contains("Explain diagram")));
    }

    #[test]
    fn agent_backend_serde_roundtrip_and_aliases() {
        for (raw, expected) in [
            ("\"omp\"", AgentBackend::Omp),
            ("\"\"", AgentBackend::Omp),
            ("\"emu\"", AgentBackend::Emu),
            ("\"pi\"", AgentBackend::Emu),
            ("\"claude_code\"", AgentBackend::ClaudeCode),
            ("\"claude\"", AgentBackend::ClaudeCode),
            ("\"codex\"", AgentBackend::Codex),
            ("\"gemini_cli\"", AgentBackend::GeminiCli),
            ("\"gemini\"", AgentBackend::GeminiCli),
            ("\"antigravity\"", AgentBackend::Antigravity),
            ("\"agy\"", AgentBackend::Antigravity),
            ("\"opencode\"", AgentBackend::OpenCode),
        ] {
            let parsed: AgentBackend =
                serde_json::from_str(raw).unwrap_or_else(|e| panic!("failed for {raw}: {e}"));
            assert_eq!(parsed, expected);
        }
        assert_eq!(
            serde_json::to_string(&AgentBackend::Omp).expect("serialize"),
            "\"omp\""
        );
        assert_eq!(
            serde_json::to_string(&AgentBackend::Emu).expect("serialize"),
            "\"emu\""
        );
        assert!(serde_json::from_str::<AgentBackend>("\"unknown_runtime\"").is_err());
    }

    #[test]
    fn user_prompt_deserializes_backwards_compatibly_without_attachments() {
        let legacy_json = r#"{"kind":"user_prompt","id":"00000000-0000-0000-0000-000000000001","text":"legacy prompt","timestamp_ms":42}"#;
        let item: TranscriptItem =
            serde_json::from_str(legacy_json).expect("deserialize legacy user_prompt");
        match item {
            TranscriptItem::UserPrompt {
                text,
                timestamp_ms,
                attachments,
                ..
            } => {
                assert_eq!(text, "legacy prompt");
                assert_eq!(timestamp_ms, 42);
                assert!(attachments.is_empty());
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        // Empty attachments omitted on serialization
        let empty_item = TranscriptItem::UserPrompt {
            id: Uuid::nil(),
            text: "plain".to_string(),
            timestamp_ms: 99,
            attachments: Vec::new(),
        };
        let serialized_empty = serde_json::to_string(&empty_item).expect("serialize empty");
        assert!(!serialized_empty.contains("attachments"));

        // Non-empty attachments round-trip cleanly
        let with_att = TranscriptItem::UserPrompt {
            id: Uuid::nil(),
            text: String::new(),
            timestamp_ms: 100,
            attachments: vec![AgentImageAttachment {
                path: PathBuf::from("/tmp/screen.png"),
                mime_type: "image/png".to_string(),
                file_name: "screen.png".to_string(),
                byte_len: 512,
            }],
        };
        let serialized = serde_json::to_string(&with_att).expect("serialize with attachments");
        assert!(serialized.contains("attachments"));
        let decoded: TranscriptItem =
            serde_json::from_str(&serialized).expect("deserialize with attachments");
        assert_eq!(decoded, with_att);
    }

    fn stock_frame(
        input: &mut Option<RpcInput<Vec<u8>>>,
        state: &mut MutexGuard<'_, AgentTranscriptState>,
        line: &str,
    ) {
        let (events, reply) = parse_agent_frame(AgentBackend::Emu, line, true);
        apply_agent_frame(input, state, false, events, reply);
    }

    fn stock_message(text: &str, kind: PiQueueKind) -> PiQueuedMessage {
        PiQueuedMessage {
            id: Uuid::new_v4(),
            kind,
            text: text.into(),
            rpc_message: text.into(),
            attachments: Vec::new(),
        }
    }

    fn take_stock_prompt(input: &mut Option<RpcInput<Vec<u8>>>) -> Value {
        let bytes = &mut input.as_mut().unwrap().writer;
        // Parsing one JSON value also detects a second, out-of-order write.
        let payload = serde_json::from_slice(bytes).expect("one pending RPC line");
        bytes.clear();
        payload
    }

    fn running_state() -> Mutex<AgentTranscriptState> {
        Mutex::new(AgentTranscriptState {
            status: AgentRunStatus::Running,
            ..Default::default()
        })
    }

    fn launch_with_invalid_binary(runner: &AgentRunner, prompt: &str) -> Result<()> {
        let tmp = tempdir()?;
        let path = tmp.path().join("pi-not-executable");
        fs::write(&path, "")?;
        runner.send_prompt_with_config(
            AgentBackend::Emu,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            prompt.into(),
            &AgentHarnessSettings {
                custom_pi_binary: Some(path.display().to_string()),
                ..Default::default()
            },
        )
    }

    #[test]
    fn history_restore_during_launch_invalidates_the_reserved_generation() {
        let runner = Arc::new_cyclic(|weak: &std::sync::Weak<AgentRunner>| {
            let weak = weak.clone();
            AgentRunner::new(
                None,
                Arc::new(move || {
                    let runner = weak.upgrade().unwrap();
                    if runner.is_running() {
                        // The old reader must already be stale when Running is published.
                        assert_ne!(runner.run_generation.load(Ordering::Acquire), 0);
                        runner.load_history_snapshot(Some("restored".into()), vec![], 4, None);
                    }
                }),
            )
        });
        launch_with_invalid_binary(&runner, "superseded").expect("must not try to spawn");
        let snap = runner.snapshot();
        assert_eq!(snap.status, AgentRunStatus::Idle);
        assert_eq!(snap.session_id.as_deref(), Some("restored"));
        assert!(snap.items.is_empty());
        assert!(runner.active_control_dir.lock().is_none());
    }

    #[test]
    fn failed_compact_launch_does_not_leave_the_runner_loading() {
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        assert!(launch_with_invalid_binary(&runner, "/compact").is_err());
        let snap = runner.snapshot();
        assert!(matches!(snap.status, AgentRunStatus::Error(_)));
        assert!(snap.last_activity_label.is_none());
        assert!(!snap.pi_compaction.unwrap().active);
        assert!(runner.active_control_dir.lock().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn manual_compaction_keeps_the_reader_gate_until_the_transcript_is_updated() {
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut rpc = RpcInput::new(child.stdin.take().unwrap(), false);
        rpc.preflight = PiPreflight::Ready;
        *runner.active_stdin.lock() = Some(RunnerTransport::PiRpc(rpc));
        runner.state.lock().status = AgentRunStatus::Running;
        thread::scope(|scope| {
            // Stall only the transcript update. A fast response must not enter here.
            let state = runner.state.lock();
            let sender = scope.spawn(|| runner.send_compact());
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            assert_eq!(line, format_pi_compact_command(None));
            assert!(runner.active_stdin.try_lock().is_none());
            drop(state);
            assert!(sender.join().unwrap());
        });
        assert!(runner.send_steer("after compact"));
        let mut input = runner.active_stdin.lock();
        let mut rpc_opt = match input.take() {
            Some(RunnerTransport::PiRpc(r)) => Some(r),
            _ => None,
        };
        assert_eq!(rpc_opt.as_ref().unwrap().waiting.len(), 1);
        let (events, reply) = parse_agent_frame(
            AgentBackend::Emu,
            r#"{"type":"response","command":"compact","success":false,"error":"busy"}"#,
            true,
        );
        apply_agent_frame(&mut rpc_opt, &mut runner.state.lock(), false, events, reply);
        if let Some(r) = rpc_opt {
            *input = Some(RunnerTransport::PiRpc(r));
        }
        assert!(!runner.snapshot().pi_compaction.unwrap().active);
        input.take();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["message"],
            "after compact"
        );
        child.wait().unwrap();
    }

    #[test]
    fn immediate_and_deferred_queue_writes_leave_snapshots_readable() {
        struct Probe<'a>(&'a Mutex<AgentTranscriptState>, usize);
        impl Write for Probe<'_> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                assert!(self.0.try_lock().is_some());
                self.1 += 1;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                assert!(self.0.try_lock().is_some());
                Ok(())
            }
        }
        let state = running_state();
        let mut rpc = RpcInput::new(Probe(&state, 0), false);
        let mut state = state.lock();
        rpc.preflight = PiPreflight::Ready;
        let first = stock_message("one", PiQueueKind::Steer);
        let id = first.id;
        assert!(rpc.submit(&mut state, first, &[]));
        assert!(rpc.submit(&mut state, stock_message("two", PiQueueKind::FollowUp), &[]));
        assert_eq!(rpc.writer.1, 1);
        rpc.acknowledge(&mut state, PiPromptReply::Accepted(id));
        rpc.advance(&mut state);
        assert_eq!(rpc.writer.1, 2);
    }

    #[test]
    fn stock_pi_orders_bursts_by_preflight_not_echo_and_preserves_follow_ups() {
        let initial = Uuid::new_v4();
        let state = running_state();
        let mut state = state.lock();
        state.items.push(TranscriptItem::UserPrompt {
            id: initial,
            text: "again".into(),
            timestamp_ms: 0,
            attachments: Vec::new(),
        });
        let mut input = Some(RpcInput::new(Vec::new(), false));
        let first = stock_message("again", PiQueueKind::Steer);
        let follow_up = stock_message("again", PiQueueKind::FollowUp);
        let second = stock_message("again", PiQueueKind::Steer);
        let ids = [first.id, follow_up.id, second.id];
        for message in [first, follow_up, second] {
            assert!(input.as_mut().unwrap().submit(&mut state, message, &[]));
        }
        assert!(input.as_ref().unwrap().writer.is_empty());
        stock_frame(&mut input, &mut state, r#"{"type":"response","id":"turn-prompt","command":"prompt","success":true,"data":{"disposition":"started"}}"#);
        let echo = r#"{"type":"message_start","message":{"role":"user","content":"again"}}"#;
        stock_frame(&mut input, &mut state, echo);
        for (id, behavior) in ids.into_iter().zip(["steer", "followUp", "steer"]) {
            let payload = take_stock_prompt(&mut input);
            assert_eq!(payload["type"], "prompt");
            assert_eq!(payload["streamingBehavior"], behavior);
            assert_eq!(payload["id"], format!("mid-queue-{id}"));
            assert_eq!(payload["message"], "again");
            stock_frame(&mut input, &mut state, &format!(
                r#"{{"type":"response","id":"mid-queue-{id}","command":"prompt","success":true,"data":{{"disposition":"queued"}}}}"#
            ));
        }
        assert_eq!(state.pi_queued.len(), 3);
        for _ in 0..3 {
            stock_frame(&mut input, &mut state, echo);
        }
        assert!(state.pi_queued.is_empty());
        assert_eq!(
            state.items.iter().map(TranscriptItem::id).collect::<Vec<_>>(),
            [initial, ids[0], ids[2], ids[1]]
        );
    }

    #[test]
    fn stock_pi_rejection_only_removes_the_matching_submission() {
        let state = running_state();
        let mut state = state.lock();
        let mut input = Some(RpcInput::new(Vec::new(), false));
        stock_frame(&mut input, &mut state, r#"{"type":"agent_start"}"#);
        let first = stock_message("same text", PiQueueKind::Steer);
        let next = stock_message("same text", PiQueueKind::Steer);
        let (rejected, accepted) = (first.id, next.id);
        assert!(input.as_mut().unwrap().submit(&mut state, first, &[]));
        assert!(input.as_mut().unwrap().submit(&mut state, next, &[]));
        assert_eq!(take_stock_prompt(&mut input)["id"], format!("mid-queue-{rejected}"));
        let failure = format!(
            r#"{{"type":"response","id":"mid-queue-{rejected}","command":"prompt","success":false,"error":"blocked"}}"#
        );
        stock_frame(&mut input, &mut state, &failure);
        assert_eq!(take_stock_prompt(&mut input)["id"], format!("mid-queue-{accepted}"));
        stock_frame(&mut input, &mut state, &failure);
        assert_eq!(state.status, AgentRunStatus::Running);
        assert_eq!(state.pi_queued[0].id, accepted);
        stock_frame(&mut input, &mut state, &format!(
            r#"{{"type":"response","id":"mid-queue-{accepted}","command":"prompt","success":true,"data":{{"disposition":"queued"}}}}"#
        ));
        stock_frame(&mut input, &mut state, r#"{"type":"message_start","message":{"role":"user","content":"same text"}}"#);
        assert!(matches!(
            state.items.as_slice(),
            [TranscriptItem::SystemNotice { text, is_error: true, .. }, TranscriptItem::UserPrompt { id, .. }]
                if text.contains("blocked") && text.contains("same text") && *id == accepted
        ));
    }

    #[test]
    fn stock_pi_settlement_during_preflight_waits_for_new_run_without_replay() {
        let state = running_state();
        let mut state = state.lock();
        let mut input = Some(RpcInput::new(Vec::new(), false));
        stock_frame(&mut input, &mut state, r#"{"type":"agent_start"}"#);
        let message = stock_message("one more", PiQueueKind::Steer);
        let id = message.id;
        assert!(input.as_mut().unwrap().submit(&mut state, message, &[]));
        assert_eq!(take_stock_prompt(&mut input)["message"], "one more");
        let settled = r#"{"type":"agent_settled","aborted":false}"#;
        stock_frame(&mut input, &mut state, settled);
        assert_eq!(state.status, AgentRunStatus::Running);
        assert_eq!(state.pi_queued[0].id, id);
        stock_frame(&mut input, &mut state, &format!(
            r#"{{"type":"response","id":"mid-queue-{id}","command":"prompt","success":true,"data":{{"disposition":"started"}}}}"#
        ));
        stock_frame(&mut input, &mut state, r#"{"type":"message_start","message":{"role":"user","content":"one more"}}"#);
        assert!(input.as_ref().unwrap().writer.is_empty());
        assert_eq!(state.status, AgentRunStatus::Running);
        stock_frame(&mut input, &mut state, settled);
        assert!(input.is_none());
        assert_eq!(state.status, AgentRunStatus::Idle);
        assert!(matches!(state.items.as_slice(), [TranscriptItem::UserPrompt { id: echo, .. }] if *echo == id));
    }

    #[test]
    fn stock_pi_compaction_and_rejection_retain_content_without_a_phantom_echo() {
        let state = running_state();
        let mut state = state.lock();
        let mut input = Some(RpcInput::new(Vec::new(), false));
        stock_frame(&mut input, &mut state, r#"{"type":"agent_start"}"#);
        stock_frame(&mut input, &mut state, r#"{"type":"compaction_start","reason":"manual"}"#);
        let handled = stock_message("handled by hook", PiQueueKind::Steer);
        let mut rejected = stock_message("keep this draft", PiQueueKind::FollowUp);
        rejected.attachments.push(AgentImageAttachment {
            path: "clip.png".into(),
            mime_type: "image/png".into(),
            file_name: "clip.png".into(),
            byte_len: 8,
        });
        let (first, second) = (handled.id, rejected.id);
        assert!(input.as_mut().unwrap().submit(&mut state, handled, &[]));
        assert!(input.as_mut().unwrap().submit(&mut state, rejected, &[]));
        stock_frame(&mut input, &mut state, r#"{"type":"agent_settled"}"#);
        assert!(input.as_ref().unwrap().writer.is_empty());
        stock_frame(&mut input, &mut state, r#"{"type":"compaction_end"}"#);
        assert_eq!(take_stock_prompt(&mut input)["message"], "handled by hook");
        stock_frame(&mut input, &mut state, &format!(
            r#"{{"type":"response","id":"mid-queue-{first}","command":"prompt","success":true,"data":{{"disposition":"handled"}}}}"#
        ));
        assert_eq!(take_stock_prompt(&mut input)["message"], "keep this draft");
        assert_eq!(state.pi_queued.len(), 1);
        stock_frame(&mut input, &mut state, &format!(
            r#"{{"type":"response","id":"mid-queue-{second}","command":"prompt","success":false,"error":"Not authorized"}}"#
        ));
        assert!(state.pi_queued.is_empty());
        assert!(input.is_none());
        assert_eq!(state.status, AgentRunStatus::Idle);
        assert!(matches!(state.items.as_slice(),
            [TranscriptItem::SystemNotice { text, is_error: true, .. }]
                if text.contains("Not authorized") && text.contains("keep this draft") && text.contains("clip.png")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn repeated_omp_steers_write_separate_rpc_lines_before_any_echo() {
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        let mut child = std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        runner.state.lock().status = AgentRunStatus::Running;
        *runner.active_stdin.lock() = child
            .stdin
            .take()
            .map(|writer| RunnerTransport::PiRpc(RpcInput::new(writer, true)));
        assert!(runner.send_steer("continue"));
        assert!(runner.send_steer("continue"));
        runner.active_stdin.lock().take();
        let output = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap(),
            format_pi_steer_command_with_images("continue", &[]).repeat(2));
        let mut state = runner.state.lock();
        assert_eq!(state.pi_queued.len(), 2);
        for remaining in [1, 0] {
            apply_stream_event(&mut state, AgentStreamEvent::UserMessageInjected("continue".into()));
            assert_eq!(state.pi_queued.len(), remaining);
        }
        assert_eq!(state.items.len(), 2);
    }

    #[test]
    fn repeated_image_steers_acknowledge_one_at_a_time() {
        let mut state = AgentTranscriptState::default();
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        for id in ids {
            state.pi_queued.push(PiQueuedMessage {
                id,
                kind: PiQueueKind::Steer,
                text: String::new(),
                rpc_message: default_prompt_for_attachments(1).into(),
                attachments: vec![AgentImageAttachment {
                    path: "example.png".into(),
                    mime_type: "image/png".into(),
                    file_name: "example.png".into(),
                    byte_len: 42,
                }],
            });
        }
        assert_eq!(state.pi_queued[0].display_text(), "[1 attached image]");
        for (i, expected_id) in ids.iter().enumerate() {
            apply_stream_event(&mut state, AgentStreamEvent::UserMessageInjected(
                "Analyze the attached image.\n\n[Image: original 2172x1616]".into(),
            ));
            assert_eq!(state.pi_queued.len(), 1 - i);
            assert!(matches!(&state.items[i], TranscriptItem::UserPrompt { id, text, attachments, .. }
                if id == expected_id && text.is_empty() && attachments.len() == 1));
        }
    }

    #[test]
    fn prepare_pi_rpc_message_and_images_uses_default_prompt_and_base64_images() {
        let dir = tempdir().expect("tempdir");
        let img_path = dir.path().join("clip.png");
        let png_sig: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        fs::write(&img_path, png_sig).expect("write png");

        let valid = AgentImageAttachment {
            path: img_path,
            mime_type: "image/png".to_string(),
            file_name: "clip.png".to_string(),
            byte_len: 8,
        };
        let (msg, imgs) = prepare_pi_rpc_message_and_images("", std::slice::from_ref(&valid));
        assert_eq!(msg, "Analyze the attached image.");
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0]["type"], "image");
        assert_eq!(imgs[0]["mimeType"], "image/png");
        assert_eq!(imgs[0]["data"], "iVBORw0KGgo=");
        assert!(!msg.contains("[Attached image:"));

        // Unreadable attachment falls back to path note in RPC message
        let unreadable = AgentImageAttachment {
            path: dir.path().join("gone.png"),
            mime_type: "image/png".to_string(),
            file_name: "gone.png".to_string(),
            byte_len: 10,
        };
        let (fallback_msg, fallback_imgs) =
            prepare_pi_rpc_message_and_images("Check error", &[unreadable]);
        assert!(fallback_imgs.is_empty());
        assert!(fallback_msg.contains("Check error"));
        assert!(fallback_msg.contains("[Attached image:"));
    }

    #[test]
    fn parse_multi_task_subagent_array_with_background_flag() {
        let mut state = AgentTranscriptState::default();
        let line = r#"{"type":"tool_execution_start","toolCallId":"task-call-1","toolName":"task","args":{"background":true,"model":"claude-opus-5-5","tasks":[{"id":"CouncilScopeMaintR3","agent":"reviewer","description":"Review scope","assignment":"Check scope drift in PR"},{"id":"CouncilCorrectnessR3","agent":"reviewer","description":"Review correctness","assignment":"Verify invariants"},{"id":"CouncilSecurityPHIR3","agent":"security","description":"Audit PHI","assignment":"Check PHI redaction"}]}}"#;

        for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
            apply_stream_event(&mut state, ev);
        }

        assert_eq!(state.subagents.len(), 3);
        assert_eq!(state.subagents[0].id, "CouncilScopeMaintR3");
        assert_eq!(state.subagents[0].display_name(), "CouncilScopeMaintR3");
        assert_eq!(state.subagents[0].role, "reviewer");
        assert_eq!(state.subagents[0].model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(
            state.subagents[0].prompt.as_deref(),
            Some("Check scope drift in PR")
        );
        assert_eq!(state.subagents[0].kind, AgentWorkerKind::Subagent);
        assert!(state.subagents[0].is_background);
        assert_eq!(state.subagents[1].id, "CouncilCorrectnessR3");
        assert_eq!(state.subagents[2].id, "CouncilSecurityPHIR3");
        assert_eq!(state.subagents[2].role, "security");
    }

    #[test]
    fn parse_background_bash_creates_background_job_worker() {
        let mut state = AgentTranscriptState::default();
        let start_line = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"bg-bash-1","name":"Bash","input":{"command":"python3 run_blast.py --patients 8412","description":"air1544 blast radius","run_in_background":true}}]}}"#;

        for ev in parse_agent_jsonl_line(AgentBackend::Emu, start_line) {
            apply_stream_event(&mut state, ev);
        }

        assert_eq!(state.subagents.len(), 1);
        let job = &state.subagents[0];
        assert_eq!(job.id, "bg-bash-1");
        assert_eq!(job.kind, AgentWorkerKind::BackgroundJob);
        assert!(job.is_background);
        assert_eq!(job.display_name(), "air1544 blast radius");
        assert_eq!(
            job.prompt.as_deref(),
            Some("python3 run_blast.py --patients 8412")
        );
        assert_eq!(job.status, ToolCallStatus::Running);
    }

    #[test]
    fn subagent_lifecycle_merge_preserves_metadata_steps_output_and_freezes_duration() {
        let mut state = AgentTranscriptState::default();

        let start = r#"{"type":"subagent_start","subagentId":"sa-99","role":"reviewer","label":"CouncilScopeMaintR3","model":"claude-opus-5-5","startedMs":1000,"prompt":"Inspect diff for scope issues","background":true}"#;
        let tool_start = r#"{"type":"subagent_tool_start","subagentId":"sa-99","toolName":"Bash","command":"cd ~/checkouts/air-1544"}"#;
        let tool_end = r#"{"type":"subagent_tool_end","subagentId":"sa-99","toolName":"Bash","command":"cd ~/checkouts/air-1544","isError":true,"output":"exit status 1"}"#;
        let update = r#"{"type":"tool_execution_update","toolCallId":"sa-99","details":{"contextPct":7,"stepCount":5,"metricHeadline":"hits 107","progressPct":65,"output":"events loaded: 61823 patients: 8412 t=446s"}}"#;
        let end = r#"{"type":"subagent_end","subagentId":"sa-99","isError":false,"durationMs":102000,"output":"Final review: LGTM"}"#;

        for line in [start, tool_start, tool_end, update, end] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }

        assert_eq!(state.subagents.len(), 1);
        let worker = &state.subagents[0];
        assert_eq!(worker.id, "sa-99");
        assert_eq!(worker.display_name(), "CouncilScopeMaintR3");
        assert_eq!(worker.role, "reviewer");
        assert_eq!(worker.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(worker.started_ms, 1000);
        assert_eq!(worker.duration_ms, Some(102_000));
        assert_eq!(worker.effective_duration_ms(999_999), 102_000);
        assert_eq!(worker.step_count, 5);
        assert_eq!(worker.context_pct, Some(7));
        assert_eq!(worker.metric_headline.as_deref(), Some("hits 107"));
        assert_eq!(worker.progress_pct, Some(65));
        assert_eq!(
            worker.prompt.as_deref(),
            Some("Inspect diff for scope issues")
        );
        assert!(worker.current_tool_failed);
        assert_eq!(worker.steps.len(), 1);
        assert_eq!(worker.steps[0].status, ToolCallStatus::Failed);
        assert!(worker.output_log.contains("events loaded: 61823"));
        assert!(worker.output_log.contains("Final review: LGTM"));
        assert_eq!(worker.status, ToolCallStatus::Succeeded);
        assert!(worker.is_background);

        // Also test freeze_turn_duration_at freezes still-running workers
        let mut running = AgentSubagentSummary::new(
            "job-live".to_string(),
            "python".to_string(),
            ToolCallStatus::Running,
        );
        running.started_ms = 5_000;
        state.subagents.push(running);
        state.freeze_turn_duration_at(15_000);
        assert_eq!(state.subagents[1].duration_ms, Some(10_000));
    }

    #[test]
    fn legacy_four_field_subagent_summary_deserializes_with_defaults() {
        let legacy_json = r#"{"id":"legacy-1","role":"explorer","status":"running","preview":"Scanning files"}"#;
        let decoded: AgentSubagentSummary =
            serde_json::from_str(legacy_json).expect("deserialize legacy AgentSubagentSummary");
        assert_eq!(decoded.id, "legacy-1");
        assert_eq!(decoded.role, "explorer");
        assert_eq!(decoded.status, ToolCallStatus::Running);
        assert_eq!(decoded.preview.as_deref(), Some("Scanning files"));
        assert_eq!(decoded.kind, AgentWorkerKind::Subagent);
        assert_eq!(decoded.label, None);
        assert_eq!(decoded.model, None);
        assert_eq!(decoded.started_ms, 0);
        assert_eq!(decoded.duration_ms, None);
        assert_eq!(decoded.step_count, 0);
        assert_eq!(decoded.context_pct, None);
        assert_eq!(decoded.current_tool, None);
        assert!(!decoded.current_tool_failed);
        assert_eq!(decoded.metric_headline, None);
        assert_eq!(decoded.progress_pct, None);
        assert_eq!(decoded.prompt, None);
        assert!(decoded.output_log.is_empty());
        assert!(decoded.thinking_text.is_empty());
        assert_eq!(decoded.parent_tool_call_id, None);
        assert!(decoded.steps.is_empty());
        assert!(!decoded.is_background);
        assert_eq!(decoded.display_name(), "explorer");
    }

    #[test]
    fn omp_task_batch_lifecycle_deduplicates_wrappers_progress_and_preserves_subagent_kind() {
        let mut state = AgentTranscriptState::default();

        // 1. Streaming `toolcall_start` with empty args must NOT emit a phantom `task` wrapper.
        let streaming_start = r#"{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","toolCall":{"id":"call_task_42","name":"task","arguments":{}}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, streaming_start) {
            apply_stream_event(&mut state, ev);
        }
        assert!(
            state.subagents.is_empty(),
            "empty streaming task toolcall_start should not emit phantom task card"
        );

        // 2. `tool_execution_start` with `tasks[]` emits ONLY the named child subagent.
        let exec_start = r#"{"type":"tool_execution_start","toolCallId":"call_task_42","toolName":"task","args":{"background":true,"tasks":[{"id":"DelayedSubagent","agent":"task","description":"Sleep 15s","assignment":"Use bash to sleep for 15 seconds. Return: Subagent waited 15 seconds and responded."}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, exec_start) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "DelayedSubagent");
        assert_eq!(state.subagents[0].kind, AgentWorkerKind::Subagent);
        assert_eq!(
            state.subagents[0].parent_tool_call_id.as_deref(),
            Some("call_task_42")
        );
        assert!(
            state.subagents[0].output_log.is_empty(),
            "output_log must not contain the prompt before real output arrives"
        );

        // 3. Outer wrapper update ("Running agent DelayedSubagent...") must NOT create a phantom `task` card.
        let wrapper_update = r#"{"type":"tool_execution_update","toolCallId":"call_task_42","toolName":"task","partialResult":{"content":"Running agent DelayedSubagent. Background task DelayedSubagent running..."}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, wrapper_update) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert!(!state.subagents.iter().any(|s| s.id == "call_task_42"));

        // 4. Repeated `tool_execution_update` ticks with `partialResult.details.progress[]` (recentTools, recentOutput, currentTool + currentToolArgs, toolCount, tokens).
        let progress_tick_1 = r#"{"type":"tool_execution_update","toolCallId":"call_task_42","toolName":"task","partialResult":{"details":{"progress":[{"id":"DelayedSubagent","agent":"task","status":"running","currentTool":"bash","currentToolArgs":{"command":"sleep 15"},"recentTools":[{"tool":"read","args":{"path":"CONTEXT.md"},"isError":false}],"recentOutput":["Checking context..."],"toolCount":2,"tokens":14000,"model":"claude-opus-5-5","thinking":"I will run sleep 15 now."}]}}}"#;
        let progress_tick_2 = r#"{"type":"tool_execution_update","toolCallId":"call_task_42","toolName":"task","partialResult":{"details":{"progress":[{"id":"DelayedSubagent","agent":"task","status":"running","currentTool":"bash","currentToolArgs":"sleep 15","recentTools":[{"tool":"read","args":{"path":"CONTEXT.md"},"isError":false}],"recentOutput":["Checking context...","Waiting 15 seconds..."],"toolCount":2,"tokens":14000,"model":"claude-opus-5-5"}]}}}"#;
        // Also simulate a `jobs[]` snapshot update — must NEVER downgrade Subagent -> BackgroundJob!
        let jobs_tick = r#"{"type":"tool_execution_update","toolCallId":"call_task_42","toolName":"task","partialResult":{"details":{"jobs":[{"id":"DelayedSubagent","status":"running","currentTool":"bash","currentToolArgs":{"command":"sleep 15"},"toolCount":2}]}}}"#;

        for line in [progress_tick_1, progress_tick_2, jobs_tick] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }

        assert_eq!(state.subagents.len(), 1, "zero phantom task wrapper entries");
        let sub = &state.subagents[0];
        assert_eq!(sub.id, "DelayedSubagent");
        assert_eq!(sub.display_name(), "DelayedSubagent");
        assert_eq!(sub.kind, AgentWorkerKind::Subagent);
        assert!(sub.is_background);
        assert_eq!(sub.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(sub.context_pct, Some(7));
        assert_eq!(sub.step_count, 2);
        assert_eq!(sub.current_tool.as_deref(), Some("bash sleep 15"));
        assert_eq!(sub.thinking_text, "I will run sleep 15 now.");
        // Steps must NOT duplicate on repeated ticks: exactly 1 `read` + 1 `bash` (`sleep 15`).
        assert_eq!(sub.steps.len(), 2, "steps were: {:?}", sub.steps);
        assert_eq!(sub.steps[0].label, "read");
        assert_eq!(sub.steps[0].detail.as_deref(), Some("CONTEXT.md"));
        assert_eq!(sub.steps[0].status, ToolCallStatus::Succeeded);
        assert_eq!(sub.steps[1].label, "bash");
        assert_eq!(sub.steps[1].detail.as_deref(), Some("sleep 15"));
        assert_eq!(sub.steps[1].status, ToolCallStatus::Running);
        // Output must NOT duplicate "Checking context..." across repeated snapshots and must NOT contain prompt.
        assert_eq!(sub.output_log, "Checking context...\nWaiting 15 seconds...");
        assert!(!sub.output_log.contains("Use bash to sleep for 15 seconds"));

        // 5. `tool_execution_end` with `details.results[]` finalizes the child cleanly.
        let exec_end = r#"{"type":"tool_execution_end","toolCallId":"call_task_42","toolName":"task","isError":false,"durationMs":16200,"result":{"content":"Running agent DelayedSubagent. Background task DelayedSubagent completed.","details":{"results":[{"id":"DelayedSubagent","agent":"task","status":"completed","durationMs":15400,"model":"claude-opus-5-5","recentTools":[{"tool":"read","args":{"path":"CONTEXT.md"},"isError":false},{"tool":"bash","args":{"command":"sleep 15"},"isError":false}],"output":"Subagent waited 15 seconds and responded."}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, exec_end) {
            apply_stream_event(&mut state, ev);
        }

        assert_eq!(state.subagents.len(), 1);
        let sub = &state.subagents[0];
        assert_eq!(sub.status, ToolCallStatus::Succeeded);
        assert_eq!(sub.duration_ms, Some(15_400));
        assert_eq!(sub.kind, AgentWorkerKind::Subagent);
        assert_eq!(sub.steps.len(), 2, "completed steps must not duplicate: {:?}", sub.steps);
        assert_eq!(sub.steps[1].status, ToolCallStatus::Succeeded);
        assert!(sub.output_log.contains("Subagent waited 15 seconds and responded."));
        assert!(!sub.output_log.contains("Running agent DelayedSubagent"));
    }

    #[test]
    fn freeze_turn_duration_transitions_stale_running_workers_to_succeeded() {
        let mut state = AgentTranscriptState::default();
        let mut worker = AgentSubagentSummary::new(
            "SubagentSmoke".to_string(),
            "sonic".to_string(),
            ToolCallStatus::Running,
        );
        worker.started_ms = 1_000;
        worker.steps.push(AgentWorkerStep {
            call_id: None,
            label: "bash".to_string(),
            status: ToolCallStatus::Running,
            detail: Some("sleep 5".to_string()),
            timestamp_ms: 1_500,
        });
        state.subagents.push(worker);

        state.freeze_turn_duration_at(8_000);
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);
        assert_eq!(state.subagents[0].duration_ms, Some(7_000));
        assert_eq!(state.subagents[0].steps[0].status, ToolCallStatus::Succeeded);
    }

    #[test]
    fn subagent_cost_extraction_merges_and_totals_across_wire_shapes() {
        let mut state = AgentTranscriptState::default();

        // 1. Progress update with nested `usage.cost.total` + `tokens`
        let tick1 = r#"{"type":"tool_execution_update","toolCallId":"call_sub_1","toolName":"task","partialResult":{"details":{"progress":[{"id":"Researcher","agent":"task","status":"running","tokens":12500,"usage":{"cost":{"total":0.14},"input":9000,"output":3500}}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tick1) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].tokens_used, Some(12_500));
        assert!((state.subagents[0].cost_usd.unwrap_or(0.0) - 0.14).abs() < 1e-6);

        // 2. Subsequent update omitting cost must NOT erase previously reported cost
        let tick2 = r#"{"type":"tool_execution_update","toolCallId":"call_sub_1","toolName":"task","partialResult":{"details":{"progress":[{"id":"Researcher","agent":"task","status":"running","currentTool":"read"}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tick2) {
            apply_stream_event(&mut state, ev);
        }
        assert!((state.subagents[0].cost_usd.unwrap_or(0.0) - 0.14).abs() < 1e-6);

        // 3. Final tool_execution_end with two subagents: updated higher cost on #1 + component-summed cost on #2
        let end_line = r#"{"type":"tool_execution_end","toolCallId":"call_sub_1","toolName":"task","isError":false,"result":{"details":{"results":[{"id":"Researcher","agent":"task","status":"completed","costUsd":0.28,"output":"done"},{"id":"Reviewer","agent":"task","status":"completed","usage":{"cost":{"input":0.12,"output":0.08,"cacheRead":0.02}},"output":"lgtm"}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, end_line) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 2);
        assert!((state.subagents[0].cost_usd.unwrap_or(0.0) - 0.28).abs() < 1e-6);
        assert!((state.subagents[1].cost_usd.unwrap_or(0.0) - 0.22).abs() < 1e-6);

        // 4. Single-worker container-level cost fallback (`details.totalCostUsd`)
        let single_container = r#"{"type":"tool_execution_end","toolCallId":"call_sub_2","toolName":"task","isError":false,"result":{"details":{"totalCostUsd":0.35,"results":[{"id":"SoloWorker","agent":"task","status":"completed","output":"ok"}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, single_container) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 3);
        assert!((state.subagents[2].cost_usd.unwrap_or(0.0) - 0.35).abs() < 1e-6);

        assert_eq!(state.costed_subagent_count(), 3);
        assert!((state.total_subagent_cost_usd() - 0.85).abs() < 1e-6);
    }

    #[test]
    fn omp_todo_write_phases_and_ops_populate_plan_steps() {
        let mut state = AgentTranscriptState::default();
        let start_ops = r#"{"type":"tool_execution_start","toolCallId":"t_todo_1","toolName":"todo_write","args":{"ops":[{"op":"replace","phases":[{"name":"Build","tasks":[{"id":"task-1","content":"Wire cost readout","status":"in_progress"},{"id":"task-2","content":"Run tests","status":"pending"}]}]}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, start_ops) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 2);
        assert_eq!(state.plan_steps[0].label, "Wire cost readout");
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::InProgress);
        assert_eq!(state.plan_steps[1].label, "Run tests");
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::Pending);

        let end_phases = r#"{"type":"tool_execution_end","toolCallId":"t_todo_1","toolName":"todo_write","isError":false,"result":{"content":"Updated todos","details":{"phases":[{"name":"Build","tasks":[{"id":"task-1","content":"Wire cost readout","status":"completed"},{"id":"task-2","content":"Run tests","status":"in_progress"}]}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, end_phases) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 2);
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Completed);
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::InProgress);

        // Also test formatted `Tasks:` checklist text output fallback (when details.phases is absent)
        let text_only = r#"{"type":"tool_execution_end","toolCallId":"t_todo_2","toolName":"todo_write","isError":false,"result":{"content":"Overall: 1/3 done, 2 open.\nTasks:\n  - [X] Read the linked review and identify its claims\n  - [ ] Trace the claims to source and available evidence (in progress)\n  - [ ] Give a verdict on each finding"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, text_only) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 3);
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Completed);
        assert_eq!(state.plan_steps[0].label, "Read the linked review and identify its claims");
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::InProgress);
        assert_eq!(state.plan_steps[1].label, "Trace the claims to source and available evidence");
        assert_eq!(state.plan_steps[2].status, PlanStepStatus::Pending);
        assert_eq!(state.plan_steps[2].label, "Give a verdict on each finding");
    }

    #[test]
    fn fun_agent_session_name_is_deterministic_and_varied() {
        let a1 = fun_agent_session_name(42);
        let a2 = fun_agent_session_name(42);
        let b = fun_agent_session_name(43);
        assert_eq!(a1, a2);
        assert_ne!(a1, b);
        assert_eq!(a1.split_whitespace().count(), 2);
        assert_eq!(AgentBackend::ENABLED.first(), Some(&AgentBackend::Omp));
        assert!(AgentBackend::ENABLED.contains(&AgentBackend::Emu));
    }

    #[test]
    fn multi_agent_cli_and_acp_commands_and_parsers_work() {
        let cwd = Path::new("/tmp/project");
        let cfg = AgentHarnessSettings::default();

        // Claude CLI command
        let claude_cmd = build_agent_command(
            AgentBackend::ClaudeCode,
            Path::new("/usr/local/bin/claude"),
            AgentMode::Plan,
            AgentEffort::Medium,
            cwd,
            Some("sess-c1"),
            "review diff",
            &cfg,
        );
        let claude_args: Vec<String> = claude_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(claude_args.contains(&"--output-format".to_string()));
        assert!(claude_args.contains(&"stream-json".to_string()));
        assert!(claude_args.contains(&"--permission-mode".to_string()));
        assert!(claude_args.contains(&"plan".to_string()));
        assert!(claude_args.contains(&"--resume".to_string()));
        assert!(claude_args.contains(&"sess-c1".to_string()));

        // Codex CLI command & parser
        let codex_cmd = build_agent_command(
            AgentBackend::Codex,
            Path::new("/usr/local/bin/codex"),
            AgentMode::Bypass,
            AgentEffort::High,
            cwd,
            None,
            "run tests",
            &cfg,
        );
        let codex_args: Vec<String> = codex_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(codex_args[0], "exec");
        assert!(codex_args.contains(&"--json".to_string()));
        assert!(codex_args.contains(&"--full-auto".to_string()));

        let codex_ev = parse_agent_jsonl_line(
            AgentBackend::Codex,
            r#"{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"All tests pass."}}"#,
        );
        assert!(codex_ev.iter().any(|e| matches!(e, AgentStreamEvent::TextDelta(t) if t == "All tests pass.")));

        // OpenCode CLI parser
        let oc_ev = parse_agent_jsonl_line(
            AgentBackend::OpenCode,
            r#"{"type":"text","sessionID":"oc-7","part":{"text":"Refactored cleanly"}}"#,
        );
        assert!(oc_ev.iter().any(|e| matches!(e, AgentStreamEvent::SessionStarted { session_id, .. } if session_id == "oc-7")));
        assert!(oc_ev.iter().any(|e| matches!(e, AgentStreamEvent::TextDelta(t) if t == "Refactored cleanly")));

        // Antigravity CLI & ACP command
        let agy_cmd = build_agent_command(
            AgentBackend::Antigravity,
            Path::new("/usr/local/bin/agy"),
            AgentMode::Bypass,
            AgentEffort::XHigh,
            cwd,
            None,
            "fix bug",
            &cfg,
        );
        let agy_args: Vec<String> = agy_cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(agy_args.contains(&"--print".to_string()));
        assert!(agy_args.contains(&"stream-json".to_string()));
        assert!(agy_args.contains(&"--dangerously-skip-permissions".to_string()));

        // Interactive terminal TUI command
        let tui = AgentBackend::Omp.interactive_terminal_command(
            Path::new("/usr/local/bin/omp"),
            AgentMode::Bypass,
            Some("abc-123"),
        );
        assert!(tui.contains("--resume 'abc-123'"));
        assert!(tui.contains("--auto-approve"));
    }

    #[test]
    fn acp_stdio_handshake_load_fallback_streaming_and_permission_options() {
        let writer: Vec<u8> = Vec::new();
        let blocks = prepare_acp_prompt_blocks("hello acp", &[]);
        let mut acp = AcpInput::new(
            writer,
            AgentBackend::Antigravity,
            PathBuf::from("/tmp/repo"),
            Some("old-sid".to_string()),
            blocks,
        );
        assert!(acp.send_initialize());
        let mut transport = Some(RunnerTransport::Acp(acp));
        let state_mutex = running_state();
        let mut state = state_mutex.lock();

        // 1. Server replies to initialize advertising loadSession -> client sends session/load
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}"#,
        ));
        // 2. Server fails session/load -> client falls back to session/new
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32001,"message":"session not found"}}"#,
        ));
        // 3. Server replies to session/new -> client records session_id & sends session/prompt
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","id":3,"result":{"sessionId":"live-acp-9"}}"#,
        ));
        assert_eq!(state.session_id.as_deref(), Some("live-acp-9"));

        // 4. Server streams agent_message_chunk & permission request with custom optionId
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"live-acp-9","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working..."}}}}"#,
        ));
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{"toolCall":{"toolCallId":"tc1","title":"Run cargo test"},"options":[{"optionId":"opt-allow","name":"Allow","kind":"allow_once"},{"optionId":"opt-reject","name":"Deny","kind":"reject_once"}]}}"#,
        ));
        assert_eq!(state.active_permissions.len(), 1);
        let resp = build_permission_rpc_response(
            &serde_json::json!(99),
            "allow_once",
            &state.active_permissions[0].options,
        );
        assert_eq!(resp["result"]["outcome"]["optionId"], "opt-allow");

        // 5. Server finishes prompt -> TurnComplete transitions state to Idle
        assert!(handle_acp_stdout_line(
            &mut transport,
            &mut state,
            r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#,
        ));
        assert_eq!(state.status, AgentRunStatus::Idle);
    }

    #[test]
    fn background_bash_jobs_stay_background_kind_and_complete_cleanly() {
        let mut state = AgentTranscriptState::default();

        // 1. Background bash starts -> BackgroundJob
        let start = r#"{"type":"tool_execution_start","toolCallId":"bash_bg_1","toolName":"bash","args":{"command":"git push origin fix/air-1310","background":true}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, start) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(state.subagents[0].status, ToolCallStatus::Running);

        // 2. Streaming update WITHOUT `background: true` must NEVER upgrade BackgroundJob -> Subagent!
        let update = r#"{"type":"tool_execution_update","toolCallId":"bash_bg_1","toolName":"bash","partialResult":{"content":"To https://github.com/org/repo.git"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, update) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(state.subagents[0].model, None);

        // 3. Tool finishes normally -> status transitions to Succeeded with frozen duration
        let end = r#"{"type":"tool_execution_end","toolCallId":"bash_bg_1","toolName":"bash","isError":false,"durationMs":4700,"result":{"content":"[took 4.70s]\npushed"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents[0].kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);
        assert_eq!(state.subagents[0].duration_ms, Some(4_700));

        // 4. Synchronous bash that auto-backgrounds via `[backgrounded as bash-pr, ...]` stays Running as BackgroundJob
        let bg_start = r#"{"type":"tool_execution_start","toolCallId":"bash_auto_2","toolName":"bash","args":{"command":"bash scripts/pr_gate.sh"}}"#;
        let bg_end = r#"{"type":"tool_execution_end","toolCallId":"bash_auto_2","toolName":"bash","isError":false,"durationMs":2000,"result":{"content":"[backgrounded as bash-pr, deadline 1260s total]"}}"#;
        for line in [bg_start, bg_end] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        let bg_pr = state
            .subagents
            .iter()
            .find(|w| w.id == "bash-pr")
            .expect("auto-backgrounded bash job should be tracked");
        assert_eq!(bg_pr.kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(bg_pr.status, ToolCallStatus::Running);
        assert!(bg_pr.is_background);

        // 5. Steered user message clears matching pi_queued item and appends chronologically
        state.pi_queued.push(PiQueuedMessage {
            id: Uuid::new_v4(),
            kind: PiQueueKind::Steer,
            text: "where are we".to_string(),
            rpc_message: "where are we".into(),
            attachments: Vec::new(),
        });
        let user_echo = r#"{"type":"message_start","message":{"role":"user","content":"where are we"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, user_echo) {
            apply_stream_event(&mut state, ev);
        }
        assert!(state.pi_queued.is_empty());
        assert!(matches!(
            state.items.last(),
            Some(TranscriptItem::UserPrompt { text, .. }) if text == "where are we"
        ));
    }
    #[test]
    fn omp_native_todo_tool_snapshots_populate_plan_steps_including_abandoned() {
        let mut state = AgentTranscriptState::default();
        let init = r#"{"type":"tool_execution_start","toolCallId":"todo1","toolName":"todo","args":{"op":"init","list":[{"phase":"Tasks","items":["Read the review","Trace claims","Give verdict"]}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, init) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 3);
        assert!(state.plan_steps.iter().all(|s| s.status == PlanStepStatus::Pending));

        let end = r#"{"type":"tool_execution_end","toolCallId":"todo1","toolName":"todo","isError":false,"result":{"content":"ok","details":{"op":"start","storage":"session","phases":[{"name":"Tasks","tasks":[{"content":"Read the review","status":"completed"},{"content":"Trace claims","status":"in_progress"},{"content":"Give verdict","status":"abandoned"}]}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.plan_steps.len(), 3);
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Completed);
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::InProgress);
        assert_eq!(state.plan_steps[2].status, PlanStepStatus::Skipped);
    }

    #[test]
    fn omp_subagent_frames_and_wait_job_snapshots_classify_workers_and_irc_renders() {
        let mut state = AgentTranscriptState::default();
        let lifecycle = r#"{"type":"subagent_lifecycle","payload":{"id":"SourcePages","agent":"task","description":"Adding exact proof","status":"started","parentToolCallId":"call_t1","index":0}}"#;
        let progress = r#"{"type":"subagent_progress","payload":{"index":0,"agent":"task","task":"t","parentToolCallId":"call_t1","progress":{"id":"SourcePages","agent":"task","status":"running","currentTool":"edit","toolCount":21,"tokens":9000,"cost":0.17,"resolvedModel":"openai/gpt-6.2-sol:high","recentOutput":["editing chart_pages.py"]}}}"#;
        for line in [lifecycle, progress] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        assert_eq!(state.subagents.len(), 1);
        let sp = &state.subagents[0];
        assert_eq!(sp.id, "SourcePages");
        assert_eq!(sp.kind, AgentWorkerKind::Subagent);
        assert_eq!(sp.status, ToolCallStatus::Running);
        assert_eq!(sp.parent_tool_call_id.as_deref(), Some("call_t1"));
        assert_eq!(sp.step_count, 21);
        assert!((sp.cost_usd.unwrap_or(0.0) - 0.17).abs() < 1e-9);
        assert_eq!(sp.model.as_deref(), Some("openai/gpt-6.2-sol:high"));

        let done = r#"{"type":"subagent_lifecycle","payload":{"id":"SourcePages","agent":"task","status":"completed","parentToolCallId":"call_t1","index":0}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, done) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);

        // `wait` job snapshots: bash => background job, task => subagent
        let wait = r#"{"type":"tool_execution_update","toolCallId":"w1","toolName":"wait","partialResult":{"details":{"op":"wait","jobs":[{"id":"cargo-build","type":"bash","status":"running","label":"cargo build","durationMs":4000},{"id":"RecoverySafety","type":"task","status":"completed","label":"RecoverySafety","durationMs":197000,"cost":0.178,"resolvedModel":"gpt-6.2-sol"}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, wait) {
            apply_stream_event(&mut state, ev);
        }
        let bash = state.subagents.iter().find(|w| w.id == "cargo-build").expect("bash job");
        assert_eq!(bash.kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(bash.status, ToolCallStatus::Running);
        let rec = state.subagents.iter().find(|w| w.id == "RecoverySafety").expect("task job");
        assert_eq!(rec.kind, AgentWorkerKind::Subagent);
        assert_eq!(rec.status, ToolCallStatus::Succeeded);

        // IRC message frame becomes a transcript row
        let irc = r#"{"type":"irc_message","message":{"role":"custom","customType":"irc:incoming","content":"x","details":{"id":"1","from":"SourcePages","fromLabel":"SourcePages","message":"Approved: hash legacy PDFs","fromParent":true}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, irc) {
            apply_stream_event(&mut state, ev);
        }
        assert!(matches!(
            state.items.last(),
            Some(TranscriptItem::IrcMessage { from, body, channel, .. })
                if from == "SourcePages" && body.starts_with("Approved") && channel == "incoming"
        ));

        let line = format_pi_steer_subagent_command("SourcePages", "use async S3");
        assert!(line.ends_with('\n'));
        let v: Value = serde_json::from_str(line.trim()).expect("json");
        assert_eq!(v["type"], "steer_subagent");
        assert_eq!(v["subagentId"], "SourcePages");
        assert_eq!(v["message"], "use async S3");
    }

    #[test]
    fn emu_extension_status_cancel_widget_and_error_frames_parse_cleanly() {
        let mut state = AgentTranscriptState::default();

        // 1. `emu.ext.*` status frame announces extension without polluting pi_status_text or UI cards.
        let ext_announce = r#"{"type":"extension_ui_request","id":"1","method":"setStatus","statusKey":"emu.ext.emu-core","statusText":"{\"id\":\"emu-core\",\"version\":\"0.1.0\",\"agent\":\"main\"}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, ext_announce) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.emu_extensions.len(), 1);
        assert_eq!(state.emu_extensions[0].id, "emu-core");
        assert_eq!(state.emu_extensions[0].version, "0.1.0");
        assert!(state.pi_status_text.is_none());
        assert!(state.pi_ui_requests.is_empty());

        // Re-announcement updates version in place without duplicating.
        let ext_update = r#"{"type":"extension_ui_request","id":"2","method":"setStatus","statusKey":"emu.ext.emu-core","statusText":"{\"id\":\"emu-core\",\"version\":\"0.2.0\"}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, ext_update) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.emu_extensions.len(), 1);
        assert_eq!(state.emu_extensions[0].version, "0.2.0");

        // 2. `emu.workflow` emits clean human-readable status, while unknown `emu.*` is ignored.
        let wf = r#"{"type":"extension_ui_request","id":"3","method":"setStatus","statusKey":"emu.workflow","statusText":"{\"slug\":\"release-check\",\"name\":\"Release Check\",\"state\":\"running\"}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, wf) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.pi_status_text.as_deref(), Some("Workflow: Release Check"));

        let raw_emu = r#"{"type":"extension_ui_request","id":"4","method":"setStatus","statusKey":"emu.telemetry","statusText":"{\"raw\":true}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, raw_emu) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.pi_status_text.as_deref(), Some("Workflow: Release Check"));

        // 3. `setWidget` and `setTitle` are ignored cleanly (never turned into Notify banners).
        let widget = r#"{"type":"extension_ui_request","id":"5","method":"setWidget","widgetKey":"autoresearch"}"#;
        let title = r#"{"type":"extension_ui_request","id":"6","method":"setTitle","title":"Emu"}"#;
        for line in [widget, title] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        assert!(state.pi_ui_requests.is_empty());

        // 4. `confirm` followed by `cancel` resolves the dialog and clears awaiting-input label.
        let confirm = r#"{"type":"extension_ui_request","id":"dlg-9","method":"confirm","title":"Allow bash?","message":"git push --force"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, confirm) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.pi_ui_requests.len(), 1);
        assert!(state.pi_ui_requests[0].resolved.is_none());
        assert!(state.last_activity_label.as_deref().unwrap_or("").starts_with("Awaiting input:"));

        let cancel = r#"{"type":"extension_ui_request","id":"7","method":"cancel","targetId":"dlg-9"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, cancel) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.pi_ui_requests[0].resolved.as_deref(), Some("cancelled"));
        assert!(state.last_activity_label.is_none());

        // 5. `extension_error` surfaces a non-fatal SystemNotice.
        let err = r#"{"type":"extension_error","extensionPath":"/tmp/emu-ask.ts","event":"tool_call","error":"boom"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, err) {
            apply_stream_event(&mut state, ev);
        }
        assert!(matches!(
            state.items.last(),
            Some(TranscriptItem::SystemNotice { text, is_error: false, .. })
                if text.contains("emu-ask.ts") && text.contains("boom")
        ));
    }

    #[test]
    fn build_agent_command_loads_bundled_emu_extensions_respects_disabled_and_sets_mode_env() {
        let tmp = tempdir().expect("tempdir");
        let omp_bin = tmp.path().join("omp");
        fs::write(&omp_bin, "#!/bin/sh\n").expect("write omp");

        let mut cfg = AgentHarnessSettings {
            emu_extensions_disabled: vec!["emu-memory".to_string(), "emu-workflows".to_string()],
            ..AgentHarnessSettings::default()
        };
        cfg.pi.extensions = vec!["./custom-user-ext.ts".to_string()];

        let cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Bypass,
            AgentEffort::High,
            tmp.path(),
            None,
            "hello",
            &cfg,
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let ext_args: Vec<&str> = args
            .windows(2)
            .filter_map(|w| (w[0] == "-e").then_some(w[1].as_str()))
            .collect();

        assert!(ext_args.iter().any(|p| p.ends_with("emu-core.ts")));
        assert!(ext_args.iter().any(|p| p.ends_with("emu-app.ts")));
        assert!(ext_args.iter().any(|p| p.ends_with("emu-ask.ts")));
        assert!(ext_args.iter().any(|p| p.ends_with("emu-permissions.ts")));
        assert!(!ext_args.iter().any(|p| p.ends_with("emu-memory.ts")));
        assert!(!ext_args.iter().any(|p| p.ends_with("emu-workflows.ts")));
        // User extensions come after bundled Emu extensions so users can override/extend.
        assert_eq!(ext_args.last().copied(), Some("./custom-user-ext.ts"));
        assert!(!args.contains(&"--no-ui".to_string()));

        let mode_env = cmd
            .get_envs()
            .find(|(k, _)| *k == "TERMEMU_AGENT_MODE")
            .and_then(|(_, v)| v.map(|val| val.to_string_lossy().into_owned()));
        assert_eq!(mode_env.as_deref(), Some("bypass"));
        // omp fallback skips stock_pi_only extensions to avoid built-in tool collisions.
        assert!(!ext_args.iter().any(|p| p.ends_with("emu-subagents.ts")));

        // Stock `pi` loads ALL bundled Emu extensions (including subagents, todo, background, btw, goal, mcp, artifacts),
        // filters out incompatible `.omp/` extensions like `omp-artifacts`, and sets `TERMEMU_PI_BIN`.
        let pi_bin = tmp.path().join("pi");
        fs::write(&pi_bin, "#!/bin/sh\n").expect("write pi");
        let mut pi_cfg = AgentHarnessSettings::default();
        pi_cfg.pi.extensions = vec![
            "/Users/test/.omp/agent/extensions/omp-artifacts/artifacts.ts".to_string(),
            "./my-stock-pi-ext.ts".to_string(),
        ];
        let pi_cmd = build_agent_command(
            AgentBackend::Emu,
            &pi_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            Some("sess-pi-99"),
            "hello",
            &pi_cfg,
        );
        let pi_args: Vec<String> = pi_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let pi_exts: Vec<&str> = pi_args
            .windows(2)
            .filter_map(|w| (w[0] == "-e").then_some(w[1].as_str()))
            .collect();
        for expected in [
            "emu-core.ts",
            "emu-todo.ts",
            "emu-subagents.ts",
            "emu-background.ts",
            "emu-app.ts",
            "emu-artifacts.ts",
            "emu-ask.ts",
            "emu-permissions.ts",
            "emu-memory.ts",
            "emu-workflows.ts",
            "emu-btw.ts",
            "emu-goal.ts",
            "emu-mcp.ts",
        ] {
            assert!(
                pi_exts.iter().any(|p| p.ends_with(expected)),
                "expected stock pi to load {expected}"
            );
        }
        assert!(
            !pi_exts.iter().any(|p| p.contains("omp-artifacts")),
            "must filter out omp-only extension paths when running stock pi"
        );
        assert_eq!(pi_exts.last().copied(), Some("./my-stock-pi-ext.ts"));
        assert!(pi_args.windows(2).any(|w| w == ["--session-id", "sess-pi-99"]));
        let pi_bin_env = pi_cmd
            .get_envs()
            .find(|(k, _)| *k == "TERMEMU_PI_BIN")
            .and_then(|(_, v)| v.map(|val| val.to_string_lossy().into_owned()));
        assert_eq!(pi_bin_env.as_deref(), Some(pi_bin.to_string_lossy().as_ref()));
    }

    #[test]
    fn emu_structured_status_channels_populate_todos_workers_a2a_goal_and_btw() {
        let mut state = AgentTranscriptState::default();

        let todo_frame = r#"{"type":"extension_ui_request","id":"1","method":"setStatus","statusKey":"emu.todo","statusText":"{\"phases\":[{\"name\":\"Build\",\"items\":[{\"id\":\"task-1\",\"content\":\"Install pi\",\"status\":\"completed\"},{\"id\":\"task-2\",\"content\":\"Wire extensions\",\"status\":\"in_progress\"},{\"id\":\"task-3\",\"content\":\"Old step\",\"status\":\"abandoned\"}]}]}"}"#;
        let sub_frame = r#"{"type":"extension_ui_request","id":"2","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"ScoutA\",\"kind\":\"subagent\",\"role\":\"scout\",\"label\":\"Inspect parser\",\"status\":\"running\",\"step_count\":3,\"cost_usd\":0.05,\"model\":\"claude-opus-5-5\",\"steps\":[{\"tool\":\"read\",\"summary\":\"agent.rs\",\"status\":\"succeeded\"}]}"}"#;
        let bg_frame = r#"{"type":"extension_ui_request","id":"3","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-a1\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"cargo test\",\"status\":\"succeeded\",\"exit_code\":0,\"duration_ms\":4200,\"recent_output\":[\"test result: ok.\"]}"}"#;
        let a2a_frame = r#"{"type":"extension_ui_request","id":"4","method":"setStatus","statusKey":"emu.a2a","statusText":"{\"from\":\"user\",\"to\":\"ScoutA\",\"body\":\"focus on tests\",\"channel\":\"injected\"}"}"#;
        let goal_frame = r#"{"type":"extension_ui_request","id":"5","method":"setStatus","statusKey":"emu.goal","statusText":"{\"objective\":\"Move to stock pi\",\"status\":\"active\",\"done\":2,\"total\":4}"}"#;
        let btw_frame = r#"{"type":"extension_ui_request","id":"6","method":"setStatus","statusKey":"emu.btw","statusText":"{\"question\":\"Port?\",\"answer\":\"6379\",\"status\":\"done\"}"}"#;

        for line in [todo_frame, sub_frame, bg_frame, a2a_frame, goal_frame, btw_frame] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }

        assert_eq!(state.plan_steps.len(), 3);
        assert_eq!(state.plan_steps[0].status, PlanStepStatus::Completed);
        assert_eq!(state.plan_steps[1].status, PlanStepStatus::InProgress);
        assert_eq!(state.plan_steps[2].status, PlanStepStatus::Skipped);

        let scout = state.subagents.iter().find(|w| w.id == "ScoutA").expect("ScoutA");
        assert_eq!(scout.kind, AgentWorkerKind::Subagent);
        assert_eq!(scout.step_count, 3);
        assert!((scout.cost_usd.unwrap_or(0.0) - 0.05).abs() < 1e-9);
        assert_eq!(scout.steps.len(), 1);

        let bg = state.subagents.iter().find(|w| w.id == "bg-a1").expect("bg-a1");
        assert_eq!(bg.kind, AgentWorkerKind::BackgroundJob);
        assert_eq!(bg.status, ToolCallStatus::Succeeded);
        assert_eq!(bg.duration_ms, Some(4200));

        assert!(state.items.iter().any(|item| matches!(
            item,
            TranscriptItem::IrcMessage { from, to, body, channel, .. }
                if from == "user" && to.as_deref() == Some("ScoutA") && body == "focus on tests" && channel == "injected"
        )));
        assert_eq!(state.pi_status_text.as_deref(), Some("BTW: 6379"));

        // Verify atomic file-inbox steering on stock pi (`AgentRunner::send_steer_subagent`)
        let ctrl_tmp = tempdir().expect("ctrl");
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        *runner.active_control_dir.lock() = Some(ctrl_tmp.path().to_path_buf());
        assert!(runner.send_steer_subagent("ScoutA", "tighten parser"));
        let files: Vec<_> = fs::read_dir(ctrl_tmp.path().join("in"))
            .expect("read in")
            .flatten()
            .collect();
        assert_eq!(files.len(), 1);
        let raw = fs::read_to_string(files[0].path()).expect("read cmd");
        let cmd_json: Value = serde_json::from_str(&raw).expect("parse cmd");
        assert_eq!(cmd_json["type"], "steer_subagent");
        assert_eq!(cmd_json["subagentId"], "ScoutA");
        assert_eq!(cmd_json["message"], "tighten parser");
    }

    #[test]
    fn bg_run_tool_and_emu_worker_deduplicate_to_single_live_job() {
        let mut state = AgentTranscriptState::default();

        // 1. `bg_run` tool call starts -> creates temporary launcher placeholder with call_id.
        let tool_start = r#"{"type":"tool_execution_start","toolCallId":"call_bg_1","toolName":"bg_run","args":{"command":"python3 -m http.server 8765 --bind 127.0.0.1"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tool_start) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "call_bg_1");

        // 2. `emu-background` emits `emu.worker` with real `bg-dccd9b` id & parent_tool_call_id.
        let worker_running = r#"{"type":"extension_ui_request","id":"u1","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-dccd9b\",\"parent_tool_call_id\":\"call_bg_1\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"python3 -m http.server 8765 --bind 127.0.0.1\",\"status\":\"running\",\"started_ms\":1000}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, worker_running) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bg-dccd9b");
        assert_eq!(state.subagents[0].status, ToolCallStatus::Running);

        // 3. `bg_run` tool finishes returning "Started background job bg-dccd9b..." — must NOT duplicate
        //    AND must NOT prematurely mark `bg-dccd9b` as Succeeded while it is still running!
        let tool_end = r#"{"type":"tool_execution_end","toolCallId":"call_bg_1","toolName":"bg_run","isError":false,"result":{"content":[{"type":"text","text":"Started background job bg-dccd9b (pid 58591): python3 -m http.server 8765 --bind 127.0.0.1"}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tool_end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bg-dccd9b");
        assert_eq!(state.subagents[0].status, ToolCallStatus::Running);

        // 4. Fallback case: even without `parent_tool_call_id`, an existing `bg_run` placeholder is
        //    deduplicated when the matching `bg-*` worker arrives.
        let mut legacy = AgentTranscriptState::default();
        for line in [
            tool_start,
            tool_end,
            r#"{"type":"extension_ui_request","id":"u2","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-dccd9b\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"python3 -m http.server 8765 --bind 127.0.0.1\",\"status\":\"running\",\"started_ms\":1000}"}"#,
        ] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut legacy, ev);
            }
        }
        assert_eq!(legacy.subagents.len(), 1);
        assert_eq!(legacy.subagents[0].id, "bg-dccd9b");
        assert_eq!(legacy.subagents[0].status, ToolCallStatus::Running);
    }

    #[test]
    fn yolo_and_mode_approval_forwarding_and_live_policy_file() {
        let tmp = tempdir().expect("tempdir");
        let pi_bin = tmp.path().join("pi");
        let omp_bin = tmp.path().join("omp");
        fs::write(&pi_bin, "#!/bin/sh\n").expect("write pi");
        fs::write(&omp_bin, "#!/bin/sh\n").expect("write omp");

        // Default config has Tool Approval = "Yolo" and Auto mode -> forwards yolo to BOTH pi & omp
        let default_cfg = AgentHarnessSettings::default();
        let pi_cmd = build_agent_command(
            AgentBackend::Emu,
            &pi_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "edit file",
            &default_cfg,
        );
        let pi_approval = pi_cmd
            .get_envs()
            .find(|(k, _)| *k == "TERMEMU_TOOL_APPROVAL")
            .and_then(|(_, v)| v.map(|val| val.to_string_lossy().into_owned()));
        assert_eq!(pi_approval.as_deref(), Some("yolo"));

        let omp_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "edit file",
            &default_cfg,
        );
        let omp_args: Vec<String> = omp_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(omp_args.windows(2).any(|w| w == ["--approval-mode", "yolo"]));
        assert!(omp_args.contains(&"--auto-approve".to_string()));

        // AcceptEdits with Always ask escalates to "write" so edits auto-approve
        let mut strict_cfg = AgentHarnessSettings::default();
        strict_cfg.pi.interaction.tool_approval = "Always ask".to_string();
        let accept_cmd = build_agent_command(
            AgentBackend::Emu,
            &omp_bin,
            AgentMode::AcceptEdits,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "edit file",
            &strict_cfg,
        );
        let accept_args: Vec<String> = accept_cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(accept_args.windows(2).any(|w| w == ["--approval-mode", "write"]));
        assert!(!accept_args.contains(&"--auto-approve".to_string()));

        // Live control dir policy update writes atomic policy-mode.json
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        *runner.active_control_dir.lock() = Some(tmp.path().to_path_buf());
        runner.update_active_policy_mode(AgentMode::Bypass, "Always ask");
        let raw = fs::read_to_string(tmp.path().join("policy-mode.json")).expect("read policy");
        let parsed: Value = serde_json::from_str(&raw).expect("parse policy");
        assert_eq!(parsed["mode"], "bypass");
        assert_eq!(parsed["toolApproval"], "yolo");
    }

    #[test]
    fn main_agent_session_cost_accumulates_without_double_counting_and_syncs_session_stats() {
        let mut state = AgentTranscriptState::default();

        // Simulate a 3-step stock pi turn where each step emits message_end AND turn_end
        // (plus a codemode toolResult carrying classifier usage, and a tiny $0.01 final reply).
        let turn_lines = [
            r#"{"type":"turn_start"}"#,
            r#"{"type":"message_start","message":{"role":"assistant","model":"claude-opus-4-6"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":4000,"output":300,"cacheRead":10000,"contextWindow":200000,"cost":{"total":0.12}}}}"#,
            r#"{"type":"message_end","message":{"role":"toolResult","toolName":"codemode","usage":{"input":200,"output":15,"cost":{"total":0.03}}}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":4000,"output":300,"cacheRead":10000,"contextWindow":200000,"cost":{"total":0.12}}}}"#,
            r#"{"type":"turn_start"}"#,
            r#"{"type":"message_start","message":{"role":"assistant","model":"claude-opus-4-6"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":5000,"output":500,"cacheRead":14000,"contextWindow":200000,"cost":{"total":0.25}}}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":5000,"output":500,"cacheRead":14000,"contextWindow":200000,"cost":{"total":0.25}}}}"#,
            r#"{"type":"turn_start"}"#,
            r#"{"type":"message_start","message":{"role":"assistant","model":"claude-opus-4-6"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":100,"output":25,"cacheRead":19500,"contextWindow":200000,"cost":{"total":0.01}}}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","model":"claude-opus-4-6","usage":{"input":100,"output":25,"cacheRead":19500,"contextWindow":200000,"cost":{"total":0.01}}}}"#,
        ];

        for line in turn_lines {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }

        // Total must be 0.12 + 0.03 + 0.25 + 0.01 = 0.41 (NOT overwritten to 0.01 and NOT double-counted!)
        assert!((state.total_cost_usd.unwrap_or(0.0) - 0.41).abs() < 1e-6);
        assert!((state.token_usage.cost_usd - 0.41).abs() < 1e-6);
        // Context tokens reflect the latest assistant message (not clobbered by toolResult)
        assert_eq!(state.token_usage.input_tokens, 100);
        assert_eq!(state.token_usage.cache_read_tokens, 19_500);

        // Next turn: `init-stats` response from `get_session_stats` heals any prior session total,
        // and subsequent messages accumulate cleanly on top.
        state.current_turn_accumulated_cost_usd = 0.0;
        let stats_resp = r#"{"id":"init-stats","type":"response","command":"get_session_stats","success":true,"data":{"sessionId":"s-1","cost":1.85,"contextUsage":{"tokens":24000,"contextWindow":200000}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, stats_resp) {
            apply_stream_event(&mut state, ev);
        }
        assert!((state.total_cost_usd.unwrap_or(0.0) - 1.85).abs() < 1e-6);
        assert!((state.token_usage.cost_usd - 1.85).abs() < 1e-6);

        let next_step = [
            r#"{"type":"message_end","message":{"role":"assistant","usage":{"input":300,"output":80,"cost":{"total":0.15}}}}"#,
            r#"{"type":"turn_end","message":{"role":"assistant","usage":{"input":300,"output":80,"cost":{"total":0.15}}}}"#,
            r#"{"type":"compaction_end","reason":"threshold","result":{"summary":"compacted","usage":{"cost":{"total":0.04}}}}"#,
        ];
        for line in next_step {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        assert!((state.total_cost_usd.unwrap_or(0.0) - 2.04).abs() < 1e-6);
        assert!((state.token_usage.cost_usd - 2.04).abs() < 1e-6);

        // When `get_session_stats` comes from `omp` (`premiumRequests` present -> includes subagents),
        // subtract tracked subagent spend so main + subagent total never double-counts.
        let mut omp_state = AgentTranscriptState::default();
        let mut sub =
            AgentSubagentSummary::new("sa-1".to_string(), "scout".to_string(), ToolCallStatus::Succeeded);
        sub.cost_usd = Some(0.50);
        omp_state.subagents.push(sub);
        let omp_stats = r#"{"id":"init-stats","type":"response","command":"get_session_stats","success":true,"data":{"sessionId":"s-omp","cost":2.20,"premiumRequests":4}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, omp_stats) {
            apply_stream_event(&mut omp_state, ev);
        }
        assert!((omp_state.total_cost_usd.unwrap_or(0.0) - 1.70).abs() < 1e-6);

        // Restoring history keeps `token_usage.cost_usd` synced with `total_cost_usd` and accumulates new spend.
        let runner = AgentRunner::new(None, Arc::new(|| {}));
        runner.load_history_snapshot(Some("hist-1".to_string()), Vec::new(), 2, Some(0.75));
        let restored = runner.snapshot();
        assert!((restored.token_usage.cost_usd - 0.75).abs() < 1e-6);
        assert_eq!(restored.total_cost_usd, Some(0.75));
    }

    #[test]
    fn emu_parallel_reads_keep_identity_and_clear_finished_tool() {
        let mut state = AgentTranscriptState::default();
        for (status, output) in [("running", "checking"), ("failed", "found"), ("failed", "found two")] {
            let payload = serde_json::json!({
                "id": "scout", "kind": "subagent", "status": "running", "background": true,
                "output_mode": "snapshot", "output": output, "tokens": 90,
                "current_tool": (status == "running").then_some("read lib.rs"),
                "steps": [
                    {"call_id":"a", "tool":"read", "summary":"lib.rs", "status":status, "timestamp_ms":7},
                    {"call_id":"b", "tool":"read", "summary":"lib.rs", "status":"succeeded"}
                ]
            });
            let frame = serde_json::json!({
                "type":"extension_ui_request", "method":"setStatus", "id":"1",
                "statusKey":"emu.worker", "statusText":payload.to_string()
            });
            for event in parse_agent_jsonl_line(AgentBackend::Emu, &frame.to_string()) {
                apply_stream_event(&mut state, event);
            }
        }
        let worker = &state.subagents[0];
        assert!(worker.is_background);
        assert_eq!(worker.tokens_used, Some(90));
        assert_eq!(worker.output_log, "found two");
        assert_eq!(worker.current_tool, None);
        assert_eq!(worker.steps.len(), 2);
        assert_eq!(worker.steps[0].timestamp_ms, 7);
        assert_eq!(worker.steps[0].status, ToolCallStatus::Failed);
        assert_eq!(worker.steps[1].status, ToolCallStatus::Succeeded);
    }

    #[test]
    fn background_job_snapshot_output_updates_in_place_with_progress_and_prompt() {
        let mut state = AgentTranscriptState::default();

        let tick1 = r#"{"type":"extension_ui_request","id":"b1","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-py1\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"pytest -q\",\"prompt\":\"pytest -q tests/\",\"status\":\"running\",\"summary\":\"tests/test_a.py .\",\"output\":\"collected 10 items\\ntests/test_a.py .\",\"output_mode\":\"snapshot\",\"recent_output\":[\"collected 10 items\",\"tests/test_a.py .\"],\"metric_headline\":\"Collected 10 items\",\"started_ms\":1000}"}"#;
        let tick2 = r#"{"type":"extension_ui_request","id":"b2","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-py1\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"pytest -q\",\"prompt\":\"pytest -q tests/\",\"status\":\"running\",\"summary\":\"tests/test_a.py .. [ 20%]\",\"output\":\"collected 10 items\\ntests/test_a.py .. [ 20%]\",\"output_mode\":\"snapshot\",\"recent_output\":[\"collected 10 items\",\"tests/test_a.py .. [ 20%]\"],\"progress_pct\":20,\"metric_headline\":\"Tests (10) 20%\",\"started_ms\":1000}"}"#;
        let tick3 = r#"{"type":"extension_ui_request","id":"b3","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-py1\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"pytest -q\",\"prompt\":\"pytest -q tests/\",\"status\":\"succeeded\",\"summary\":\"10 passed in 2.4s\",\"output\":\"collected 10 items\\ntests/test_a.py .......... [100%]\\n10 passed in 2.4s\",\"output_mode\":\"snapshot\",\"progress_pct\":100,\"metric_headline\":\"10 passed\",\"started_ms\":1000,\"duration_ms\":2400}"}"#;

        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tick1) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].prompt.as_deref(), Some("pytest -q tests/"));
        assert_eq!(
            state.subagents[0].output_log,
            "collected 10 items\ntests/test_a.py ."
        );
        assert_eq!(
            state.subagents[0].metric_headline.as_deref(),
            Some("Collected 10 items")
        );

        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tick2) {
            apply_stream_event(&mut state, ev);
        }
        // Snapshot mode replaces in place rather than duplicating earlier lines.
        assert_eq!(
            state.subagents[0].output_log,
            "collected 10 items\ntests/test_a.py .. [ 20%]"
        );
        assert_eq!(state.subagents[0].progress_pct, Some(20));
        assert_eq!(
            state.subagents[0].metric_headline.as_deref(),
            Some("Tests (10) 20%")
        );

        for ev in parse_agent_jsonl_line(AgentBackend::Emu, tick3) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);
        assert_eq!(state.subagents[0].progress_pct, Some(100));
        assert_eq!(
            state.subagents[0].metric_headline.as_deref(),
            Some("10 passed")
        );
        assert_eq!(state.subagents[0].duration_ms, Some(2400));
        assert_eq!(
            state.subagents[0].output_log.matches("collected 10 items").count(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn rpc_keeps_stdin_open_for_running_background_job_after_agent_end_until_completion() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        let tmp = tempdir().expect("tempdir");
        let fake_pi = tmp.path().join("pi");
        // Emits a running background job, ends the turn (`agent_end`), then keeps running only
        // while stdin stays open (like stock `pi --mode rpc`), emits live pytest output + final
        // completion, and exits once stdin closes.
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"prompt"'*)
      printf '{"type":"agent_start","sessionId":"bg-rpc-1"}\n'
      printf '{"type":"extension_ui_request","id":"w1","method":"setStatus","statusKey":"emu.worker","statusText":"{\\"id\\":\\"bg-py9\\",\\"kind\\":\\"background_job\\",\\"role\\":\\"bash\\",\\"label\\":\\"pytest\\",\\"status\\":\\"running\\",\\"started_ms\\":1000}"}\n'
      printf '{"type":"agent_end"}\n'
      (
        sleep 0.15
        printf '{"type":"extension_ui_request","id":"w2","method":"setStatus","statusKey":"emu.worker","statusText":"{\\"id\\":\\"bg-py9\\",\\"kind\\":\\"background_job\\",\\"role\\":\\"bash\\",\\"label\\":\\"pytest\\",\\"status\\":\\"running\\",\\"output\\":\\"collected 5 items\\\\ntests/test_ok.py .. [ 40%%]\\",\\"output_mode\\":\\"snapshot\\",\\"progress_pct\\":40,\\"started_ms\\":1000}"}\n'
        sleep 0.15
        printf '{"type":"extension_ui_request","id":"w3","method":"setStatus","statusKey":"emu.worker","statusText":"{\\"id\\":\\"bg-py9\\",\\"kind\\":\\"background_job\\",\\"role\\":\\"bash\\",\\"label\\":\\"pytest\\",\\"status\\":\\"succeeded\\",\\"output\\":\\"collected 5 items\\\\n5 passed in 0.3s\\",\\"output_mode\\":\\"snapshot\\",\\"progress_pct\\":100,\\"metric_headline\\":\\"5 passed\\",\\"started_ms\\":1000,\\"duration_ms\\":300}"}\n'
      ) &
      ;;
  esac
done
"#;
        fs::write(&fake_pi, script).expect("write fake pi");
        let mut perms = fs::metadata(&fake_pi).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_pi, perms).expect("chmod");

        let cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::Auto,
            custom_pi_binary: Some(fake_pi.display().to_string()),
            ..AgentHarnessSettings::default()
        };

        let runner = AgentRunner::new(None, Arc::new(|| {}));
        runner
            .send_prompt_with_config(
                AgentBackend::Emu,
                AgentMode::Auto,
                AgentEffort::Medium,
                tmp.path(),
                "run pytest in background".to_string(),
                &cfg,
            )
            .expect("spawn fake pi rpc");

        // Wait until the background job finishes AFTER agent_end.
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut saw_finished = false;
        while Instant::now() < deadline {
            let snap = runner.snapshot();
            if let Some(bg) = snap.subagents.iter().find(|w| w.id == "bg-py9")
                && bg.status == ToolCallStatus::Succeeded
            {
                saw_finished = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(
            saw_finished,
            "background job should continue streaming and finish after agent_end instead of being killed by premature stdin EOF"
        );
        let snap = runner.snapshot();
        assert_eq!(snap.status, AgentRunStatus::Idle);
        let bg = snap
            .subagents
            .iter()
            .find(|w| w.id == "bg-py9")
            .expect("bg-py9 present");
        assert_eq!(bg.status, ToolCallStatus::Succeeded);
        assert_eq!(bg.progress_pct, Some(100));
        assert_eq!(bg.metric_headline.as_deref(), Some("5 passed"));
        assert!(bg.output_log.contains("5 passed in 0.3s"));
    }

    #[cfg(unix)]
    #[test]
    fn rpc_keeps_stdin_open_past_agent_end_for_post_run_auto_compaction_until_agent_settled() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        let tmp = tempdir().expect("tempdir");
        let fake_pi = tmp.path().join("pi");
        // Emulates stock `pi` v1.8+ post-run auto-compaction: emits `agent_end` with
        // `willRetry: false`, sleeps briefly (a premature stdin EOF would abort here), then emits
        // `compaction_start` -> `compaction_end` (with `estimatedTokensAfter`) -> `agent_settled`.
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"get_state"'*)
      printf '{"id":"init-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"anth-compact-1","model":{"provider":"anthropic","id":"claude-opus-4-6","contextWindow":1000000}}}\n'
      ;;
    *'"type":"prompt"'*)
      printf '{"id":"turn-prompt","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}\n'
      printf '{"type":"agent_start","sessionId":"anth-compact-1","model":"claude-opus-4-6"}\n'
      printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Finished response."}}\n'
      printf '{"type":"agent_end","willRetry":false,"messages":[{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"Finished response."}]}]}\n'
      sleep 0.15
      printf '{"type":"compaction_start","reason":"threshold"}\n'
      sleep 0.10
      printf '{"type":"compaction_end","reason":"threshold","aborted":false,"willRetry":false,"result":{"summary":"Compacted at 35%%","tokensBefore":360000,"estimatedTokensAfter":25000}}\n'
      printf '{"type":"agent_settled","aborted":false}\n'
      ;;
  esac
done
"#;
        fs::write(&fake_pi, script).expect("write fake pi");
        let mut perms = fs::metadata(&fake_pi).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_pi, perms).expect("chmod");

        let cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::Auto,
            custom_pi_binary: Some(fake_pi.display().to_string()),
            ..AgentHarnessSettings::default()
        };

        let runner = AgentRunner::new(None, Arc::new(|| {}));
        runner
            .send_prompt_with_config(
                AgentBackend::Emu,
                AgentMode::Auto,
                AgentEffort::Medium,
                tmp.path(),
                "trigger post-run compaction".to_string(),
                &cfg,
            )
            .expect("spawn fake pi rpc");

        let deadline = Instant::now() + Duration::from_secs(4);
        while runner.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }

        let snap = runner.snapshot();
        assert_eq!(snap.status, AgentRunStatus::Idle);
        assert_eq!(snap.context_window, Some(1_000_000));
        let comp = snap
            .pi_compaction
            .as_ref()
            .expect("post-run compaction status recorded");
        assert!(!comp.active);
        assert_eq!(comp.tokens_before, Some(360_000));
        assert_eq!(comp.tokens_after, Some(25_000));
        assert_eq!(snap.token_usage.input_tokens, 25_000);
    }

    #[cfg(unix)]
    #[test]
    fn idle_slash_compact_sends_real_rpc_compact_command_and_updates_tokens() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        let tmp = tempdir().expect("tempdir");
        let fake_pi = tmp.path().join("pi");
        // Only succeeds if TermEmu sends a real `{"id":"turn-compact","type":"compact",...}` RPC
        // command (NOT a `prompt` message containing "/compact").
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"type":"compact"'*'"customInstructions":"keep diffs"'*|*'"customInstructions":"keep diffs"'*'"type":"compact"'*)
      printf '{"type":"compaction_start","reason":"manual"}\n'
      printf '{"type":"compaction_end","reason":"manual","aborted":false,"willRetry":false,"result":{"summary":"Manual compact ok","tokensBefore":280000,"estimatedTokensAfter":19000}}\n'
      printf '{"id":"turn-compact","type":"response","command":"compact","success":true,"data":{"summary":"Manual compact ok","tokensBefore":280000,"estimatedTokensAfter":19000}}\n'
      ;;
  esac
done
"#;
        fs::write(&fake_pi, script).expect("write fake pi");
        let mut perms = fs::metadata(&fake_pi).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_pi, perms).expect("chmod");

        let cfg = AgentHarnessSettings {
            protocol_mode: AgentProtocolMode::Auto,
            custom_pi_binary: Some(fake_pi.display().to_string()),
            ..AgentHarnessSettings::default()
        };

        let runner = AgentRunner::new(None, Arc::new(|| {}));
        runner
            .send_prompt_with_config(
                AgentBackend::Emu,
                AgentMode::Auto,
                AgentEffort::Medium,
                tmp.path(),
                "/compact keep diffs".to_string(),
                &cfg,
            )
            .expect("spawn fake pi compact");

        let deadline = Instant::now() + Duration::from_secs(4);
        while runner.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }

        let snap = runner.snapshot();
        assert_eq!(snap.status, AgentRunStatus::Idle);
        assert!(
            snap.items.is_empty(),
            "idle /compact must not append a fake UserPrompt to the transcript"
        );
        let comp = snap
            .pi_compaction
            .as_ref()
            .expect("manual compaction status recorded");
        assert!(!comp.active);
        assert_eq!(comp.summary.as_deref(), Some("Manual compact ok"));
        assert_eq!(comp.tokens_before, Some(280_000));
        assert_eq!(comp.tokens_after, Some(19_000));
        assert_eq!(snap.token_usage.input_tokens, 19_000);
    }

    #[test]
    fn orphaned_running_workers_finalize_cleanly_on_process_exit() {
        let mut workers = vec![AgentSubagentSummary::new(
            "bg-orphan".to_string(),
            "bash".to_string(),
            ToolCallStatus::Running,
        )];
        workers[0].kind = AgentWorkerKind::BackgroundJob;
        workers[0].started_ms = 1_000;
        workers[0].preview = Some("running (pid 42)".to_string());

        finalize_orphaned_running_workers(&mut workers, 6_000, "Stopped by user");
        assert_eq!(workers[0].status, ToolCallStatus::Failed);
        assert_eq!(workers[0].duration_ms, Some(5_000));
        assert_eq!(workers[0].preview.as_deref(), Some("Stopped by user"));
    }

    #[test]
    fn streaming_bg_run_toolcall_start_and_full_lifecycle_never_splits_into_two() {
        let mut state = AgentTranscriptState::default();

        // 1. Streaming `toolcall_start` with empty args and empty id must NOT create a phantom `bg_run` card.
        let streaming_start = r#"{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","contentIndex":0,"partial":{"content":[{"type":"toolCall","id":"","name":"bg_run","arguments":{}}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, streaming_start) {
            apply_stream_event(&mut state, ev);
        }
        assert!(
            state.subagents.is_empty(),
            "streaming empty bg_run toolcall_start should not spawn phantom card"
        );

        // 2. Authoritative `tool_execution_start` creates a single placeholder card with `call_bg_99`.
        let exec_start = r#"{"type":"tool_execution_start","toolCallId":"call_bg_99","toolName":"bg_run","args":{"command":"pytest -q tests/test_core.py"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, exec_start) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "call_bg_99");

        // 3. `emu.worker` arrives with real `bg-99aa11`, `parent_tool_call_id`, and rich metadata.
        let worker_live = r#"{"type":"extension_ui_request","id":"u1","method":"setStatus","statusKey":"emu.worker","statusText":"{\"id\":\"bg-99aa11\",\"parent_tool_call_id\":\"call_bg_99\",\"kind\":\"background_job\",\"role\":\"bash\",\"label\":\"pytest -q tests/test_core.py\",\"prompt\":\"pytest -q tests/test_core.py\",\"status\":\"running\",\"summary\":\"collected 4 items\",\"output\":\"collected 4 items\\ntests/test_core.py .. [ 50%]\",\"output_mode\":\"snapshot\",\"progress_pct\":50,\"metric_headline\":\"Tests (4) 50%\",\"bytes_written\":128,\"pid\":4242,\"log_path\":\"/tmp/emu-bg/bg-99aa11.log\",\"cwd\":\"/tmp/repo\",\"started_ms\":1000}"}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, worker_live) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bg-99aa11");
        assert_eq!(state.resolve_worker_id("call_bg_99"), "bg-99aa11");
        let resolved = state.find_worker("call_bg_99").expect("alias resolves");
        assert_eq!(resolved.pid, Some(4242));
        assert_eq!(resolved.bytes_written, Some(128));
        assert_eq!(
            resolved.log_path.as_deref(),
            Some("/tmp/emu-bg/bg-99aa11.log")
        );
        assert_eq!(resolved.cwd.as_deref(), Some("/tmp/repo"));

        // 4. `bg_run` tool_execution_end must keep exactly 1 running worker and not pollute output_log.
        let exec_end = r#"{"type":"tool_execution_end","toolCallId":"call_bg_99","toolName":"bg_run","isError":false,"result":{"content":[{"type":"text","text":"Started background job bg-99aa11 (pid 4242): pytest -q tests/test_core.py"}]}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, exec_end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].status, ToolCallStatus::Running);
        assert!(!state.subagents[0].output_log.contains("Started background job"));

        // 5. `bg_status` returning snapshot details.jobs[] must not duplicate output_log or cards.
        let bg_status_end = r#"{"type":"tool_execution_end","toolCallId":"call_st_1","toolName":"bg_status","isError":false,"result":{"content":[{"type":"text","text":"- bg-99aa11 [running]: pytest -q tests/test_core.py"}],"details":{"jobs":[{"id":"bg-99aa11","kind":"background_job","role":"bash","label":"pytest -q tests/test_core.py","prompt":"pytest -q tests/test_core.py","status":"running","output":"collected 4 items\ntests/test_core.py .. [ 50%]","output_mode":"snapshot","bytes_written":128,"pid":4242,"log_path":"/tmp/emu-bg/bg-99aa11.log"}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, bg_status_end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(
            state.subagents[0].output_log.matches("collected 4 items").count(),
            1
        );
    }

    #[test]
    fn omp_background_bash_and_wait_deduplicate_preserve_prompt_and_attach_output() {
        let mut state = AgentTranscriptState::default();

        // 1. `bash { background: true }` starts with tool call id `call_bash_7`.
        let start = r#"{"type":"tool_execution_start","toolCallId":"call_bash_7","toolName":"bash","args":{"command":"pytest -v tests/test_api.py","background":true}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, start) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "call_bash_7");

        // 2. `bash` returns `[backgrounded as bash-7, ...]` -> migrates in place to `bash-7`!
        let end = r#"{"type":"tool_execution_end","toolCallId":"call_bash_7","toolName":"bash","isError":false,"result":{"content":"[backgrounded as bash-7, deadline 1260s total]"}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bash-7");
        assert_eq!(state.resolve_worker_id("call_bash_7"), "bash-7");
        assert_eq!(
            state.subagents[0].prompt.as_deref(),
            Some("pytest -v tests/test_api.py")
        );
        assert!(
            state.subagents[0].output_log.is_empty(),
            "launcher boilerplate should not pollute live output_log"
        );

        // 3. `wait` update arrives for `bash-7` without `prompt` or `output` -> stays 1 card & preserves prompt.
        let wait_upd = r#"{"type":"tool_execution_update","toolCallId":"call_wait_1","toolName":"wait","partialResult":{"details":{"op":"wait","jobs":[{"id":"bash-7","type":"bash","status":"running","label":"pytest -v tests/test_api.py","durationMs":3000}]}}}"#;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, wait_upd) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bash-7");
        assert_eq!(
            state.subagents[0].prompt.as_deref(),
            Some("pytest -v tests/test_api.py")
        );

        // 4. `wait` completes with output in `result.content` while `details.jobs[]` lacks `output`
        //    -> attaches `bash-7` output cleanly so clicking the job shows full test results!
        let wait_end = r####"{"type":"tool_execution_end","toolCallId":"call_wait_1","toolName":"wait","isError":false,"result":{"content":"### bash-7 [succeeded]\ncollected 8 items\n8 passed in 6.4s","details":{"op":"wait","jobs":[{"id":"bash-7","type":"bash","status":"completed","label":"pytest -v tests/test_api.py","durationMs":6500}]}}}"####;
        for ev in parse_agent_jsonl_line(AgentBackend::Emu, wait_end) {
            apply_stream_event(&mut state, ev);
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bash-7");
        assert_eq!(state.subagents[0].status, ToolCallStatus::Succeeded);
        assert_eq!(
            state.subagents[0].output_log,
            "collected 8 items\n8 passed in 6.4s"
        );
        assert_eq!(
            state.subagents[0].prompt.as_deref(),
            Some("pytest -v tests/test_api.py")
        );
    }

    #[test]
    fn background_bash_dedup_on_short_command_and_auto_background_inherits_prompt() {
        let mut state = AgentTranscriptState::default();

        // Short command ("make", 4 chars) where `wait` reports `bash-make` before `call_bash_8` renamed.
        let start = r#"{"type":"tool_execution_start","toolCallId":"call_bash_8","toolName":"bash","args":{"command":"make","background":true}}"#;
        let wait_upd = r#"{"type":"tool_execution_update","toolCallId":"call_w2","toolName":"wait","partialResult":{"details":{"op":"wait","jobs":[{"id":"bash-make","type":"bash","status":"running","label":"make","durationMs":1200}]}}}"#;
        for line in [start, wait_upd] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        assert_eq!(state.subagents.len(), 1);
        assert_eq!(state.subagents[0].id, "bash-make");
        assert_eq!(state.subagents[0].prompt.as_deref(), Some("make"));
        assert_eq!(state.resolve_worker_id("call_bash_8"), "bash-make");

        // Auto-backgrounded synchronous bash inherits its command into `prompt` without boilerplate output.
        let sync_start = r#"{"type":"tool_execution_start","toolCallId":"call_bash_9","toolName":"bash","args":{"command":"pytest tests/slow.py"}}"#;
        let sync_end = r#"{"type":"tool_execution_end","toolCallId":"call_bash_9","toolName":"bash","isError":false,"result":{"content":"[backgrounded as bash-slow, deadline 1260s total]"}}"#;
        for line in [sync_start, sync_end] {
            for ev in parse_agent_jsonl_line(AgentBackend::Emu, line) {
                apply_stream_event(&mut state, ev);
            }
        }
        let slow = state
            .find_worker("call_bash_9")
            .expect("call_bash_9 resolves to bash-slow");
        assert_eq!(slow.id, "bash-slow");
        assert_eq!(slow.prompt.as_deref(), Some("pytest tests/slow.py"));
        assert!(slow.output_log.is_empty());
    }

    #[test]
    fn build_pi_or_omp_command_exports_prompts_and_settings_overlay_env_for_both_stock_pi_and_omp()
    {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cfg = AgentHarnessSettings::default();

        // Custom Emu (`load_emu_extensions = true`) exports overlays for both pi and omp binaries.
        for bin_name in ["/usr/local/bin/pi", "/usr/local/bin/omp"] {
            let mut cmd = Command::new(bin_name);
            build_pi_or_omp_command(
                &mut cmd,
                Path::new(bin_name),
                true,
                AgentMode::Auto,
                AgentEffort::Medium,
                tmp.path(),
                None,
                "hello",
                "",
                &[],
                &cfg,
            );
            let envs: std::collections::HashMap<_, _> = cmd
                .get_envs()
                .filter_map(|(k, v)| {
                    Some((
                        k.to_string_lossy().into_owned(),
                        v?.to_string_lossy().into_owned(),
                    ))
                })
                .collect();
            assert!(
                envs.get(TERMEMU_EMU_PROMPTS_FILE_ENV)
                    .is_some_and(|p| p.ends_with("termemu-prompts.json")),
                "{bin_name} must receive TERMEMU_EMU_PROMPTS_FILE when loading Emu harness"
            );
            assert!(
                envs.get(TERMEMU_EMU_SETTINGS_FILE_ENV)
                    .is_some_and(|p| p.ends_with("termemu-emu-settings.json")),
                "{bin_name} must receive TERMEMU_EMU_SETTINGS_FILE when loading Emu harness"
            );
        }

        // Vanilla OMP (`AgentBackend::Omp`, `load_emu_extensions = false`) stays clean without Emu overlays.
        let vanilla_omp = build_agent_command(
            AgentBackend::Omp,
            Path::new("/usr/local/bin/omp"),
            AgentMode::Auto,
            AgentEffort::Medium,
            tmp.path(),
            None,
            "hello",
            &cfg,
        );
        let vanilla_envs: std::collections::HashMap<_, _> = vanilla_omp
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert!(
            !vanilla_envs.contains_key(TERMEMU_EMU_PROMPTS_FILE_ENV),
            "vanilla OMP must not inject TERMEMU_EMU_PROMPTS_FILE"
        );
        assert!(
            !vanilla_envs.contains_key(TERMEMU_EMU_SETTINGS_FILE_ENV),
            "vanilla OMP must not inject TERMEMU_EMU_SETTINGS_FILE"
        );
        let vanilla_args: Vec<String> = vanilla_omp
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            !vanilla_args.iter().any(|a| a.contains("emu-core.ts")),
            "vanilla OMP must not attach bundled Emu extensions"
        );
    }
}
