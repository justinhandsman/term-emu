use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

/// High-level grouping for built-in and external pane extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionCategory {
    Coding,
    Workspace,
    Design,
    Notes,
    #[default]
    Custom,
}

impl ExtensionCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Coding => "Coding",
            Self::Workspace => "Workspace",
            Self::Design => "Design",
            Self::Notes => "Notes",
            Self::Custom => "Extensions",
        }
    }
}

/// First-party pane extensions shipped with `term-emu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinExtension {
    Agent,
    Browser,
    Editor,
    Search,
    Scm,
    Files,
    Diff,
    Worktrees,
    Kanban,
    Inbox,
    Automations,
    Designs,
    Whiteboard,
    ApiClient,
    DbClient,
    Markdown,
}

impl BuiltinExtension {
    pub const ALL: &'static [BuiltinExtension] = &[
        Self::Agent,
        Self::Browser,
        Self::Editor,
        Self::Search,
        Self::Scm,
        Self::Files,
        Self::Diff,
        Self::Worktrees,
        Self::Kanban,
        Self::Inbox,
        Self::Automations,
        Self::Designs,
        Self::Whiteboard,
        Self::ApiClient,
        Self::DbClient,
        Self::Markdown,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Agent => "builtin.agent",
            Self::Browser => "builtin.browser",
            Self::Editor => "builtin.editor",
            Self::Search => "builtin.search",
            Self::Scm => "builtin.scm",
            Self::Files => "builtin.files",
            Self::Diff => "builtin.diff",
            Self::Worktrees => "builtin.worktrees",
            Self::Kanban => "builtin.kanban",
            Self::Inbox => "builtin.inbox",
            Self::Automations => "builtin.automations",
            Self::Designs => "builtin.designs",
            Self::Whiteboard => "builtin.whiteboard",
            Self::ApiClient => "builtin.api-client",
            Self::DbClient => "builtin.db-client",
            Self::Markdown => "builtin.markdown",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Agent => "Coding Agent",
            Self::Browser => "Meridian Browser",
            Self::Editor => "Code Editor",
            Self::Search => "Project Search",
            Self::Scm => "Git",
            Self::Files => "File Explorer",
            Self::Diff => "Git Diff",
            Self::Worktrees => "Git Worktrees",
            Self::Kanban => "Task Kanban",
            Self::Inbox => "Work Inbox",
            Self::Automations => "Automations",
            Self::Designs => "Design Studio",
            Self::Whiteboard => "Whiteboard",
            Self::ApiClient => "API Client",
            Self::DbClient => "DB Client",
            Self::Markdown => "Markdown Docs",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Agent => "Tern-style GUI for omp, Claude Code, Agy, Codex, and Gemini CLI.",
            Self::Browser => "Meridian-inspired native GPUI browser with live Coding Agent control API.",
            Self::Editor => "Multi-tab syntax-highlighted native GPUI code editor with breadcrumbs & wrap.",
            Self::Search => "Fast ripgrep project-wide code search with regex, globs, and jump-to-line.",
            Self::Scm => "Inspect worktrees, review changes, stage files, commit and push.",
            Self::Files => "Browse workspace files, preview code, and jump straight into panes.",
            Self::Diff => "Inspect live unstaged and staged git changes side-by-side.",
            Self::Worktrees => "Create, open, and clean up isolated git worktrees per branch.",
            Self::Kanban => "Track tasks with Jira/Linear sync and 1-click Solve Ticket worktree+agent.",
            Self::Inbox => "Unified work inbox aggregating GitHub pull requests, Linear, and Jira issues.",
            Self::Automations => "Schedule recurring Coding Agent automations and inspect execution runs.",
            Self::Designs => "Responsive HTML artboard canvas across Desktop, Tablet, and Phone.",
            Self::Whiteboard => "Excalidraw-compatible infinite sketchy whiteboard with SVG export & Emu Mermaid compiler.",
            Self::ApiClient => "Arc-inspired GPU-rendered HTTP & GraphQL API client with collections, environments, and cURL sync.",
            Self::DbClient => "DBDelve-inspired native SQLite, Postgres, MySQL, DuckDB, and Redis client with schema browser, live grid, and charts",
            Self::Markdown => "Block-based Markdown notes and specifications with live preview.",
        }
    }

    pub fn category(self) -> ExtensionCategory {
        match self {
            Self::Agent | Self::Browser | Self::Editor | Self::ApiClient | Self::DbClient => {
                ExtensionCategory::Coding
            }
            Self::Search
            | Self::Scm
            | Self::Files
            | Self::Diff
            | Self::Worktrees
            | Self::Kanban
            | Self::Inbox
            | Self::Automations => ExtensionCategory::Workspace,
            Self::Designs | Self::Whiteboard => ExtensionCategory::Design,
            Self::Markdown => ExtensionCategory::Notes,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Agent => "sparkles",
            Self::Browser => "globe",
            Self::Editor => "code",
            Self::Search => "search",
            Self::Scm => "git-commit",
            Self::Files => "folder",
            Self::Diff => "git-branch",
            Self::Worktrees => "git-worktree",
            Self::Kanban => "kanban",
            Self::Inbox => "inbox",
            Self::Automations => "zap",
            Self::Designs => "design",
            Self::Whiteboard => "whiteboard",
            Self::ApiClient => "send",
            Self::DbClient => "database",
            Self::Markdown => "markdown",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Agent => "⌘⇧A",
            Self::Browser => "⌘⇧O",
            Self::Editor => "⌘⇧C",
            Self::Search => "⌘⇧F",
            Self::Scm => "⌘⇧S",
            Self::Files => "⌘⇧E",
            Self::Diff => "⌘⇧G",
            Self::Worktrees => "⌘⇧B",
            Self::Kanban => "⌘⇧T",
            Self::Inbox => "⌘⇧I",
            Self::Automations => "⌘⇧R",
            Self::Designs => "⌘⇧U",
            Self::Whiteboard => "⌘⇧X",
            Self::ApiClient => "⌘⇧H",
            Self::DbClient => "⌘⇧L",
            Self::Markdown => "⌘⇧M",
        }
    }

    pub fn manifest(self) -> ExtensionManifest {
        ExtensionManifest {
            id: self.id().to_string(),
            name: self.name().to_string(),
            description: self.description().to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            author: Some("term-emu".to_string()),
            category: self.category(),
            icon: self.icon().to_string(),
            shortcut: Some(self.shortcut().to_string()),
            kind: ExtensionKind::Builtin(self),
        }
    }
}

/// Execution backend for an extension pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtensionKind {
    Builtin(BuiltinExtension),
    SurfaceProcess {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        manifest_dir: PathBuf,
    },
}

/// Unified metadata for both first-party built-in panes and external TSP plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: Option<String>,
    pub category: ExtensionCategory,
    pub icon: String,
    pub shortcut: Option<String>,
    pub kind: ExtensionKind,
}

impl ExtensionManifest {
    pub fn is_builtin(&self) -> bool {
        matches!(self.kind, ExtensionKind::Builtin(_))
    }

    pub fn builtin(&self) -> Option<BuiltinExtension> {
        match self.kind {
            ExtensionKind::Builtin(b) => Some(b),
            ExtensionKind::SurfaceProcess { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct DiskExtensionManifest {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_ext_version")]
    version: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    category: ExtensionCategory,
    #[serde(default = "default_ext_icon")]
    icon: String,
    #[serde(default)]
    shortcut: Option<String>,
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

fn default_ext_version() -> String {
    "0.1.0".to_string()
}

fn default_ext_icon() -> String {
    "puzzle".to_string()
}

/// Default user directory where external Tern Surface Protocol extensions live:
/// `~/.config/term-emu/extensions`.
pub fn user_extensions_dir() -> PathBuf {
    dirs::home_dir()
        .map(|home| home.join(".config").join("term-emu").join("extensions"))
        .or_else(|| dirs::config_dir().map(|d| d.join("term-emu").join("extensions")))
        .unwrap_or_else(|| PathBuf::from(".term-emu/extensions"))
}

/// Registry holding all built-in extensions plus discovered external TSP extensions.
#[derive(Debug, Clone, Default)]
pub struct ExtensionRegistry {
    extensions: Vec<ExtensionManifest>,
}

impl ExtensionRegistry {
    pub fn discover(project_root: Option<&Path>) -> Self {
        let mut extensions: Vec<ExtensionManifest> = BuiltinExtension::ALL
            .iter()
            .map(|b| b.manifest())
            .collect();

        let mut search_dirs = Vec::new();
        if let Some(root) = project_root {
            search_dirs.push(root.join(".term-emu").join("extensions"));
        }
        let primary_user_dir = user_extensions_dir();
        search_dirs.push(primary_user_dir.clone());
        if let Some(cfg_dir) = dirs::config_dir() {
            let alt = cfg_dir.join("term-emu").join("extensions");
            if alt != primary_user_dir {
                search_dirs.push(alt);
            }
        }

        let mut seen_ids: HashSet<String> = extensions.iter().map(|e| e.id.clone()).collect();
        let mut external = Vec::new();
        for dir in search_dirs {
            for ext in scan_extensions_dir(&dir) {
                if seen_ids.insert(ext.id.clone()) {
                    external.push(ext);
                }
            }
        }
        external.sort_by_key(|a| a.name.to_lowercase());
        extensions.extend(external);

        Self { extensions }
    }

    pub fn all(&self) -> &[ExtensionManifest] {
        &self.extensions
    }

    pub fn builtins(&self) -> impl Iterator<Item = &ExtensionManifest> {
        self.extensions.iter().filter(|e| e.is_builtin())
    }

    pub fn externals(&self) -> impl Iterator<Item = &ExtensionManifest> {
        self.extensions.iter().filter(|e| !e.is_builtin())
    }

    pub fn get(&self, id: &str) -> Option<&ExtensionManifest> {
        self.extensions.iter().find(|e| e.id == id)
    }

    pub fn enabled_manifests<'a>(
        &'a self,
        disabled_ids: &'a [String],
    ) -> Vec<&'a ExtensionManifest> {
        self.extensions
            .iter()
            .filter(|ext| !disabled_ids.iter().any(|d| d == &ext.id))
            .collect()
    }
}

fn scan_extensions_dir(dir: &Path) -> Vec<ExtensionManifest> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("extension.json");
        let Ok(raw) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<DiskExtensionManifest>(&raw) else {
            continue;
        };
        if parsed.id.trim().is_empty() || parsed.command.trim().is_empty() {
            continue;
        }
        found.push(ExtensionManifest {
            id: parsed.id.trim().to_string(),
            name: if parsed.name.trim().is_empty() {
                parsed.id.trim().to_string()
            } else {
                parsed.name.trim().to_string()
            },
            description: parsed.description,
            version: parsed.version,
            author: parsed.author,
            category: parsed.category,
            icon: parsed.icon,
            shortcut: parsed.shortcut,
            kind: ExtensionKind::SurfaceProcess {
                command: parsed.command,
                args: parsed.args,
                manifest_dir: path,
            },
        });
    }
    found
}

// ============================================================================
// Tern Surface Protocol (TSP) — Declarative JSONL UI Protocol
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceTone {
    #[default]
    Neutral,
    Accent,
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceTextSize {
    Xs,
    Sm,
    #[default]
    Md,
    Lg,
    Xl,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceButtonSpec {
    pub label: String,
    pub action_id: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub tone: SurfaceTone,
    #[serde(default)]
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceStatItem {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub tone: SurfaceTone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceKvItem {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub tone: SurfaceTone,
}

/// Declarative UI nodes rendered natively by GPUI inside a Surface extension pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SurfaceNode {
    Column {
        #[serde(default)]
        gap: Option<f32>,
        #[serde(default)]
        children: Vec<SurfaceNode>,
    },
    Row {
        #[serde(default)]
        gap: Option<f32>,
        #[serde(default)]
        wrap: bool,
        #[serde(default)]
        children: Vec<SurfaceNode>,
    },
    Card {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        subtitle: Option<String>,
        #[serde(default)]
        tone: SurfaceTone,
        #[serde(default)]
        children: Vec<SurfaceNode>,
    },
    Section {
        title: String,
        #[serde(default)]
        children: Vec<SurfaceNode>,
    },
    Text {
        text: String,
        #[serde(default)]
        size: SurfaceTextSize,
        #[serde(default)]
        muted: bool,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        mono: bool,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: SurfaceTone,
    },
    Button {
        label: String,
        action_id: String,
        #[serde(default)]
        payload: serde_json::Value,
        #[serde(default)]
        tone: SurfaceTone,
        #[serde(default)]
        primary: bool,
    },
    StatStrip {
        #[serde(default)]
        items: Vec<SurfaceStatItem>,
    },
    KeyValue {
        #[serde(default)]
        items: Vec<SurfaceKvItem>,
    },
    Table {
        #[serde(default)]
        columns: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
    },
    Code {
        #[serde(default)]
        language: Option<String>,
        code: String,
    },
    Markdown {
        text: String,
    },
    Progress {
        #[serde(default)]
        label: Option<String>,
        value: f32,
        #[serde(default)]
        tone: SurfaceTone,
    },
    Divider,
    Empty {
        title: String,
        #[serde(default)]
        detail: Option<String>,
    },
}

/// Complete declarative frame emitted by an external TSP extension.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SurfaceFrame {
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub status_tone: SurfaceTone,
    #[serde(default)]
    pub actions: Vec<SurfaceButtonSpec>,
    #[serde(default)]
    pub body: Vec<SurfaceNode>,
}

/// Message sent from an external extension process (`stdout`) to `term-emu`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SurfaceInboundMessage {
    Render(SurfaceFrame),
    Notice {
        #[serde(default)]
        tone: SurfaceTone,
        text: String,
    },
    Error {
        message: String,
    },
}

/// Event sent from `term-emu` (`stdin`) to an external extension process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SurfaceOutboundEvent {
    Init {
        cwd: String,
        extension_id: String,
    },
    Action {
        action_id: String,
        #[serde(default)]
        payload: serde_json::Value,
    },
    Refresh,
}

/// Parses one JSONL line from an extension's `stdout`.
pub fn parse_surface_jsonl_line(line: &str) -> Result<SurfaceInboundMessage> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("empty surface line"));
    }
    serde_json::from_str::<SurfaceInboundMessage>(trimmed)
        .context("failed to parse Tern Surface Protocol JSONL message")
}

/// Maximum number of diagnostic log lines retained per running surface extension.
pub const MAX_SURFACE_LOG_LINES: usize = 120;

const MAX_SURFACE_LOG_LINE_CHARS: usize = 500;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceNotice {
    #[serde(default)]
    pub tone: SurfaceTone,
    pub text: String,
}

/// Typed lifecycle state for a Tern Surface Protocol subprocess.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceProcessStatus {
    #[default]
    Stopped,
    Running,
    Crashed {
        #[serde(default)]
        exit_code: Option<i32>,
    },
}

impl SurfaceProcessStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Stopped => "Stopped".to_string(),
            Self::Running => "Running".to_string(),
            Self::Crashed {
                exit_code: Some(code),
            } => format!("Crashed (exit code {code})"),
            Self::Crashed { exit_code: None } => "Crashed (terminated by signal)".to_string(),
        }
    }

    pub fn is_crashed(&self) -> bool {
        matches!(self, Self::Crashed { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurfaceSnapshot {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub process_status: SurfaceProcessStatus,
    #[serde(default)]
    pub frame: Option<SurfaceFrame>,
    #[serde(default)]
    pub notices: Vec<SurfaceNotice>,
    #[serde(default)]
    pub recent_logs: Vec<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub revision: u64,
}

impl Default for SurfaceSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            status: "Stopped".to_string(),
            process_status: SurfaceProcessStatus::Stopped,
            frame: None,
            notices: Vec::new(),
            recent_logs: Vec::new(),
            last_error: None,
            revision: 0,
        }
    }
}

impl SurfaceSnapshot {
    pub fn is_crashed(&self) -> bool {
        self.process_status.is_crashed()
    }

    fn append_log_raw(&mut self, entry: String) {
        let sanitized = truncate_chars(&entry, MAX_SURFACE_LOG_LINE_CHARS);
        self.recent_logs.push(sanitized);
        if self.recent_logs.len() > MAX_SURFACE_LOG_LINES {
            let drop_n = self.recent_logs.len() - MAX_SURFACE_LOG_LINES;
            self.recent_logs.drain(0..drop_n);
        }
    }

    /// Appends a diagnostic log line (bounded to [`MAX_SURFACE_LOG_LINES`]) and bumps `revision`.
    pub fn push_log(&mut self, entry: impl Into<String>) {
        self.append_log_raw(entry.into());
        self.revision = self.revision.saturating_add(1);
    }

    /// Clears captured logs and bumps `revision` if anything was cleared.
    pub fn clear_logs(&mut self) {
        if !self.recent_logs.is_empty() {
            self.recent_logs.clear();
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Applies one `stdout` line from an extension process, logging parse warnings and bumping `revision`.
    pub fn apply_stdout_line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        match parse_surface_jsonl_line(trimmed) {
            Ok(SurfaceInboundMessage::Render(frame)) => {
                self.frame = Some(frame);
                self.last_error = None;
                self.revision = self.revision.saturating_add(1);
            }
            Ok(SurfaceInboundMessage::Notice { tone, text }) => {
                self.notices.push(SurfaceNotice { tone, text });
                if self.notices.len() > 6 {
                    let drop_n = self.notices.len() - 6;
                    self.notices.drain(0..drop_n);
                }
                self.revision = self.revision.saturating_add(1);
            }
            Ok(SurfaceInboundMessage::Error { message }) => {
                self.append_log_raw(format!("[error] {message}"));
                self.last_error = Some(message);
                self.revision = self.revision.saturating_add(1);
            }
            Err(err) => {
                let preview = truncate_chars(trimmed, 180);
                self.append_log_raw(format!("[warn] invalid JSONL ({err}): {preview}"));
                self.revision = self.revision.saturating_add(1);
            }
        }
    }

    /// Captures one `stderr` diagnostic line into `recent_logs` and bumps `revision`.
    pub fn apply_stderr_line(&mut self, line: &str) {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return;
        }
        self.append_log_raw(format!("[stderr] {trimmed}"));
        self.revision = self.revision.saturating_add(1);
    }

    /// Transitions lifecycle state when the subprocess exits, preserving the last rendered `frame`.
    pub fn mark_exited(&mut self, exit_code: Option<i32>, expected_stop: bool) {
        self.running = false;
        if expected_stop || exit_code == Some(0) {
            self.process_status = SurfaceProcessStatus::Stopped;
            self.status = "Stopped".to_string();
        } else {
            let status_enum = SurfaceProcessStatus::Crashed { exit_code };
            let status_label = status_enum.label();
            self.process_status = status_enum;
            self.status = status_label.clone();

            let latest_stderr = self
                .recent_logs
                .iter()
                .rev()
                .find_map(|entry| entry.strip_prefix("[stderr] "))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let error_summary = match latest_stderr {
                Some(detail) => format!("{status_label}: {detail}"),
                None => status_label.clone(),
            };
            self.last_error = Some(error_summary);
            self.append_log_raw(format!("[warn] process exited: {status_label}"));
        }
        self.revision = self.revision.saturating_add(1);
    }

    /// Marks a spawn failure while preserving any previously rendered `frame`.
    pub fn mark_spawn_failed(&mut self, error: impl Into<String>) {
        let message = error.into();
        self.running = false;
        self.process_status = SurfaceProcessStatus::Crashed { exit_code: None };
        self.status = "Crashed (spawn failed)".to_string();
        self.append_log_raw(format!("[stderr] {message}"));
        self.last_error = Some(message);
        self.revision = self.revision.saturating_add(1);
    }
}

/// Live subprocess host for a Tern Surface Protocol external extension.
pub struct SurfaceRunner {
    state: Arc<Mutex<SurfaceSnapshot>>,
    revision: Arc<AtomicU64>,
    stopped_intentionally: Arc<AtomicBool>,
    outbound_tx: Sender<SurfaceOutboundEvent>,
    child: Arc<Mutex<Option<Child>>>,
}

impl SurfaceRunner {
    pub fn spawn(manifest: &ExtensionManifest, cwd: &Path) -> Result<Self> {
        let ExtensionKind::SurfaceProcess {
            command,
            args,
            manifest_dir,
        } = &manifest.kind
        else {
            return Err(anyhow!(
                "extension '{}' is built-in and cannot be spawned as a surface process",
                manifest.id
            ));
        };

        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(manifest_dir)
            .env("TERM_EMU_CWD", cwd)
            .env("TERM_EMU_EXTENSION_ID", &manifest.id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "failed to launch surface extension '{}' ({})",
                manifest.name, command
            )
        })?;

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let state = Arc::new(Mutex::new(SurfaceSnapshot {
            running: true,
            status: "Running".to_string(),
            process_status: SurfaceProcessStatus::Running,
            frame: None,
            notices: Vec::new(),
            recent_logs: Vec::new(),
            last_error: None,
            revision: 1,
        }));
        let revision = Arc::new(AtomicU64::new(1));
        let stopped_intentionally = Arc::new(AtomicBool::new(false));
        let child_handle = Arc::new(Mutex::new(Some(child)));
        let (outbound_tx, outbound_rx) = mpsc::channel::<SurfaceOutboundEvent>();

        // Seed initial handshake event immediately.
        let _ = outbound_tx.send(SurfaceOutboundEvent::Init {
            cwd: cwd.display().to_string(),
            extension_id: manifest.id.clone(),
        });

        // Stdin writer thread.
        if let Some(mut stdin_pipe) = stdin {
            thread::spawn(move || {
                while let Ok(event) = outbound_rx.recv() {
                    if let Ok(mut encoded) = serde_json::to_string(&event) {
                        encoded.push('\n');
                        if stdin_pipe.write_all(encoded.as_bytes()).is_err()
                            || stdin_pipe.flush().is_err()
                        {
                            break;
                        }
                    }
                }
            });
        }

        // Stderr capture thread — always drains stderr into bounded `recent_logs`.
        let stderr_join = stderr.map(|stderr_pipe| {
            let state_clone = Arc::clone(&state);
            let rev_clone = Arc::clone(&revision);
            thread::spawn(move || {
                let reader = BufReader::new(stderr_pipe);
                for line in reader.lines().map_while(Result::ok) {
                    let mut guard = state_clone.lock();
                    let prev_rev = guard.revision;
                    guard.apply_stderr_line(&line);
                    if guard.revision != prev_rev {
                        rev_clone.store(guard.revision, Ordering::Release);
                    }
                }
            })
        });

        // Stdout JSONL frame reader & exit status watcher thread.
        if let Some(stdout_pipe) = stdout {
            let state_clone = Arc::clone(&state);
            let rev_clone = Arc::clone(&revision);
            let child_clone = Arc::clone(&child_handle);
            let stopped_clone = Arc::clone(&stopped_intentionally);
            thread::spawn(move || {
                let reader = BufReader::new(stdout_pipe);
                for line in reader.lines().map_while(Result::ok) {
                    let mut guard = state_clone.lock();
                    let prev_rev = guard.revision;
                    guard.apply_stdout_line(&line);
                    if guard.revision != prev_rev {
                        rev_clone.store(guard.revision, Ordering::Release);
                    }
                }

                // Wait for stderr thread to finish flushing any final crash diagnostics.
                if let Some(handle) = stderr_join {
                    let _ = handle.join();
                }

                if stopped_clone.load(Ordering::Acquire) {
                    return;
                }

                // Reap exit status without holding the child lock across sleeps so `stop()` stays responsive.
                let mut exit_code: Option<i32> = None;
                let mut exited = false;
                for _ in 0..25 {
                    let polled = {
                        let mut guard = child_clone.lock();
                        if let Some(child) = guard.as_mut() {
                            match child.try_wait() {
                                Ok(Some(status)) => {
                                    let _ = guard.take();
                                    Some(Some(status.code()))
                                }
                                Ok(None) => Some(None),
                                Err(_) => {
                                    let _ = guard.take();
                                    Some(Some(None))
                                }
                            }
                        } else {
                            None
                        }
                    };
                    match polled {
                        None => {
                            // Child already taken by `stop()`.
                            return;
                        }
                        Some(Some(code)) => {
                            exit_code = code;
                            exited = true;
                            break;
                        }
                        Some(None) => {
                            if stopped_clone.load(Ordering::Acquire) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(12));
                        }
                    }
                }

                let expected_stop = stopped_clone.load(Ordering::Acquire) || !exited;
                let mut guard = state_clone.lock();
                guard.mark_exited(exit_code, expected_stop);
                rev_clone.store(guard.revision, Ordering::Release);
            });
        }

        Ok(Self {
            state,
            revision,
            stopped_intentionally,
            outbound_tx,
            child: child_handle,
        })
    }

    /// Lightweight lock-free monotonic revision counter for cheap UI polling.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> SurfaceSnapshot {
        self.state.lock().clone()
    }

    pub fn clear_logs(&self) {
        let mut guard = self.state.lock();
        let prev = guard.revision;
        guard.clear_logs();
        if guard.revision != prev {
            self.revision.store(guard.revision, Ordering::Release);
        }
    }

    pub fn send_action(&self, action_id: impl Into<String>, payload: serde_json::Value) {
        let _ = self.outbound_tx.send(SurfaceOutboundEvent::Action {
            action_id: action_id.into(),
            payload,
        });
    }

    pub fn refresh(&self) {
        let _ = self.outbound_tx.send(SurfaceOutboundEvent::Refresh);
    }

    pub fn stop(&self) {
        self.stopped_intentionally.store(true, Ordering::Release);
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut guard = self.state.lock();
        guard.running = false;
        guard.process_status = SurfaceProcessStatus::Stopped;
        guard.status = "Stopped".to_string();
        guard.revision = guard.revision.saturating_add(1);
        self.revision.store(guard.revision, Ordering::Release);
    }
}

impl Drop for SurfaceRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Scaffolds a ready-to-run sample Tern Surface Protocol extension in
/// `~/.config/term-emu/extensions/workspace-pulse/` so users can try external
/// declarative plugins immediately and edit them as templates.
pub fn scaffold_sample_extension() -> Result<PathBuf> {
    let ext_dir = user_extensions_dir().join("workspace-pulse");
    fs::create_dir_all(&ext_dir)
        .with_context(|| format!("failed to create {}", ext_dir.display()))?;

    let manifest_json = r#"{
  "id": "workspace-pulse",
  "name": "Workspace Pulse",
  "description": "Live repository telemetry built with the Tern Surface Protocol (JSONL).",
  "version": "1.0.0",
  "author": "term-emu",
  "category": "custom",
  "icon": "puzzle",
  "command": "python3",
  "args": ["main.py"]
}
"#;
    fs::write(ext_dir.join("extension.json"), manifest_json)
        .context("failed to write sample extension.json")?;

    let script = r#"#!/usr/bin/env python3
import json
import os
import subprocess
import sys
import time


def run_git(cwd, *args):
    try:
        out = subprocess.check_output(
            ["git", *args],
            cwd=cwd,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=2,
        )
        return out.strip()
    except Exception:
        return ""


def collect_frame(cwd, pings, last_note):
    branch = run_git(cwd, "rev-parse", "--abbrev-ref", "HEAD") or "detached"
    status_raw = run_git(cwd, "status", "--short")
    changed_lines = [line for line in status_raw.splitlines() if line.strip()]
    recent = run_git(cwd, "log", "-n", "5", "--pretty=format:%h|%s|%ar")
    commits = [row.split("|", 2) for row in recent.splitlines() if "|" in row]

    top_files = 0
    try:
        top_files = len(os.listdir(cwd))
    except Exception:
        pass

    rows = []
    for item in changed_lines[:10]:
        code = item[:2].strip() or "M"
        path = item[3:].strip() if len(item) > 3 else item
        rows.append([code, path])

    commit_rows = [[c[0], c[1], c[2] if len(c) > 2 else ""] for c in commits]

    return {
        "type": "render",
        "title": "Workspace Pulse",
        "subtitle": cwd,
        "status": f"{len(changed_lines)} modified" if changed_lines else "Clean tree",
        "status_tone": "warning" if changed_lines else "success",
        "actions": [
            {"label": "Refresh", "action_id": "refresh", "tone": "accent", "primary": True},
            {"label": f"Ping ({pings})", "action_id": "ping", "tone": "info", "primary": False},
        ],
        "body": [
            {
                "type": "stat_strip",
                "items": [
                    {"label": "Branch", "value": branch, "tone": "accent"},
                    {
                        "label": "Dirty Files",
                        "value": str(len(changed_lines)),
                        "tone": "warning" if changed_lines else "success",
                    },
                    {"label": "Top Entries", "value": str(top_files), "tone": "info"},
                    {"label": "Pings", "value": str(pings), "tone": "neutral"},
                ],
            },
            {
                "type": "card",
                "title": "Working Tree Changes",
                "subtitle": last_note,
                "tone": "neutral",
                "children": [
                    {
                        "type": "table",
                        "columns": ["Status", "Path"],
                        "rows": rows,
                    }
                    if rows
                    else {
                        "type": "empty",
                        "title": "Working tree is clean",
                        "detail": "Modify files in this space and click Refresh to inspect them.",
                    }
                ],
            },
            {
                "type": "card",
                "title": "Recent Commits",
                "tone": "neutral",
                "children": [
                    {
                        "type": "table",
                        "columns": ["Hash", "Subject", "When"],
                        "rows": commit_rows,
                    }
                    if commit_rows
                    else {
                        "type": "empty",
                        "title": "No git history found",
                        "detail": "Open a git repository to see recent commits here.",
                    }
                ],
            },
        ],
    }


def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def main():
    cwd = os.environ.get("TERM_EMU_CWD", os.getcwd())
    pings = 0
    last_note = f"Updated at {time.strftime('%H:%M:%S')}"
    emit(collect_frame(cwd, pings, last_note))

    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            event = json.loads(raw)
        except Exception:
            continue
        kind = event.get("type")
        if kind == "init":
            cwd = event.get("cwd") or cwd
            last_note = f"Connected at {time.strftime('%H:%M:%S')}"
            emit(collect_frame(cwd, pings, last_note))
        elif kind == "refresh":
            last_note = f"Refreshed at {time.strftime('%H:%M:%S')}"
            emit(collect_frame(cwd, pings, last_note))
        elif kind == "action":
            action_id = event.get("action_id")
            if action_id == "ping":
                pings += 1
                last_note = f"Ping #{pings} acknowledged at {time.strftime('%H:%M:%S')}"
                emit({"type": "notice", "tone": "success", "text": f"Pong #{pings} from workspace-pulse!"})
            else:
                last_note = f"Refreshed at {time.strftime('%H:%M:%S')}"
            emit(collect_frame(cwd, pings, last_note))


if __name__ == "__main__":
    main()
"#;
    fs::write(ext_dir.join("main.py"), script).context("failed to write sample main.py")?;

    Ok(ext_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn snapshot_revision_increments_and_logs_bounded_to_120() {
        let mut snap = SurfaceSnapshot::default();
        assert_eq!(snap.revision, 0);
        assert_eq!(snap.status, "Stopped");

        // Valid render increments revision.
        snap.apply_stdout_line(r#"{"type":"render","title":"Telemetry","body":[]}"#);
        assert_eq!(snap.revision, 1);
        assert_eq!(
            snap.frame.as_ref().map(|f| f.title.as_str()),
            Some("Telemetry")
        );

        // Blank lines do not increment revision.
        snap.apply_stdout_line("   ");
        snap.apply_stderr_line("");
        assert_eq!(snap.revision, 1);

        // Push 150 stderr lines; ring must stay bounded to 120 newest lines and bump revision each time.
        for i in 0..150 {
            snap.apply_stderr_line(&format!("stderr line {i}"));
        }
        assert_eq!(snap.revision, 151);
        assert_eq!(snap.recent_logs.len(), MAX_SURFACE_LOG_LINES);
        assert_eq!(
            snap.recent_logs.first().map(String::as_str),
            Some("[stderr] stderr line 30")
        );
        assert_eq!(
            snap.recent_logs.last().map(String::as_str),
            Some("[stderr] stderr line 149")
        );

        // Clearing logs bumps revision once; clearing again is a no-op.
        snap.clear_logs();
        assert!(snap.recent_logs.is_empty());
        assert_eq!(snap.revision, 152);
        snap.clear_logs();
        assert_eq!(snap.revision, 152);
    }

    #[test]
    fn parse_warning_and_crash_preserve_last_frame() {
        let mut snap = SurfaceSnapshot {
            running: true,
            status: "Running".to_string(),
            process_status: SurfaceProcessStatus::Running,
            revision: 1,
            ..SurfaceSnapshot::default()
        };

        snap.apply_stdout_line(r#"{"type":"render","title":"Live Pulse","body":[]}"#);
        let rev_after_render = snap.revision;
        assert!(snap.frame.is_some());

        // Malformed JSONL with multi-byte UTF-8 logs a parse warning without losing the frame.
        snap.apply_stdout_line("not valid json 🦀 — diagnostic output");
        assert_eq!(snap.revision, rev_after_render + 1);
        assert!(
            snap.recent_logs
                .iter()
                .any(|l| l.starts_with("[warn]") && l.contains("not valid json"))
        );
        assert_eq!(
            snap.frame.as_ref().map(|f| f.title.as_str()),
            Some("Live Pulse")
        );

        // Stderr + non-zero exit transitions to crashed state while preserving last frame.
        snap.apply_stderr_line("KeyError: 'metrics'");
        snap.mark_exited(Some(2), false);

        assert!(!snap.running);
        assert!(snap.is_crashed());
        assert_eq!(snap.status, "Crashed (exit code 2)");
        assert_eq!(
            snap.frame.as_ref().map(|f| f.title.as_str()),
            Some("Live Pulse")
        );
        let err = snap.last_error.as_deref().unwrap_or("");
        assert!(err.contains("Crashed (exit code 2)"));
        assert!(err.contains("KeyError: 'metrics'"));
    }

    #[test]
    fn surface_runner_live_process_revision_logs_and_crash_preserves_frame() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let manifest = ExtensionManifest {
            id: "test.crash-surface".to_string(),
            name: "Crash Surface".to_string(),
            description: "Test surface process".to_string(),
            version: "0.1.0".to_string(),
            author: None,
            category: ExtensionCategory::Custom,
            icon: "puzzle".to_string(),
            shortcut: None,
            kind: ExtensionKind::SurfaceProcess {
                command: "/bin/sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    r#"printf '%s\n' '{"type":"render","title":"Preserved Frame","body":[]}'
printf '%s\n' 'stray non-json line'
printf '%s\n' 'fatal boom on stderr' >&2
exit 3"#
                        .to_string(),
                ],
                manifest_dir: tmp.path().to_path_buf(),
            },
        };

        let runner = SurfaceRunner::spawn(&manifest, tmp.path()).expect("spawn surface");
        let initial_rev = runner.revision();
        assert!(initial_rev >= 1);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut final_snap = runner.snapshot();
        while final_snap.running && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
            final_snap = runner.snapshot();
        }

        assert!(!final_snap.running, "process should have exited");
        assert!(runner.revision() > initial_rev);
        assert_eq!(runner.revision(), final_snap.revision);
        assert_eq!(final_snap.status, "Crashed (exit code 3)");
        assert!(final_snap.is_crashed());
        assert_eq!(
            final_snap.frame.as_ref().map(|f| f.title.as_str()),
            Some("Preserved Frame")
        );
        assert!(
            final_snap
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("exit code 3") && e.contains("fatal boom on stderr"))
        );
        assert!(
            final_snap
                .recent_logs
                .iter()
                .any(|l| l.starts_with("[stderr]") && l.contains("fatal boom on stderr"))
        );
        assert!(
            final_snap
                .recent_logs
                .iter()
                .any(|l| l.starts_with("[warn]") && l.contains("stray non-json line"))
        );

        let rev_before_clear = runner.revision();
        runner.clear_logs();
        assert!(runner.snapshot().recent_logs.is_empty());
        assert_eq!(runner.revision(), rev_before_clear + 1);
    }
}
