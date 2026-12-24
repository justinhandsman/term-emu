use crate::PaneId;
use crate::browser::BrowserBookmark;
use crate::designs::DesignViewport;
use crate::inbox::{InboxItem, InboxSource};
use crate::kanban::{KanbanTask, TaskColumn, TaskPriority};
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;
use uuid::Uuid;

/// Environment variable pointing to the running TermEmu loopback bridge URL (e.g., `http://127.0.0.1:<port>`).
pub const TERMEMU_BRIDGE_URL: &str = "TERMEMU_BRIDGE_URL";

/// Environment variable containing the per-launch ephemeral UUIDv4 bearer token for `TermEmuAppBridge`.
pub const TERMEMU_BRIDGE_TOKEN: &str = "TERMEMU_BRIDGE_TOKEN";

/// Environment variable containing the absolute path to the running `term-emu` executable.
pub const TERMEMU_CLI_PATH: &str = "TERMEMU_CLI_PATH";

/// Maximum request body accepted by the local app bridge HTTP server (4 MiB).
pub const MAX_APP_BRIDGE_BODY_BYTES: usize = 4 * 1024 * 1024;

const DESIGN_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const DESIGN_CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(20);
// A base64 PNG can exceed the 4 MiB request limit even at the desktop viewport.
const MAX_DESIGN_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const TERMEMU_AGENT_PANE_ID: &str = "TERMEMU_AGENT_PANE_ID";

type DesignResponses = Mutex<HashMap<String, Sender<(u16, Value)>>>;

/// Built-in agent skill automatically installed into Emu/OMP, Pi, Claude Code, Codex, and Gemini CLI
/// skill directories so every agent running inside TermEmu knows how to inspect and control all surfaces.
pub const TERMEMU_SKILL_MARKDOWN: &str = r###"---
name: termemu-app
description: Control and inspect every surface in the running TermEmu workbench (Kanban, Inbox, Notifications, FigCraft Design Studio, Whiteboard, Notes, Browser/Bookmarks, Code Editor, Git Diff, Terminals) via "$TERMEMU_CLI_PATH" ctl ...
---

# TermEmu App Control (`termemu-app`)

When running inside TermEmu, the environment already defines:
- `$TERMEMU_CLI_PATH` — absolute path to the `term-emu` CLI binary
- `$TERMEMU_BRIDGE_URL` — local loopback control bridge (`http://127.0.0.1:<port>`)
- `$TERMEMU_BRIDGE_TOKEN` — ephemeral per-launch bearer token

Always invoke `"$TERMEMU_CLI_PATH" ctl ...` (returns JSON on stdout, exits 0 on success).

## Commands

- Inspect full workspace state (spaces, panes, tasks, inbox, notes, designs, whiteboards, bookmarks):
  `"$TERMEMU_CLI_PATH" ctl state`
- Switch active view (`terminal|agent|kanban|inbox|design|browser|editor|diff|notes|whiteboard|api|db|search|scm|worktrees|automations|settings`):
  `"$TERMEMU_CLI_PATH" ctl navigate kanban`
- List Kanban tasks (with optional filters):
  `"$TERMEMU_CLI_PATH" ctl kanban list [--column todo|in_progress|review|done] [--assignee "Name"] [--search "query"]`
- Create a Kanban task:
  `"$TERMEMU_CLI_PATH" ctl kanban create --title "Fix login" [--desc "..."] [--column todo] [--priority high] [--assignee "Name"]`
- Update a Kanban task (match by full UUID, UUID prefix, or external key like `AIR-1310`):
  `"$TERMEMU_CLI_PATH" ctl kanban update AIR-1310 [--column in_progress] [--priority urgent] [--title "..."] [--assignee "..."]`
- Trigger Linear/Jira Kanban sync:
  `"$TERMEMU_CLI_PATH" ctl kanban sync`
- Inspect Everything Inbox (agents, tasks, todos, notifications, PRs):
  `"$TERMEMU_CLI_PATH" ctl inbox [--source agent|task|todo|notification|pr]`
- Send a live workspace notification into Everything Inbox:
  `"$TERMEMU_CLI_PATH" ctl notify --title "Build Ready" [--body "All tests passed"] [--error]`
- Open a file in Code Editor (optional 1-based line):
  `"$TERMEMU_CLI_PATH" ctl editor open src/main.rs [--line 42]`
- Open Git Diff inspector:
  `"$TERMEMU_CLI_PATH" ctl diff`
- Open & automate URLs in the built-in **Meridian Browser** (ALWAYS prefer Meridian Browser over external browsers like `ego-browser`, Playwright, or Chrome unless the user explicitly asks for an external browser):
  - In Emu, use the dedicated `browser` tool (`goto`, `snapshot`, `screenshot`, `click`, `fill`, `press`, `select_option`, `scroll`, `evaluate`, `console`, `wait_for_selector`, `tabs`, `batch`).
  - From any shell/CLI, open a URL via `"$TERMEMU_CLI_PATH" ctl browser open http://localhost:3000` (or drive `$TERM_EMU_BROWSER_URL` directly).
- List or add Browser bookmarks:
  `"$TERMEMU_CLI_PATH" ctl browser bookmarks`
  `"$TERMEMU_CLI_PATH" ctl browser bookmark --title "Local App" --url http://localhost:3000 [--folder "Dev"]`
- Run a command in the active or a new Terminal tab:
  `"$TERMEMU_CLI_PATH" ctl terminal run "cargo test" [--new-tab]`
- Work with FigCraft Design Studio HTML artboards:
  `"$TERMEMU_CLI_PATH" ctl design list [--space-id <space-id>]`
  `"$TERMEMU_CLI_PATH" ctl design create --title "Pricing" [--space-id <space-id>] [--design "Marketing" | --design-id <design-id>] [--viewport desktop|tablet|mobile] (--html "<h1>Hi</h1>" | --html-file mockup.html)`
  `"$TERMEMU_CLI_PATH" ctl design inspect --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id>`
  `"$TERMEMU_CLI_PATH" ctl design update --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id> --revision <revision> --html-file mockup.html`
  `"$TERMEMU_CLI_PATH" ctl design capture --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id> --revision <revision> [--viewport desktop|tablet|mobile]`
  Keep the `space_id` and IDs returned by list or create. Inspect before updating and use its revision; if the revision changed, inspect again before making another edit. Capture returns a PNG as `png_base64` with its width and height. Its optional viewport does not change the artboard.
- List Whiteboards or compile a Mermaid diagram onto a Whiteboard:
  `"$TERMEMU_CLI_PATH" ctl whiteboard list`
  `"$TERMEMU_CLI_PATH" ctl whiteboard mermaid "flowchart LR; A[Client]-->B[API]" [--board "Architecture"]`
  `"$TERMEMU_CLI_PATH" ctl whiteboard mermaid --file diagram.mmd [--board "Architecture"]`
- List or write workspace Markdown notes (`.term-emu/notes/`):
  `"$TERMEMU_CLI_PATH" ctl notes list`
  `"$TERMEMU_CLI_PATH" ctl notes write --title "Release Plan" (--content "## Steps..." | --file plan.md) [--open]`
"###;

/// Compact summary of a TermEmu Space exposed over `TermEmuAppBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeSpaceSummary {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub tab_count: usize,
    pub task_count: usize,
}

/// Compact summary of an open pane in the active Space exposed over `TermEmuAppBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgePaneSummary {
    pub pane_id: String,
    pub kind: String,
    pub title: String,
    pub cwd: String,
}

/// Compact summary of a workspace Design Studio document and its artboards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeDesignSummary {
    pub id: String,
    pub title: String,
    /// `(artboard_id, artboard_title, viewport)` tuples.
    pub artboards: Vec<(String, String, DesignViewport)>,
}

/// Live semantic snapshot of the entire TermEmu workbench updated by `WorkspaceView`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppBridgeStateSnapshot {
    pub active_space_id: String,
    pub active_space_name: String,
    pub cwd: String,
    pub git_branch: Option<String>,
    pub active_primary_view: Option<String>,
    pub spaces: Vec<BridgeSpaceSummary>,
    pub open_panes: Vec<BridgePaneSummary>,
    pub tasks: Vec<KanbanTask>,
    pub inbox_items: Vec<InboxItem>,
    pub browser_bridge_url: Option<String>,
    pub notes: Vec<String>,
    pub designs: Vec<BridgeDesignSummary>,
    pub whiteboards: Vec<String>,
    pub bookmarks: Vec<BrowserBookmark>,
}

/// Actionable command queued by an external agent / `term-emu ctl` into `WorkspaceView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppBridgeCommand {
    Navigate {
        target: String,
    },
    KanbanCreate {
        title: String,
        description: String,
        column: TaskColumn,
        priority: TaskPriority,
        assignee: Option<String>,
        labels: Vec<String>,
    },
    KanbanUpdate {
        task_id: String,
        column: Option<TaskColumn>,
        priority: Option<TaskPriority>,
        title: Option<String>,
        description: Option<String>,
        assignee: Option<String>,
    },
    KanbanSync,
    Notify {
        title: String,
        body: String,
        is_error: bool,
    },
    EditorOpen {
        path: PathBuf,
        line: Option<usize>,
    },
    DiffOpen,
    BrowserNavigate {
        url: String,
        pane_id: Option<PaneId>,
    },
    BrowserBookmarkAdd {
        title: String,
        url: String,
        folder: String,
        pinned_to_bar: bool,
    },
    TerminalRun {
        command: String,
        new_tab: bool,
    },
    Design {
        request_id: String,
        space_id: String,
        implicit_space: bool,
        pane_id: Option<PaneId>,
        action: String,
        args: Value,
    },
    WhiteboardMermaid {
        board_name: Option<String>,
        mermaid: String,
    },
    NoteWrite {
        title: String,
        content: String,
        open: bool,
    },
}

/// Local loopback-only HTTP/1.1 bridge allowing any Coding Agent or shell inside TermEmu
/// to inspect semantic workbench state and dispatch actions back into `WorkspaceView`.
pub struct TermEmuAppBridge {
    pub endpoint_url: String,
    pub auth_token: String,
    pub cli_path: Option<PathBuf>,
    state: Arc<Mutex<AppBridgeStateSnapshot>>,
    pending_commands: Arc<Mutex<Vec<AppBridgeCommand>>>,
    design_responses: Arc<DesignResponses>,
    shutdown: Arc<AtomicBool>,
}

impl TermEmuAppBridge {
    /// Starts the loopback app-wide control bridge on `127.0.0.1:0` with a fresh UUIDv4 bearer token.
    pub fn start() -> Result<Self> {
        Self::start_internal(false)
    }

    /// Starts the loopback app-wide control bridge and exports `TERMEMU_BRIDGE_URL`,
    /// `TERMEMU_BRIDGE_TOKEN`, and `TERMEMU_CLI_PATH` into the process environment BEFORE spawning
    /// the background listener thread.
    ///
    /// # Safety Contract
    /// Call this only during single-threaded early process startup (e.g., at the start of `main()`
    /// before initializing loggers, thread pools, or GPUI) so mutating the process environment
    /// cannot race with concurrent `std::env::var` reads.
    pub fn start_and_export_process_env() -> Result<Self> {
        Self::start_internal(true)
    }

    fn start_internal(export_env: bool) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .context("failed to bind TermEmu app control bridge on 127.0.0.1:0")?;
        let addr = listener
            .local_addr()
            .context("failed to read local address for TermEmu app control bridge")?;
        listener
            .set_nonblocking(true)
            .context("failed to configure nonblocking app control bridge listener")?;

        let endpoint_url = format!("http://127.0.0.1:{}", addr.port());
        let auth_token = Uuid::new_v4().to_string();
        let cli_path = std::env::current_exe().ok();

        if export_env {
            // SAFETY: `start_and_export_process_env` is only invoked in early `main()` before
            // background threads or GPUI executors are spawned.
            unsafe {
                std::env::set_var(TERMEMU_BRIDGE_URL, &endpoint_url);
                std::env::set_var(TERMEMU_BRIDGE_TOKEN, &auth_token);
                if let Some(ref exe) = cli_path {
                    std::env::set_var(TERMEMU_CLI_PATH, exe);
                }
            }
        }

        let state = Arc::new(Mutex::new(AppBridgeStateSnapshot::default()));
        let pending_commands = Arc::new(Mutex::new(Vec::new()));
        let design_responses = Arc::new(DesignResponses::default());
        let shutdown = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let token_bg = auth_token.clone();
        let cmds_bg = Arc::clone(&pending_commands);
        let designs_bg = Arc::clone(&design_responses);
        let shutdown_bg = Arc::clone(&shutdown);

        thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&state_bg);
                        let tok = token_bg.clone();
                        let cmds = Arc::clone(&cmds_bg);
                        let designs = Arc::clone(&designs_bg);
                        thread::spawn(move || {
                            let _ = handle_tcp_connection(stream, &st, &tok, &cmds, &designs);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            endpoint_url,
            auth_token,
            cli_path,
            state,
            pending_commands,
            design_responses,
            shutdown,
        })
    }

    /// Returns the environment variables to inject into spawned Coding Agents and child shells.
    pub fn env_vars(&self) -> Vec<(String, String)> {
        let mut vars = vec![
            (TERMEMU_BRIDGE_URL.to_string(), self.endpoint_url.clone()),
            (TERMEMU_BRIDGE_TOKEN.to_string(), self.auth_token.clone()),
        ];
        if let Some(ref exe) = self.cli_path {
            vars.push((
                TERMEMU_CLI_PATH.to_string(),
                exe.to_string_lossy().to_string(),
            ));
        }
        vars
    }

    /// Replaces the entire semantic state snapshot.
    pub fn update_snapshot(&self, snapshot: AppBridgeStateSnapshot) {
        *self.state.lock() = snapshot;
    }

    /// Updates the fast in-memory workspace state while preserving disk-backed asset lists
    /// (`notes`, `designs`, `whiteboards`, `bookmarks`) collected on background threads.
    #[allow(clippy::too_many_arguments)]
    pub fn update_live_state(
        &self,
        active_space_id: String,
        active_space_name: String,
        cwd: String,
        git_branch: Option<String>,
        active_primary_view: Option<String>,
        spaces: Vec<BridgeSpaceSummary>,
        open_panes: Vec<BridgePaneSummary>,
        tasks: Vec<KanbanTask>,
        inbox_items: Vec<InboxItem>,
        browser_bridge_url: Option<String>,
    ) {
        let mut guard = self.state.lock();
        guard.active_space_id = active_space_id;
        guard.active_space_name = active_space_name;
        guard.cwd = cwd;
        guard.git_branch = git_branch;
        guard.active_primary_view = active_primary_view;
        guard.spaces = spaces;
        guard.open_panes = open_panes;
        guard.tasks = tasks;
        guard.inbox_items = inbox_items;
        guard.browser_bridge_url = browser_bridge_url;
    }

    /// Updates disk-backed workspace asset summaries (`notes`, `designs`, `whiteboards`, `bookmarks`).
    pub fn update_disk_assets(
        &self,
        notes: Vec<String>,
        designs: Vec<BridgeDesignSummary>,
        whiteboards: Vec<String>,
        bookmarks: Vec<BrowserBookmark>,
    ) {
        let mut guard = self.state.lock();
        guard.notes = notes;
        guard.designs = designs;
        guard.whiteboards = whiteboards;
        guard.bookmarks = bookmarks;
    }

    /// Returns a cloned snapshot of the current bridge state.
    pub fn snapshot(&self) -> AppBridgeStateSnapshot {
        self.state.lock().clone()
    }

    /// Drains all queued commands waiting to be executed on the UI thread.
    pub fn drain_commands(&self) -> Vec<AppBridgeCommand> {
        let mut guard = self.pending_commands.lock();
        std::mem::take(&mut *guard)
    }

    /// Lightweight check for whether any commands are queued.
    pub fn has_pending_commands(&self) -> bool {
        !self.pending_commands.lock().is_empty()
    }

    /// Whether the HTTP caller is still waiting for this design request.
    pub fn design_pending(&self, request_id: &str) -> bool {
        self.design_responses.lock().contains_key(request_id)
    }

    /// Completes a design request with the status and JSON returned by the workspace.
    pub fn complete_design(&self, request_id: &str, status: u16, payload: Value) {
        let response = self.design_responses.lock().remove(request_id);
        if let Some(response) = response {
            let _ = response.send((status, payload));
        }
    }
}

impl Drop for TermEmuAppBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        self.design_responses.lock().clear();
    }
}

/// Constant-time byte comparison to prevent timing side-channels when validating bearer tokens.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_bearer_auth(auth_header: Option<&str>, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(raw) = auth_header.map(str::trim) else {
        return false;
    };
    let Some(token) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(token.as_bytes(), expected_token.as_bytes())
}

/// Parses a `TaskColumn` from user/agent text (case-insensitive).
pub fn parse_task_column(raw: &str) -> Option<TaskColumn> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "todo" | "to_do" | "to-do" | "backlog" => Some(TaskColumn::Todo),
        "in_progress" | "in-progress" | "inprogress" | "doing" => Some(TaskColumn::InProgress),
        "review" | "in_review" | "in-review" => Some(TaskColumn::Review),
        "done" | "completed" | "complete" => Some(TaskColumn::Done),
        _ => None,
    }
}

/// Parses a `TaskPriority` from user/agent text (case-insensitive).
pub fn parse_task_priority(raw: &str) -> Option<TaskPriority> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "urgent" | "p0" => Some(TaskPriority::Urgent),
        "high" | "p1" => Some(TaskPriority::High),
        "medium" | "med" | "p2" => Some(TaskPriority::Medium),
        "low" | "p3" => Some(TaskPriority::Low),
        "none" | "p4" => Some(TaskPriority::None),
        _ => None,
    }
}

/// Parses a `DesignViewport` from stored or user-facing text.
pub fn parse_design_viewport(raw: &str) -> Option<DesignViewport> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "desktop" | "web" => Some(DesignViewport::Desktop),
        "laptop" => Some(DesignViewport::Laptop),
        "tablet" | "ipad" => Some(DesignViewport::Tablet),
        "mobile" | "phone" | "iphone" => Some(DesignViewport::Phone),
        _ => None,
    }
}

/// Finds a Kanban task index by full UUID, UUID prefix (>= 4 chars), or external key (e.g. `AIR-1310`).
pub fn find_task_index_by_query(tasks: &[KanbanTask], query: &str) -> Option<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let q_lower = trimmed.to_ascii_lowercase();

    // 1. Exact external issue key match (e.g., `AIR-1310`)
    if let Some(pos) = tasks.iter().position(|task| {
        task.external
            .as_ref()
            .is_some_and(|ext| ext.key.eq_ignore_ascii_case(trimmed))
    }) {
        return Some(pos);
    }

    // 2. Exact UUID match
    if let Some(pos) = tasks
        .iter()
        .position(|task| task.id.to_string().eq_ignore_ascii_case(trimmed))
    {
        return Some(pos);
    }

    // 3. UUID prefix match (standard hyphenated or simple hex, >= 4 chars)
    if q_lower.len() >= 4
        && let Some(pos) = tasks.iter().position(|task| {
            let full = task.id.to_string();
            let simple = task.id.simple().to_string();
            full.starts_with(&q_lower) || simple.starts_with(&q_lower)
        })
    {
        return Some(pos);
    }

    None
}

fn inbox_source_matches_filter(source: InboxSource, filter: &str) -> bool {
    match filter.trim().to_ascii_lowercase().as_str() {
        "" | "all" => true,
        "agent" | "agents" => source == InboxSource::Agent,
        "task" | "tasks" => matches!(
            source,
            InboxSource::LocalTask | InboxSource::Linear | InboxSource::Jira
        ),
        "local_task" | "local" => source == InboxSource::LocalTask,
        "linear" => source == InboxSource::Linear,
        "jira" => source == InboxSource::Jira,
        "todo" | "todos" => source == InboxSource::Todo,
        "notification" | "notifications" => source == InboxSource::Notification,
        "pr" | "prs" | "github_pr" => source == InboxSource::GitHubPr,
        "issue" | "github_issue" => source == InboxSource::GitHubIssue,
        "automation" | "automations" => source == InboxSource::Automation,
        _ => false,
    }
}

fn percent_encode_query(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 0x0F)]));
        }
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn split_path_and_query(raw_target: &str) -> (&str, HashMap<String, String>) {
    let (path, query_opt) = match raw_target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw_target, None),
    };
    let mut params = HashMap::new();
    if let Some(q) = query_opt {
        for pair in q.split('&').filter(|s| !s.is_empty()) {
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (percent_decode_query(k), percent_decode_query(v)),
                None => (percent_decode_query(pair), String::new()),
            };
            params.insert(k, v);
        }
    }
    (path, params)
}

fn design_action(method: &str, target: &str) -> Option<&'static str> {
    if method != "POST" {
        return None;
    }
    match target.split_once('?').map_or(target, |(path, _)| path) {
        "/design/list" => Some("list"),
        "/design/inspect" => Some("inspect"),
        "/design/create" => Some("create"),
        "/design/update" => Some("update"),
        "/design/capture" => Some("capture"),
        _ => None,
    }
}

fn validate_design_args(action: &str, args: &Map<String, Value>) -> Result<(), String> {
    let (required, optional): (&[&str], &[&str]) = match action {
        "list" => (&[], &["space_id"]),
        "create" => (
            &["artboard_title", "html"],
            &["space_id", "design_id", "design_title", "viewport"],
        ),
        "inspect" => (&["space_id", "design_id", "artboard_id"], &[]),
        "update" => (
            &["space_id", "design_id", "artboard_id", "revision", "html"],
            &[],
        ),
        "capture" => (
            &["space_id", "design_id", "artboard_id", "revision"],
            &["viewport"],
        ),
        _ => return Err(format!("unknown `design` subcommand '{action}'")),
    };
    for (field, value) in args {
        if field != "pane_id"
            && !required.contains(&field.as_str())
            && !optional.contains(&field.as_str())
        {
            return Err(format!("unexpected '{field}' field for design {action}"));
        }
        let value = value
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("'{field}' must be a nonempty string"))?;
        if field == "viewport" && !matches!(value, "desktop" | "tablet" | "mobile") {
            return Err("viewport must be desktop, tablet, or mobile".to_string());
        }
    }
    for &field in required {
        if !args.contains_key(field) {
            return Err(format!("missing required '{field}' field for design {action}"));
        }
    }
    if args.contains_key("design_id") && args.contains_key("design_title") {
        return Err("provide only one of 'design_id' or 'design_title'".to_string());
    }
    Ok(())
}

fn queue_design_request(
    action: &str,
    body: Value,
    active_space_id: &str,
    pending_commands: &mut Vec<AppBridgeCommand>,
) -> (u16, Value) {
    let Value::Object(mut args) = body else {
        return (400, json!({ "error": "expected a JSON object" }));
    };
    if let Err(error) = validate_design_args(action, &args) {
        return (400, json!({ "error": error }));
    }
    let pane_id = match args.remove("pane_id") {
        Some(raw) => match Uuid::parse_str(raw.as_str().unwrap_or_default().trim()) {
            Ok(id) => Some(PaneId(id)),
            Err(_) => return (400, json!({ "error": "'pane_id' must be a UUID" })),
        },
        None => None,
    };
    let explicit_space = args.remove("space_id");
    let space_id = match explicit_space.as_ref().and_then(Value::as_str) {
        Some(space) => space.trim(),
        // Pane-scoped requests must resolve in the submitter's Space, not the active one.
        None if pane_id.is_some() => "",
        None if !active_space_id.is_empty() => active_space_id,
        None => return (409, json!({ "error": "no active Space; provide 'space_id'" })),
    };
    let request_id = Uuid::new_v4().to_string();
    let payload = json!({ "request_id": request_id });
    pending_commands.push(AppBridgeCommand::Design {
        request_id,
        space_id: space_id.to_string(),
        implicit_space: explicit_space.is_none() && pane_id.is_none(),
        pane_id,
        action: action.to_string(),
        args: Value::Object(args),
    });
    (202, payload)
}

/// Pure, socket-free HTTP request router for `TermEmuAppBridge`.
/// Used directly by the TCP server and unit-tested in-memory without touching sockets.
/// Design commands are accepted here and completed by the workspace before the TCP response.
pub fn handle_app_bridge_request(
    method: &str,
    raw_target: &str,
    auth_header: Option<&str>,
    body: &[u8],
    expected_token: &str,
    state: &AppBridgeStateSnapshot,
    pending_commands: &mut Vec<AppBridgeCommand>,
) -> (u16, Value) {
    let (path, query) = split_path_and_query(raw_target);

    if method == "GET" && path == "/health" {
        return (200, json!({ "ok": true }));
    }

    if !validate_bearer_auth(auth_header, expected_token) {
        return (401, json!({ "error": "unauthorized" }));
    }

    if body.len() > MAX_APP_BRIDGE_BODY_BYTES {
        return (413, json!({ "error": "request body exceeds 4 MiB limit" }));
    }

    let body_json: Value = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(err) => {
                return (
                    400,
                    json!({ "error": format!("invalid JSON request body: {err}") }),
                );
            }
        }
    };

    if let Some(action) = design_action(method, path) {
        return queue_design_request(action, body_json, &state.active_space_id, pending_commands);
    }

    match (method, path) {
        ("GET", "/state") => (200, serde_json::to_value(state).unwrap_or(Value::Null)),

        ("POST", "/navigate") => {
            let Some(target) = body_json
                .get("target")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'target' field" }));
            };
            let normalized = target.to_ascii_lowercase();
            let valid = matches!(
                normalized.as_str(),
                "terminal"
                    | "agent"
                    | "kanban"
                    | "inbox"
                    | "design"
                    | "designs"
                    | "design_studio"
                    | "browser"
                    | "editor"
                    | "code_editor"
                    | "diff"
                    | "notes"
                    | "markdown"
                    | "whiteboard"
                    | "api"
                    | "api_client"
                    | "db"
                    | "db_client"
                    | "search"
                    | "scm"
                    | "git"
                    | "worktrees"
                    | "files"
                    | "automations"
                    | "settings"
            );
            if !valid {
                return (
                    400,
                    json!({ "error": format!("unknown navigation target '{target}'") }),
                );
            }
            pending_commands.push(AppBridgeCommand::Navigate {
                target: normalized.clone(),
            });
            (200, json!({ "ok": true, "queued": "navigate", "target": normalized }))
        }

        ("GET", "/kanban/tasks") => {
            let column_filter = match query.get("column").map(String::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_task_column(raw) {
                    Some(col) => Some(col),
                    None => {
                        return (
                            400,
                            json!({ "error": format!("invalid column filter '{raw}'") }),
                        );
                    }
                },
                _ => None,
            };
            let assignee_filter = query
                .get("assignee")
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let search_filter = query
                .get("search")
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());

            let filtered: Vec<&KanbanTask> = state
                .tasks
                .iter()
                .filter(|task| {
                    if let Some(col) = column_filter
                        && task.column != col
                    {
                        return false;
                    }
                    if let Some(ref assignee_q) = assignee_filter {
                        let task_assignee = task
                            .assignee
                            .as_deref()
                            .or_else(|| {
                                task.external
                                    .as_ref()
                                    .and_then(|e| e.assignee.as_deref())
                            })
                            .unwrap_or("");
                        if !task_assignee.to_ascii_lowercase().contains(assignee_q) {
                            return false;
                        }
                    }
                    if let Some(ref search_q) = search_filter {
                        let in_title = task.title.to_ascii_lowercase().contains(search_q);
                        let in_desc = task.description.to_ascii_lowercase().contains(search_q);
                        let in_key = task
                            .external
                            .as_ref()
                            .is_some_and(|e| e.key.to_ascii_lowercase().contains(search_q));
                        let in_labels = task
                            .labels
                            .iter()
                            .any(|l| l.to_ascii_lowercase().contains(search_q));
                        if !(in_title || in_desc || in_key || in_labels) {
                            return false;
                        }
                    }
                    true
                })
                .collect();

            (200, json!({ "ok": true, "tasks": filtered }))
        }

        ("POST", "/kanban/tasks") => {
            let Some(title) = body_json
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'title' field" }));
            };
            let description = body_json
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let column = match body_json.get("column").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_task_column(raw) {
                    Some(c) => c,
                    None => {
                        return (400, json!({ "error": format!("invalid column '{raw}'") }));
                    }
                },
                _ => TaskColumn::Todo,
            };
            let priority = match body_json.get("priority").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_task_priority(raw) {
                    Some(p) => p,
                    None => {
                        return (400, json!({ "error": format!("invalid priority '{raw}'") }));
                    }
                },
                _ => TaskPriority::Medium,
            };
            let assignee = body_json
                .get("assignee")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let labels = body_json
                .get("labels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            pending_commands.push(AppBridgeCommand::KanbanCreate {
                title: title.to_string(),
                description,
                column,
                priority,
                assignee,
                labels,
            });
            (
                200,
                json!({ "ok": true, "queued": "kanban_create", "title": title }),
            )
        }

        ("POST", "/kanban/tasks/update") => {
            let Some(task_id) = body_json
                .get("task_id")
                .or_else(|| body_json.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'task_id' field" }));
            };
            let column = match body_json.get("column").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_task_column(raw) {
                    Some(c) => Some(c),
                    None => {
                        return (400, json!({ "error": format!("invalid column '{raw}'") }));
                    }
                },
                _ => None,
            };
            let priority = match body_json.get("priority").and_then(Value::as_str) {
                Some(raw) if !raw.trim().is_empty() => match parse_task_priority(raw) {
                    Some(p) => Some(p),
                    None => {
                        return (400, json!({ "error": format!("invalid priority '{raw}'") }));
                    }
                },
                _ => None,
            };
            let title = body_json
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let description = body_json
                .get("description")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let assignee = body_json
                .get("assignee")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(ToString::to_string);

            pending_commands.push(AppBridgeCommand::KanbanUpdate {
                task_id: task_id.to_string(),
                column,
                priority,
                title,
                description,
                assignee,
            });
            (
                200,
                json!({ "ok": true, "queued": "kanban_update", "task_id": task_id }),
            )
        }

        ("POST", "/kanban/sync") => {
            pending_commands.push(AppBridgeCommand::KanbanSync);
            (200, json!({ "ok": true, "queued": "kanban_sync" }))
        }

        ("GET", "/inbox") => {
            let source_filter = query.get("source").map(String::as_str).unwrap_or("");
            let items: Vec<&InboxItem> = state
                .inbox_items
                .iter()
                .filter(|item| inbox_source_matches_filter(item.source, source_filter))
                .collect();
            (200, json!({ "ok": true, "items": items }))
        }

        ("POST", "/inbox/notify") => {
            let Some(title) = body_json
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'title' field" }));
            };
            let body_text = body_json
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_error = body_json
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            pending_commands.push(AppBridgeCommand::Notify {
                title: title.to_string(),
                body: body_text,
                is_error,
            });
            (
                200,
                json!({ "ok": true, "queued": "notify", "title": title }),
            )
        }

        ("POST", "/editor/open") => {
            let Some(raw_path) = body_json
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'path' field" }));
            };
            let line = body_json
                .get("line")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());

            pending_commands.push(AppBridgeCommand::EditorOpen {
                path: PathBuf::from(raw_path),
                line,
            });
            (
                200,
                json!({ "ok": true, "queued": "editor_open", "path": raw_path, "line": line }),
            )
        }

        ("POST", "/diff/open") => {
            pending_commands.push(AppBridgeCommand::DiffOpen);
            (200, json!({ "ok": true, "queued": "diff_open" }))
        }

        ("GET", "/browser/bookmarks") => {
            (200, json!({ "ok": true, "bookmarks": state.bookmarks }))
        }

        ("POST", "/browser/open") => {
            let Some(url) = body_json
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'url' field" }));
            };
            let pane_id = body_json
                .get("pane_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .and_then(|s| Uuid::parse_str(s).ok())
                .map(PaneId);
            pending_commands.push(AppBridgeCommand::BrowserNavigate {
                url: url.to_string(),
                pane_id,
            });
            (
                200,
                json!({
                    "ok": true,
                    "queued": "browser_navigate",
                    "url": url,
                    "pane_id": pane_id.map(|p| p.0.to_string()),
                }),
            )
        }

        ("POST", "/browser/bookmark") => {
            let Some(url) = body_json
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'url' field" }));
            };
            let title = body_json
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(url)
                .to_string();
            let folder = body_json
                .get("folder")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let pinned_to_bar = body_json
                .get("pinned_to_bar")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            pending_commands.push(AppBridgeCommand::BrowserBookmarkAdd {
                title: title.clone(),
                url: url.to_string(),
                folder,
                pinned_to_bar,
            });
            (
                200,
                json!({ "ok": true, "queued": "browser_bookmark_add", "title": title, "url": url }),
            )
        }

        ("POST", "/terminal/run") => {
            let Some(command) = body_json
                .get("command")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                return (400, json!({ "error": "missing 'command' field" }));
            };
            let new_tab = body_json
                .get("new_tab")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            pending_commands.push(AppBridgeCommand::TerminalRun {
                command: command.to_string(),
                new_tab,
            });
            (
                200,
                json!({ "ok": true, "queued": "terminal_run", "new_tab": new_tab }),
            )
        }

        ("GET", "/whiteboard/list") => {
            (200, json!({ "ok": true, "whiteboards": state.whiteboards }))
        }

        ("POST", "/whiteboard/mermaid") => {
            let Some(mermaid) = body_json
                .get("mermaid")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                return (400, json!({ "error": "missing 'mermaid' field" }));
            };
            let board_name = body_json
                .get("board_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);

            pending_commands.push(AppBridgeCommand::WhiteboardMermaid {
                board_name,
                mermaid: mermaid.to_string(),
            });
            (200, json!({ "ok": true, "queued": "whiteboard_mermaid" }))
        }

        ("GET", "/notes/list") => (200, json!({ "ok": true, "notes": state.notes })),

        ("POST", "/notes/write") => {
            let Some(title) = body_json
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (400, json!({ "error": "missing 'title' field" }));
            };
            let content = body_json
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let open = body_json
                .get("open")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            pending_commands.push(AppBridgeCommand::NoteWrite {
                title: title.to_string(),
                content,
                open,
            });
            (
                200,
                json!({ "ok": true, "queued": "note_write", "title": title, "open": open }),
            )
        }

        _ => (
            404,
            json!({ "error": format!("unknown route {method} {path}") }),
        ),
    }
}

fn handle_tcp_connection(
    mut stream: TcpStream,
    state: &Arc<Mutex<AppBridgeStateSnapshot>>,
    expected_token: &str,
    pending_commands: &Arc<Mutex<Vec<AppBridgeCommand>>>,
    design_responses: &DesignResponses,
) -> Result<()> {
    // Darwin inherits O_NONBLOCK from the listener. A large PNG can fill
    // the socket buffer before the CLI reads it. Bound blocking I/O per worker.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let (Some(method), Some(raw_target)) = (parts.first().copied(), parts.get(1).copied()) else {
        write_http_json(&mut stream, 400, &json!({ "error": "malformed request line" }))?;
        return Ok(());
    };

    let mut content_length = 0usize;
    let mut auth_header: Option<String> = None;
    let mut header_count = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > 128 {
            write_http_json(&mut stream, 431, &json!({ "error": "too many headers" }))?;
            return Ok(());
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_header = Some(v.trim().to_string());
            }
        }
    }

    let path = raw_target.split_once('?').map_or(raw_target, |(path, _)| path);
    if !(method == "GET" && path == "/health")
        && !validate_bearer_auth(auth_header.as_deref(), expected_token)
    {
        return write_http_json(&mut stream, 401, &json!({ "error": "unauthorized" }));
    }

    if content_length > MAX_APP_BRIDGE_BODY_BYTES {
        write_http_json(
            &mut stream,
            413,
            &json!({ "error": "request body exceeds 4 MiB limit" }),
        )?;
        return Ok(());
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes)?;
    }

    let snapshot = if design_action(method, path).is_some() {
        AppBridgeStateSnapshot {
            active_space_id: state.lock().active_space_id.clone(),
            ..Default::default()
        }
    } else {
        state.lock().clone()
    };
    let mut queued = Vec::new();
    let (status, payload) = handle_app_bridge_request(
        method,
        raw_target,
        auth_header.as_deref(),
        &body_bytes,
        expected_token,
        &snapshot,
        &mut queued,
    );
    if let [AppBridgeCommand::Design { request_id, .. }] = queued.as_slice() {
        let (status, payload) = await_design_response(
            request_id.clone(),
            queued,
            pending_commands,
            design_responses,
            DESIGN_REQUEST_TIMEOUT,
        );
        return write_http_json(&mut stream, status, &payload);
    }
    if !queued.is_empty() {
        pending_commands.lock().extend(queued);
    }

    write_http_json(&mut stream, status, &payload)?;
    Ok(())
}

fn await_design_response(
    request_id: String,
    queued: Vec<AppBridgeCommand>,
    pending_commands: &Mutex<Vec<AppBridgeCommand>>,
    design_responses: &DesignResponses,
    timeout: Duration,
) -> (u16, Value) {
    let (send, receive) = mpsc::channel();
    design_responses.lock().insert(request_id.clone(), send);
    pending_commands.lock().extend(queued);
    // The UI must be free to drain the queue, update the snapshot, and reply.
    match receive.recv_timeout(timeout) {
        Ok(result) => result,
        Err(err) => {
            design_responses.lock().remove(&request_id);
            pending_commands.lock().retain(|command| {
                !matches!(command, AppBridgeCommand::Design { request_id: queued_id, .. } if queued_id == &request_id)
            });
            match err {
                RecvTimeoutError::Timeout => (
                    504,
                    json!({ "error": "Design Studio request timed out; inspect the current state before retrying" }),
                ),
                RecvTimeoutError::Disconnected => (
                    503,
                    json!({ "error": "TermEmu app bridge shut down before Design Studio replied" }),
                ),
            }
        }
    }
}

fn http_status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

fn write_http_json(stream: &mut TcpStream, status: u16, payload: &Value) -> Result<()> {
    let body = serde_json::to_vec(payload)?;
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        http_status_reason(status),
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&body)?;
    stream.flush()?;
    Ok(())
}

// ============================================================================
// Built-in `term-emu ctl` CLI parser & zero-dependency HTTP/1.1 client
// ============================================================================

/// Parsed CLI action for `term-emu ctl ...`.
#[derive(Debug, Clone, PartialEq)]
pub enum CtlAction {
    Help(String),
    Request {
        method: &'static str,
        path: String,
        body: Option<Value>,
    },
}

/// Concise agent-friendly usage guide printed by `term-emu ctl --help`.
pub fn ctl_help_text() -> String {
    [
        "term-emu ctl — Control and inspect the running TermEmu workbench",
        "",
        "Environment:",
        "  TERMEMU_BRIDGE_URL    Loopback bridge URL (http://127.0.0.1:<port>)",
        "  TERMEMU_BRIDGE_TOKEN  Ephemeral bearer token",
        "  TERMEMU_AGENT_PANE_ID  Scope Design Studio requests to the calling agent's pane (when set)",
        "",
        "Usage:",
        "  term-emu ctl state",
        "  term-emu ctl navigate <terminal|agent|kanban|inbox|design|browser|editor|diff|notes|whiteboard|api|db|search|scm|worktrees|automations|settings>",
        "  term-emu ctl kanban list [--column X] [--assignee X] [--search X]",
        "  term-emu ctl kanban create --title \"...\" [--desc \"...\"] [--column todo|in_progress|review|done] [--priority urgent|high|medium|low|none] [--assignee \"...\"] [--label \"...\"]",
        "  term-emu ctl kanban update <id-or-key> [--column ...] [--priority ...] [--title ...] [--desc ...] [--assignee ...]",
        "  term-emu ctl kanban sync",
        "  term-emu ctl inbox [--source agent|task|todo|notification|pr]",
        "  term-emu ctl notify --title \"...\" [--body \"...\"] [--error]",
        "  term-emu ctl editor open <path> [--line N]",
        "  term-emu ctl diff",
        "  term-emu ctl browser open <url>",
        "  term-emu ctl browser bookmarks",
        "  term-emu ctl browser bookmark --title \"...\" --url \"...\" [--folder \"...\"] [--pinned true|false]",
        "  term-emu ctl terminal run \"<cmd>\" [--new-tab]",
        "  term-emu ctl design list [--space-id <space-id>]",
        "  term-emu ctl design create --title \"...\" [--space-id <space-id>] [--design \"...\" | --design-id <design-id>] [--viewport desktop|tablet|mobile] (--html \"...\" | --html-file <path>)",
        "  term-emu ctl design inspect --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id>",
        "  term-emu ctl design update --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id> --revision <revision> (--html \"...\" | --html-file <path>)",
        "  term-emu ctl design capture --space-id <space-id> --design-id <design-id> --artboard-id <artboard-id> --revision <revision> [--viewport desktop|tablet|mobile]",
        "  term-emu ctl whiteboard list",
        "  term-emu ctl whiteboard mermaid (\"<diagram>\" | --file <path>) [--board \"...\"]",
        "  term-emu ctl notes list",
        "  term-emu ctl notes write --title \"...\" (--content \"...\" | --file <path>) [--open]",
    ]
    .join("\n")
}

fn next_flag_value<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
    *idx += 1;
    args.get(*idx)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {flag}"))
}

/// Parses arguments after `term-emu ctl` into a `CtlAction`.
pub fn parse_ctl_args(args: &[String]) -> Result<CtlAction, String> {
    let is_help = |arg: &String| matches!(arg.as_str(), "--help" | "-h" | "help");
    let help_requested = if args.first().is_some_and(|arg| arg == "design") {
        matches!(args, [_, arg] | [_, _, arg] if is_help(arg))
    } else {
        args.iter().any(is_help)
    };
    if args.is_empty() || help_requested {
        return Ok(CtlAction::Help(ctl_help_text()));
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "state" => Ok(CtlAction::Request {
            method: "GET",
            path: "/state".to_string(),
            body: None,
        }),

        "navigate" => {
            let target = rest
                .first()
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "usage: term-emu ctl navigate <view>".to_string())?;
            Ok(CtlAction::Request {
                method: "POST",
                path: "/navigate".to_string(),
                body: Some(json!({ "target": target })),
            })
        }

        "kanban" => parse_kanban_ctl(rest),
        "inbox" => parse_inbox_ctl(rest),
        "notify" => parse_notify_ctl(rest),
        "editor" => parse_editor_ctl(rest),
        "diff" => Ok(CtlAction::Request {
            method: "POST",
            path: "/diff/open".to_string(),
            body: Some(json!({})),
        }),
        "browser" => parse_browser_ctl(rest),
        "terminal" => parse_terminal_ctl(rest),
        "design" => parse_design_ctl(rest),
        "whiteboard" => parse_whiteboard_ctl(rest),
        "notes" => parse_notes_ctl(rest),

        other => Err(format!(
            "unknown subcommand '{other}'. Run `term-emu ctl --help` for usage."
        )),
    }
}

fn parse_kanban_ctl(args: &[String]) -> Result<CtlAction, String> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "usage: term-emu ctl kanban <list|create|update|sync> ...".to_string())?;
    let rest = &args[1..];

    match sub {
        "list" => {
            let mut params = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--column" => {
                        let val = next_flag_value(rest, &mut i, "--column")?;
                        params.push(format!("column={}", percent_encode_query(val)));
                    }
                    "--assignee" => {
                        let val = next_flag_value(rest, &mut i, "--assignee")?;
                        params.push(format!("assignee={}", percent_encode_query(val)));
                    }
                    "--search" => {
                        let val = next_flag_value(rest, &mut i, "--search")?;
                        params.push(format!("search={}", percent_encode_query(val)));
                    }
                    other => return Err(format!("unknown flag '{other}' for `kanban list`")),
                }
                i += 1;
            }
            let path = if params.is_empty() {
                "/kanban/tasks".to_string()
            } else {
                format!("/kanban/tasks?{}", params.join("&"))
            };
            Ok(CtlAction::Request {
                method: "GET",
                path,
                body: None,
            })
        }

        "create" => {
            let mut title: Option<String> = None;
            let mut description = String::new();
            let mut column = "todo".to_string();
            let mut priority = "medium".to_string();
            let mut assignee: Option<String> = None;
            let mut labels: Vec<String> = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--title" => {
                        title = Some(next_flag_value(rest, &mut i, "--title")?.to_string());
                    }
                    "--desc" | "--description" => {
                        description = next_flag_value(rest, &mut i, "--desc")?.to_string();
                    }
                    "--column" => {
                        let raw = next_flag_value(rest, &mut i, "--column")?;
                        if parse_task_column(raw).is_none() {
                            return Err(format!("invalid --column '{raw}'"));
                        }
                        column = raw.to_string();
                    }
                    "--priority" => {
                        let raw = next_flag_value(rest, &mut i, "--priority")?;
                        if parse_task_priority(raw).is_none() {
                            return Err(format!("invalid --priority '{raw}'"));
                        }
                        priority = raw.to_string();
                    }
                    "--assignee" => {
                        assignee = Some(next_flag_value(rest, &mut i, "--assignee")?.to_string());
                    }
                    "--label" => {
                        let val = next_flag_value(rest, &mut i, "--label")?;
                        if !val.trim().is_empty() {
                            labels.push(val.trim().to_string());
                        }
                    }
                    "--labels" => {
                        let val = next_flag_value(rest, &mut i, "--labels")?;
                        for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            labels.push(item.to_string());
                        }
                    }
                    other => return Err(format!("unknown flag '{other}' for `kanban create`")),
                }
                i += 1;
            }
            let title = title
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| "missing required flag --title for `kanban create`".to_string())?;
            Ok(CtlAction::Request {
                method: "POST",
                path: "/kanban/tasks".to_string(),
                body: Some(json!({
                    "title": title,
                    "description": description,
                    "column": column,
                    "priority": priority,
                    "assignee": assignee,
                    "labels": labels,
                })),
            })
        }

        "update" => {
            let task_id = rest
                .first()
                .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
                .ok_or_else(|| {
                    "usage: term-emu ctl kanban update <id-or-key> [--column ...] [--priority ...] [--title ...] [--assignee ...]".to_string()
                })?
                .to_string();
            let mut payload = serde_json::Map::new();
            payload.insert("task_id".to_string(), Value::String(task_id));

            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--column" => {
                        let raw = next_flag_value(rest, &mut i, "--column")?;
                        if parse_task_column(raw).is_none() {
                            return Err(format!("invalid --column '{raw}'"));
                        }
                        payload.insert("column".to_string(), Value::String(raw.to_string()));
                    }
                    "--priority" => {
                        let raw = next_flag_value(rest, &mut i, "--priority")?;
                        if parse_task_priority(raw).is_none() {
                            return Err(format!("invalid --priority '{raw}'"));
                        }
                        payload.insert("priority".to_string(), Value::String(raw.to_string()));
                    }
                    "--title" => {
                        let val = next_flag_value(rest, &mut i, "--title")?;
                        payload.insert("title".to_string(), Value::String(val.to_string()));
                    }
                    "--desc" | "--description" => {
                        let val = next_flag_value(rest, &mut i, "--desc")?;
                        payload.insert("description".to_string(), Value::String(val.to_string()));
                    }
                    "--assignee" => {
                        let val = next_flag_value(rest, &mut i, "--assignee")?;
                        payload.insert("assignee".to_string(), Value::String(val.to_string()));
                    }
                    other => return Err(format!("unknown flag '{other}' for `kanban update`")),
                }
                i += 1;
            }
            Ok(CtlAction::Request {
                method: "POST",
                path: "/kanban/tasks/update".to_string(),
                body: Some(Value::Object(payload)),
            })
        }

        "sync" => Ok(CtlAction::Request {
            method: "POST",
            path: "/kanban/sync".to_string(),
            body: Some(json!({})),
        }),

        other => Err(format!(
            "unknown `kanban` subcommand '{other}' (expected list, create, update, or sync)"
        )),
    }
}

fn parse_inbox_ctl(args: &[String]) -> Result<CtlAction, String> {
    let mut source: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--source" => {
                source = Some(next_flag_value(args, &mut i, "--source")?.to_string());
            }
            other => return Err(format!("unknown flag '{other}' for `inbox`")),
        }
        i += 1;
    }
    let path = match source {
        Some(src) if !src.trim().is_empty() => {
            format!("/inbox?source={}", percent_encode_query(&src))
        }
        _ => "/inbox".to_string(),
    };
    Ok(CtlAction::Request {
        method: "GET",
        path,
        body: None,
    })
}

fn parse_notify_ctl(args: &[String]) -> Result<CtlAction, String> {
    let mut title: Option<String> = None;
    let mut body = String::new();
    let mut is_error = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--title" => {
                title = Some(next_flag_value(args, &mut i, "--title")?.to_string());
            }
            "--body" => {
                body = next_flag_value(args, &mut i, "--body")?.to_string();
            }
            "--error" => {
                is_error = true;
            }
            other => return Err(format!("unknown flag '{other}' for `notify`")),
        }
        i += 1;
    }
    let title = title
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "missing required flag --title for `notify`".to_string())?;
    Ok(CtlAction::Request {
        method: "POST",
        path: "/inbox/notify".to_string(),
        body: Some(json!({
            "title": title,
            "body": body,
            "is_error": is_error,
        })),
    })
}

fn parse_editor_ctl(args: &[String]) -> Result<CtlAction, String> {
    if args.first().map(String::as_str) != Some("open") {
        return Err("usage: term-emu ctl editor open <path> [--line N]".to_string());
    }
    let path = args
        .get(1)
        .filter(|s| !s.starts_with("--") && !s.trim().is_empty())
        .ok_or_else(|| "usage: term-emu ctl editor open <path> [--line N]".to_string())?
        .to_string();
    let mut line: Option<usize> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--line" => {
                let raw = next_flag_value(args, &mut i, "--line")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --line value '{raw}'"))?;
                line = Some(parsed);
            }
            other => return Err(format!("unknown flag '{other}' for `editor open`")),
        }
        i += 1;
    }
    Ok(CtlAction::Request {
        method: "POST",
        path: "/editor/open".to_string(),
        body: Some(json!({
            "path": path,
            "line": line,
        })),
    })
}

fn parse_browser_ctl(args: &[String]) -> Result<CtlAction, String> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "usage: term-emu ctl browser <open|bookmarks|bookmark> ...".to_string())?;
    let rest = &args[1..];
    match sub {
        "open" => {
            let url = rest
                .first()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "usage: term-emu ctl browser open <url>".to_string())?;
            Ok(CtlAction::Request {
                method: "POST",
                path: "/browser/open".to_string(),
                body: Some(json!({ "url": url })),
            })
        }
        "bookmarks" => Ok(CtlAction::Request {
            method: "GET",
            path: "/browser/bookmarks".to_string(),
            body: None,
        }),
        "bookmark" => {
            let mut title: Option<String> = None;
            let mut url: Option<String> = None;
            let mut folder = String::new();
            let mut pinned_to_bar = true;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--title" => {
                        title = Some(next_flag_value(rest, &mut i, "--title")?.to_string());
                    }
                    "--url" => {
                        url = Some(next_flag_value(rest, &mut i, "--url")?.to_string());
                    }
                    "--folder" => {
                        folder = next_flag_value(rest, &mut i, "--folder")?.to_string();
                    }
                    "--pinned" => {
                        let raw = next_flag_value(rest, &mut i, "--pinned")?;
                        pinned_to_bar = match raw.to_ascii_lowercase().as_str() {
                            "true" | "1" | "yes" => true,
                            "false" | "0" | "no" => false,
                            _ => return Err(format!("invalid --pinned value '{raw}'")),
                        };
                    }
                    other => return Err(format!("unknown flag '{other}' for `browser bookmark`")),
                }
                i += 1;
            }
            let url = url
                .filter(|u| !u.trim().is_empty())
                .ok_or_else(|| "missing required flag --url for `browser bookmark`".to_string())?;
            let title = title
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| url.clone());
            Ok(CtlAction::Request {
                method: "POST",
                path: "/browser/bookmark".to_string(),
                body: Some(json!({
                    "title": title,
                    "url": url,
                    "folder": folder,
                    "pinned_to_bar": pinned_to_bar,
                })),
            })
        }
        other => Err(format!(
            "unknown `browser` subcommand '{other}' (expected open, bookmarks, or bookmark)"
        )),
    }
}

fn parse_terminal_ctl(args: &[String]) -> Result<CtlAction, String> {
    if args.first().map(String::as_str) != Some("run") {
        return Err("usage: term-emu ctl terminal run \"<cmd>\" [--new-tab]".to_string());
    }
    let mut command: Option<String> = None;
    let mut new_tab = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--new-tab" => {
                new_tab = true;
            }
            arg if !arg.starts_with("--") && command.is_none() => {
                command = Some(arg.to_string());
            }
            other => return Err(format!("unknown argument '{other}' for `terminal run`")),
        }
        i += 1;
    }
    let command = command
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| "usage: term-emu ctl terminal run \"<cmd>\" [--new-tab]".to_string())?;
    Ok(CtlAction::Request {
        method: "POST",
        path: "/terminal/run".to_string(),
        body: Some(json!({
            "command": command,
            "new_tab": new_tab,
        })),
    })
}

fn parse_design_ctl(args: &[String]) -> Result<CtlAction, String> {
    let Some((action, rest)) = args.split_first() else {
        return Err("usage: term-emu ctl design <list|inspect|create|update|capture> ...".to_string());
    };
    let path = format!("/design/{action}");
    if design_action("POST", &path) != Some(action.as_str()) {
        return Err(format!("unknown `design` subcommand '{action}'"));
    }

    let mut body = Map::new();
    let mut html_file = None;
    let mut i = 0;
    while i < rest.len() {
        let flag = rest[i].as_str();
        let field = match flag {
            "--space-id" => "space_id",
            "--design-id" => "design_id",
            "--artboard-id" => "artboard_id",
            "--revision" => "revision",
            "--title" => "artboard_title",
            "--design" => "design_title",
            "--viewport" => "viewport",
            "--html" | "--html-file" => "html",
            _ => return Err(format!("unknown flag '{flag}' for `design {action}`")),
        };
        if body.contains_key(field) {
            return Err(if field == "html" {
                "provide only one of --html or --html-file".to_string()
            } else {
                format!("duplicate flag '{flag}' for `design {action}`")
            });
        }
        let value = next_flag_value(rest, &mut i, flag)?;
        if flag == "--html-file" {
            html_file = Some(value);
        }
        body.insert(field.to_string(), Value::String(value.to_string()));
        i += 1;
    }
    validate_design_args(action, &body)?;
    if let Some(path) = html_file {
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|file| {
                file.take((MAX_APP_BRIDGE_BODY_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
            })
            .map_err(|err| format!("failed to read --html-file '{path}': {err}"))?;
        if bytes.len() > MAX_APP_BRIDGE_BODY_BYTES {
            return Err("--html-file exceeds the 4 MiB request limit".to_string());
        }
        let html = String::from_utf8(bytes)
            .map_err(|err| format!("--html-file '{path}' is not UTF-8: {err}"))?;
        if html.trim().is_empty() {
            return Err("--html-file must not be empty".to_string());
        }
        body.insert("html".to_string(), Value::String(html));
    }
    Ok(CtlAction::Request {
        method: "POST",
        path,
        body: Some(Value::Object(body)),
    })
}

fn parse_whiteboard_ctl(args: &[String]) -> Result<CtlAction, String> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "usage: term-emu ctl whiteboard <list|mermaid> ...".to_string())?;
    let rest = &args[1..];
    match sub {
        "list" => Ok(CtlAction::Request {
            method: "GET",
            path: "/whiteboard/list".to_string(),
            body: None,
        }),
        "mermaid" => {
            let mut mermaid: Option<String> = None;
            let mut board_name: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--file" => {
                        let path = next_flag_value(rest, &mut i, "--file")?;
                        let content = fs::read_to_string(path)
                            .map_err(|err| format!("failed to read --file '{path}': {err}"))?;
                        mermaid = Some(content);
                    }
                    "--board" => {
                        board_name = Some(next_flag_value(rest, &mut i, "--board")?.to_string());
                    }
                    arg if !arg.starts_with("--") && mermaid.is_none() => {
                        mermaid = Some(arg.to_string());
                    }
                    other => return Err(format!("unknown argument '{other}' for `whiteboard mermaid`")),
                }
                i += 1;
            }
            let mermaid = mermaid
                .filter(|m| !m.trim().is_empty())
                .ok_or_else(|| {
                    "usage: term-emu ctl whiteboard mermaid (\"<diagram>\" | --file <path>) [--board \"...\"]"
                        .to_string()
                })?;
            Ok(CtlAction::Request {
                method: "POST",
                path: "/whiteboard/mermaid".to_string(),
                body: Some(json!({
                    "board_name": board_name,
                    "mermaid": mermaid,
                })),
            })
        }
        other => Err(format!(
            "unknown `whiteboard` subcommand '{other}' (expected list or mermaid)"
        )),
    }
}

fn parse_notes_ctl(args: &[String]) -> Result<CtlAction, String> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "usage: term-emu ctl notes <list|write> ...".to_string())?;
    let rest = &args[1..];
    match sub {
        "list" => Ok(CtlAction::Request {
            method: "GET",
            path: "/notes/list".to_string(),
            body: None,
        }),
        "write" => {
            let mut title: Option<String> = None;
            let mut content: Option<String> = None;
            let mut open = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--title" => {
                        title = Some(next_flag_value(rest, &mut i, "--title")?.to_string());
                    }
                    "--content" => {
                        content = Some(next_flag_value(rest, &mut i, "--content")?.to_string());
                    }
                    "--file" => {
                        let path = next_flag_value(rest, &mut i, "--file")?;
                        let raw = fs::read_to_string(path)
                            .map_err(|err| format!("failed to read --file '{path}': {err}"))?;
                        content = Some(raw);
                    }
                    "--open" => {
                        open = true;
                    }
                    other => return Err(format!("unknown flag '{other}' for `notes write`")),
                }
                i += 1;
            }
            let title = title
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| "missing required flag --title for `notes write`".to_string())?;
            let content = content.ok_or_else(|| {
                "missing required --content or --file for `notes write`".to_string()
            })?;
            Ok(CtlAction::Request {
                method: "POST",
                path: "/notes/write".to_string(),
                body: Some(json!({
                    "title": title,
                    "content": content,
                    "open": open,
                })),
            })
        }
        other => Err(format!(
            "unknown `notes` subcommand '{other}' (expected list or write)"
        )),
    }
}

fn parse_loopback_bridge_addr(bridge_url: &str) -> Result<SocketAddr> {
    let trimmed = bridge_url.trim().trim_end_matches('/');
    let without_scheme = trimmed
        .strip_prefix("http://")
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme);
    let addr: SocketAddr = authority
        .parse()
        .map_err(|_| anyhow!("invalid {TERMEMU_BRIDGE_URL} '{bridge_url}' (expected http://127.0.0.1:<port>)"))?;
    if !addr.ip().is_loopback() {
        return Err(anyhow!(
            "refusing non-loopback {TERMEMU_BRIDGE_URL} '{}'",
            addr.ip()
        ));
    }
    Ok(addr)
}

/// Sends a single HTTP/1.1 request to `bridge_url` using pure `std::net::TcpStream` (no `curl`).
pub fn execute_app_bridge_http_request(
    bridge_url: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, String)> {
    let is_design = design_action(method, path).is_some();
    let body_bytes = match body {
        Some(v) => serde_json::to_vec(v).context("failed to encode JSON request body")?,
        None => Vec::new(),
    };
    if body_bytes.len() > MAX_APP_BRIDGE_BODY_BYTES {
        return Err(anyhow!("request body exceeds 4 MiB limit"));
    }

    let addr = parse_loopback_bridge_addr(bridge_url)?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .with_context(|| format!("failed to connect to TermEmu app bridge at {bridge_url}"))?;
    stream.set_read_timeout(Some(if is_design {
        DESIGN_CLIENT_READ_TIMEOUT
    } else {
        Duration::from_secs(5)
    }))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n"
    );
    if !body_bytes.is_empty() || method == "POST" {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    req.push_str("\r\n");

    stream.write_all(req.as_bytes())?;
    if !body_bytes.is_empty() {
        stream.write_all(&body_bytes)?;
    }
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    if reader.read_line(&mut status_line)? == 0 {
        return Err(anyhow!("empty HTTP response from TermEmu app bridge"));
    }
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| anyhow!("malformed HTTP status line: {}", status_line.trim()))?;

    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse::<usize>().ok();
        }
    }

    let max_response_bytes = if is_design {
        MAX_DESIGN_RESPONSE_BYTES
    } else {
        MAX_APP_BRIDGE_BODY_BYTES
    };
    let mut resp_bytes = Vec::new();
    if let Some(len) = content_length {
        if len > max_response_bytes {
            return Err(anyhow!("TermEmu app bridge response exceeds {max_response_bytes} bytes"));
        }
        resp_bytes.resize(len, 0);
        reader.read_exact(&mut resp_bytes)?;
    } else {
        reader
            .take((max_response_bytes + 1) as u64)
            .read_to_end(&mut resp_bytes)?;
        if resp_bytes.len() > max_response_bytes {
            return Err(anyhow!("TermEmu app bridge response exceeds {max_response_bytes} bytes"));
        }
    }
    let resp_text = String::from_utf8(resp_bytes).context("TermEmu app bridge response is not UTF-8")?;
    Ok((status_code, resp_text))
}

/// Entrypoint for `term-emu ctl ...`. Reads `TERMEMU_BRIDGE_URL` and `TERMEMU_BRIDGE_TOKEN` from
/// the environment, executes the loopback HTTP/1.1 request, and returns the JSON response body.
pub fn run_app_bridge_ctl_cli(args: &[String]) -> Result<String, String> {
    let action = parse_ctl_args(args)?;
    match action {
        CtlAction::Help(text) => Ok(text),
        CtlAction::Request {
            method,
            path,
            mut body,
        } => {
            let bridge_url = std::env::var(TERMEMU_BRIDGE_URL)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!(
                        "{TERMEMU_BRIDGE_URL} is not set — run `term-emu ctl` from an agent or terminal inside TermEmu"
                    )
                })?;
            let token = std::env::var(TERMEMU_BRIDGE_TOKEN)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("{TERMEMU_BRIDGE_TOKEN} is not set"))?;

            if design_action(method, &path).is_some()
                && let Some(Value::Object(args)) = body.as_mut()
            {
                match std::env::var(TERMEMU_AGENT_PANE_ID) {
                    Ok(pane_id) => {
                        args.insert("pane_id".to_string(), Value::String(pane_id));
                    }
                    Err(std::env::VarError::NotPresent) => {}
                    Err(err) => return Err(format!("invalid {TERMEMU_AGENT_PANE_ID}: {err}")),
                }
            }

            let (status, response_body) =
                execute_app_bridge_http_request(&bridge_url, &token, method, &path, body.as_ref())
                    .map_err(|err| err.to_string())?;

            if (200..300).contains(&status) {
                Ok(response_body)
            } else {
                Err(format!("bridge returned HTTP {status}: {response_body}"))
            }
        }
    }
}

// ============================================================================
// Auto-installed built-in Agent Skill (`termemu-app`)
// ============================================================================

/// Returns all standard native agent skill target directories under `home` for `termemu-app`.
pub fn default_termemu_skill_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".omp").join("agent").join("skills").join("termemu-app"),
        home.join(".pi").join("agent").join("skills").join("termemu-app"),
        home.join(".claude").join("skills").join("termemu-app"),
        home.join(".codex").join("skills").join("termemu-app"),
        home.join(".gemini").join("skills").join("termemu-app"),
    ]
}

/// Idempotently writes `SKILL.md` into each skill directory in `dirs` (only writing when missing
/// or content differs). Returns the list of `SKILL.md` file paths that were created or updated.
pub fn sync_termemu_agent_skills_to_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut written = Vec::new();
    for dir in dirs {
        let skill_path = dir.join("SKILL.md");
        if let Ok(existing) = fs::read_to_string(&skill_path)
            && existing == TERMEMU_SKILL_MARKDOWN
        {
            continue;
        }
        if fs::create_dir_all(dir).is_err() {
            continue;
        }
        let tmp_path = dir.join(format!(".SKILL.md.{}.tmp", Uuid::new_v4()));
        let write_ok = if fs::write(&tmp_path, TERMEMU_SKILL_MARKDOWN).is_ok() {
            if fs::rename(&tmp_path, &skill_path).is_ok() {
                true
            } else {
                let _ = fs::remove_file(&tmp_path);
                fs::write(&skill_path, TERMEMU_SKILL_MARKDOWN).is_ok()
            }
        } else {
            false
        };
        if write_ok {
            written.push(skill_path);
        }
    }
    written
}

/// Auto-installs / updates the built-in `termemu-app` agent skill across Emu/OMP, Pi, Claude Code,
/// Codex, and Gemini CLI user skill directories. Safe to call on a background thread at startup.
pub fn sync_termemu_agent_skills() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let dirs = default_termemu_skill_dirs(&home);
    sync_termemu_agent_skills_to_dirs(&dirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kanban::{ExternalIssueRef, IssueSyncProvider};

    fn sample_snapshot() -> AppBridgeStateSnapshot {
        let mut task_linear = KanbanTask::new("Fix auth redirect", "Handle SSO callback properly");
        task_linear.column = TaskColumn::InProgress;
        task_linear.priority = TaskPriority::High;
        task_linear.assignee = Some("Alice".to_string());
        task_linear.labels = vec!["auth".to_string()];
        task_linear.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-1".to_string(),
            key: "AIR-1310".to_string(),
            ..Default::default()
        });

        let mut task_local = KanbanTask::new("Polish onboarding", "Update welcome screen");
        task_local.column = TaskColumn::Todo;
        task_local.priority = TaskPriority::Low;
        task_local.assignee = Some("Bob".to_string());

        AppBridgeStateSnapshot {
            active_space_id: "space-1".to_string(),
            active_space_name: "TermEmu".to_string(),
            cwd: "/tmp/term-emu".to_string(),
            git_branch: Some("main".to_string()),
            active_primary_view: Some("kanban".to_string()),
            spaces: vec![BridgeSpaceSummary {
                id: "space-1".to_string(),
                name: "TermEmu".to_string(),
                cwd: "/tmp/term-emu".to_string(),
                tab_count: 2,
                task_count: 2,
            }],
            open_panes: vec![BridgePaneSummary {
                pane_id: "pane-1".to_string(),
                kind: "terminal".to_string(),
                title: "zsh".to_string(),
                cwd: "/tmp/term-emu".to_string(),
            }],
            tasks: vec![task_linear, task_local],
            inbox_items: vec![
                InboxItem {
                    id: "agent:1".to_string(),
                    source: InboxSource::Agent,
                    key: "EMU".to_string(),
                    title: "Refactor bridge".to_string(),
                    author: Some("TermEmu".to_string()),
                    state: "Running".to_string(),
                    url: String::new(),
                    body: String::new(),
                    checks_summary: None,
                    branch: None,
                    updated_at: None,
                    updated_ms: None,
                    labels: vec![],
                    unread: true,
                    pane_id: None,
                    space_id: None,
                    task_id: None,
                    is_urgent: false,
                },
                InboxItem {
                    id: "notif:1".to_string(),
                    source: InboxSource::Notification,
                    key: "NOTIF".to_string(),
                    title: "Tests passed".to_string(),
                    author: None,
                    state: "Info".to_string(),
                    url: String::new(),
                    body: "0 failures".to_string(),
                    checks_summary: None,
                    branch: None,
                    updated_at: None,
                    updated_ms: None,
                    labels: vec![],
                    unread: true,
                    pane_id: None,
                    space_id: None,
                    task_id: None,
                    is_urgent: false,
                },
            ],
            browser_bridge_url: Some("http://127.0.0.1:43210".to_string()),
            notes: vec!["architecture.md".to_string()],
            designs: vec![BridgeDesignSummary {
                id: "landing".to_string(),
                title: "Landing".to_string(),
                artboards: vec![("home".to_string(), "Home".to_string(), DesignViewport::Desktop)],
            }],
            whiteboards: vec!["system-flow".to_string()],
            bookmarks: vec![BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Local Dev".to_string(),
                url: "http://localhost:3000".to_string(),
                folder: "Dev".to_string(),
                pinned_to_bar: true,
                created_ms: 1,
            }],
        }
    }

    #[test]
    fn health_is_unauthenticated_and_routes_enforce_bearer_token() {
        let state = sample_snapshot();
        let mut cmds = Vec::new();

        let (status, body) =
            handle_app_bridge_request("GET", "/health", None, b"", "secret-tok", &state, &mut cmds);
        assert_eq!(status, 200);
        assert_eq!(body["ok"], true);

        let (status_missing, _) =
            handle_app_bridge_request("GET", "/state", None, b"", "secret-tok", &state, &mut cmds);
        assert_eq!(status_missing, 401);

        let (status_wrong, _) = handle_app_bridge_request(
            "GET",
            "/state",
            Some("Bearer wrong-tok"),
            b"",
            "secret-tok",
            &state,
            &mut cmds,
        );
        assert_eq!(status_wrong, 401);

        // Plain token without "Bearer " prefix must also be rejected
        let (status_raw, _) = handle_app_bridge_request(
            "GET",
            "/state",
            Some("secret-tok"),
            b"",
            "secret-tok",
            &state,
            &mut cmds,
        );
        assert_eq!(status_raw, 401);

        let (status_ok, state_json) = handle_app_bridge_request(
            "GET",
            "/state",
            Some("Bearer secret-tok"),
            b"",
            "secret-tok",
            &state,
            &mut cmds,
        );
        assert_eq!(status_ok, 200);
        assert_eq!(state_json["active_space_name"], "TermEmu");
        assert_eq!(state_json["tasks"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn in_memory_routes_cover_all_surfaces_and_filters() {
        let state = sample_snapshot();
        let auth = Some("Bearer tok-123");
        let mut cmds = Vec::new();

        // Navigate
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/navigate",
            auth,
            br#"{"target":"kanban"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::Navigate {
                target: "kanban".to_string()
            })
        );

        // Kanban GET with filters
        let (s, body) = handle_app_bridge_request(
            "GET",
            "/kanban/tasks?column=in_progress&assignee=alice&search=AIR-1310",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(body["tasks"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["tasks"][0]["title"], "Fix auth redirect");

        // Kanban POST create
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/kanban/tasks",
            auth,
            br#"{"title":"Ship bridge","description":"Wire CLI","column":"review","priority":"urgent","assignee":"Justin","labels":["agent","bridge"]}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::KanbanCreate {
                title: "Ship bridge".to_string(),
                description: "Wire CLI".to_string(),
                column: TaskColumn::Review,
                priority: TaskPriority::Urgent,
                assignee: Some("Justin".to_string()),
                labels: vec!["agent".to_string(), "bridge".to_string()],
            })
        );

        // Kanban POST update
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/kanban/tasks/update",
            auth,
            br#"{"task_id":"AIR-1310","column":"done","priority":"low"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::KanbanUpdate {
                task_id: "AIR-1310".to_string(),
                column: Some(TaskColumn::Done),
                priority: Some(TaskPriority::Low),
                title: None,
                description: None,
                assignee: None,
            })
        );

        // Kanban sync
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/kanban/sync",
            auth,
            b"{}",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(cmds.last(), Some(&AppBridgeCommand::KanbanSync));

        // Inbox GET with source filter
        let (s, body) = handle_app_bridge_request(
            "GET",
            "/inbox?source=agent",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(body["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["items"][0]["key"], "EMU");

        // Inbox notify
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/inbox/notify",
            auth,
            br#"{"title":"CI Failed","body":"clippy warning","is_error":true}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::Notify {
                title: "CI Failed".to_string(),
                body: "clippy warning".to_string(),
                is_error: true,
            })
        );

        // Editor open
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/editor/open",
            auth,
            br#"{"path":"crates/term_core/src/lib.rs","line":42}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::EditorOpen {
                path: PathBuf::from("crates/term_core/src/lib.rs"),
                line: Some(42),
            })
        );

        // Diff open
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/diff/open",
            auth,
            b"{}",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(cmds.last(), Some(&AppBridgeCommand::DiffOpen));

        // Browser bookmarks, open, bookmark add
        let (s, body) = handle_app_bridge_request(
            "GET",
            "/browser/bookmarks",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(body["bookmarks"].as_array().map(Vec::len), Some(1));

        let (s, _) = handle_app_bridge_request(
            "POST",
            "/browser/open",
            auth,
            br#"{"url":"http://localhost:8080"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::BrowserNavigate {
                url: "http://localhost:8080".to_string(),
                pane_id: None,
            })
        );

        let scoped_pane = PaneId::new();
        let scoped_body = format!(
            r#"{{"url":"http://localhost:5173","pane_id":"{}"}}"#,
            scoped_pane.0
        );
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/browser/open",
            auth,
            scoped_body.as_bytes(),
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::BrowserNavigate {
                url: "http://localhost:5173".to_string(),
                pane_id: Some(scoped_pane),
            })
        );

        let (s, _) = handle_app_bridge_request(
            "POST",
            "/browser/bookmark",
            auth,
            br#"{"title":"Docs","url":"https://docs.rs","folder":"Rust","pinned_to_bar":true}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::BrowserBookmarkAdd {
                title: "Docs".to_string(),
                url: "https://docs.rs".to_string(),
                folder: "Rust".to_string(),
                pinned_to_bar: true,
            })
        );

        // Terminal run
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/terminal/run",
            auth,
            br#"{"command":"cargo test","new_tab":true}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::TerminalRun {
                command: "cargo test".to_string(),
                new_tab: true,
            })
        );

        // Whiteboard list & mermaid
        let (s, body) = handle_app_bridge_request(
            "GET",
            "/whiteboard/list",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(body["whiteboards"].as_array().map(Vec::len), Some(1));

        let (s, _) = handle_app_bridge_request(
            "POST",
            "/whiteboard/mermaid",
            auth,
            br#"{"board_name":"Arch","mermaid":"flowchart LR\nA-->B"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::WhiteboardMermaid {
                board_name: Some("Arch".to_string()),
                mermaid: "flowchart LR\nA-->B".to_string(),
            })
        );

        // Notes list & write
        let (s, body) = handle_app_bridge_request(
            "GET",
            "/notes/list",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(body["notes"].as_array().map(Vec::len), Some(1));

        let (s, _) = handle_app_bridge_request(
            "POST",
            "/notes/write",
            auth,
            br##"{"title":"Runbook","content":"# Steps","open":true}"##,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::NoteWrite {
                title: "Runbook".to_string(),
                content: "# Steps".to_string(),
                open: true,
            })
        );
    }

    #[test]
    fn design_requests_preserve_scope_and_reject_invalid_writes() {
        let state = sample_snapshot();
        let mut cmds = Vec::new();
        let mut request = |path: &str, token: Option<&str>, body: &[u8]| {
            handle_app_bridge_request("POST", path, token, body, "test-token", &state, &mut cmds)
        };
        let auth = Some("Bearer test-token");

        assert_eq!(request("/design/list", None, b"{}").0, 401);
        assert_eq!(request("/design/artboard", auth, b"{}").0, 404);
        assert_eq!(request("/design/list", auth, b"{}").0, 202);
        let pane = "aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa";
        let create = json!({
            "pane_id": pane,
            "artboard_title": " Home ",
            "html": "\n<h1>Home</h1>\n",
        });
        assert_eq!(
            request("/design/create", auth, create.to_string().as_bytes()).0,
            202
        );
        let pane_list = json!({ "pane_id": pane });
        assert_eq!(
            request("/design/list", auth, pane_list.to_string().as_bytes()).0,
            202
        );
        for (path, body) in [
            ("/design/list", br#"{"pane_id":"bad"}"#.as_slice()),
            ("/design/list", br#"{"space_id":null}"#),
            (
                "/design/create",
                br#"{"artboard_title":"Home","html":"<h1>Home</h1>","viewport":"phone"}"#,
            ),
            (
                "/design/inspect",
                br#"{"pane_id":"aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa","design_id":"web","artboard_id":"home"}"#,
            ),
            (
                "/design/update",
                br#"{"space_id":"space-1","design_id":"web","artboard_id":"home","revision":1,"html":"<p>Hi</p>"}"#,
            ),
            (
                "/design/update",
                br#"{"space_id":"space-1","design_id":"web","artboard_id":"home","revision":"r1"}"#,
            ),
            (
                "/design/capture",
                br#"{"space_id":"space-1","design_id":"web","artboard_id":"home"}"#,
            ),
        ] {
            let (status, response) = request(path, auth, body);
            assert_eq!(status, 400, "{path}: {response}");
        }

        let [unscoped, scoped_create, scoped_list] = cmds.as_slice() else {
            panic!("only the three valid requests should have been queued");
        };
        assert!(matches!(
            unscoped,
            AppBridgeCommand::Design { space_id, implicit_space: true, pane_id: None, .. } if space_id == "space-1"
        ));
        assert!(matches!(
            scoped_create,
            AppBridgeCommand::Design { space_id, pane_id: Some(id), args, .. }
                if space_id.is_empty() && id.0 == Uuid::parse_str(pane).unwrap()
                    && args["html"] == "\n<h1>Home</h1>\n" && args.get("pane_id").is_none()
        ));
        assert!(matches!(
            scoped_list,
            AppBridgeCommand::Design { space_id, pane_id: Some(_), .. } if space_id.is_empty()
        ));
    }

    #[test]
    fn design_http_waits_for_workspace_and_returns_large_capture_intact() {
        let bridge = TermEmuAppBridge::start().unwrap();
        let url = bridge.endpoint_url.clone();
        let token = bridge.auth_token.clone();
        let client = thread::spawn(move || {
            execute_app_bridge_http_request(
                &url,
                &token,
                "POST",
                "/design/capture",
                Some(&json!({
                    "space_id": "space-2",
                    "design_id": "web",
                    "artboard_id": "home",
                    "revision": "r1",
                })),
            )
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let queued = loop {
            let queued = bridge.drain_commands();
            if !queued.is_empty() {
                break queued;
            }
            assert!(std::time::Instant::now() < deadline, "capture was not queued");
            thread::sleep(Duration::from_millis(1));
        };
        let [AppBridgeCommand::Design {
            request_id,
            space_id,
            action,
            ..
        }] = queued.as_slice()
        else {
            panic!("expected a single capture request");
        };
        assert_eq!(space_id, "space-2");
        assert_eq!(action, "capture");
        bridge.update_snapshot(sample_snapshot());
        let png_base64 = "AAAA".repeat(MAX_APP_BRIDGE_BODY_BYTES / 4 + 1);
        bridge.complete_design(
            request_id,
            200,
            json!({ "png_base64": &png_base64, "width": 1440, "height": 900 }),
        );

        let (status, actual) = client.join().unwrap().unwrap();
        assert_eq!(status, 200);
        let actual: Value = serde_json::from_str(&actual).unwrap();
        assert_eq!(actual["png_base64"].as_str(), Some(png_base64.as_str()));
    }

    #[test]
    fn design_request_that_expires_before_dispatch_does_not_leave_a_write_queued() {
        let request_id = "request-1".to_string();
        let queued = vec![AppBridgeCommand::Design {
            request_id: request_id.clone(),
            space_id: "space".to_string(),
            implicit_space: false,
            pane_id: None,
            action: "update".to_string(),
            args: json!({
                "design_id": "web", "artboard_id": "home", "revision": "r1",
                "html": "<main>New work</main>",
            }),
        }];
        let pending = Mutex::new(vec![AppBridgeCommand::KanbanSync]);
        let responses = DesignResponses::default();
        let (status, _) = await_design_response(
            request_id,
            queued,
            &pending,
            &responses,
            Duration::ZERO,
        );
        assert_eq!(status, 504);
        assert_eq!(*pending.lock(), [AppBridgeCommand::KanbanSync]);
        assert!(responses.lock().is_empty());
    }

    #[test]
    fn find_task_matches_external_key_uuid_and_prefix() {
        let state = sample_snapshot();
        assert_eq!(find_task_index_by_query(&state.tasks, "air-1310"), Some(0));
        let full_id = state.tasks[1].id.to_string();
        assert_eq!(find_task_index_by_query(&state.tasks, &full_id), Some(1));
        assert_eq!(
            find_task_index_by_query(&state.tasks, &full_id[..8]),
            Some(1)
        );
        assert_eq!(find_task_index_by_query(&state.tasks, "missing"), None);
    }

    fn svec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_ctl_args_covers_all_subcommands_help_and_errors() {
        assert!(matches!(
            parse_ctl_args(&svec(&["--help"])),
            Ok(CtlAction::Help(ref h)) if h.contains("term-emu ctl state")
        ));
        assert!(matches!(
            parse_ctl_args(&[]),
            Ok(CtlAction::Help(_))
        ));

        assert_eq!(
            parse_ctl_args(&svec(&["state"])),
            Ok(CtlAction::Request {
                method: "GET",
                path: "/state".to_string(),
                body: None,
            })
        );
        assert_eq!(
            parse_ctl_args(&svec(&["navigate", "design"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/navigate".to_string(),
                body: Some(json!({ "target": "design" })),
            })
        );
        assert_eq!(
            parse_ctl_args(&svec(&[
                "kanban",
                "list",
                "--column",
                "todo",
                "--assignee",
                "Jane Doe",
                "--search",
                "auth"
            ])),
            Ok(CtlAction::Request {
                method: "GET",
                path: "/kanban/tasks?column=todo&assignee=Jane%20Doe&search=auth".to_string(),
                body: None,
            })
        );
        assert!(matches!(
            parse_ctl_args(&svec(&[
                "kanban",
                "create",
                "--title",
                "Task A",
                "--desc",
                "Details",
                "--column",
                "in_progress",
                "--priority",
                "high",
                "--assignee",
                "Sam"
            ])),
            Ok(CtlAction::Request { method: "POST", ref path, body: Some(_) }) if path == "/kanban/tasks"
        ));
        assert!(parse_ctl_args(&svec(&["kanban", "create"])).is_err());

        assert!(matches!(
            parse_ctl_args(&svec(&["kanban", "update", "AIR-1310", "--column", "done"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/kanban/tasks/update"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&["kanban", "sync"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/kanban/sync"
        ));
        assert_eq!(
            parse_ctl_args(&svec(&["inbox", "--source", "pr"])),
            Ok(CtlAction::Request {
                method: "GET",
                path: "/inbox?source=pr".to_string(),
                body: None,
            })
        );
        assert!(matches!(
            parse_ctl_args(&svec(&["notify", "--title", "Done", "--body", "OK", "--error"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/inbox/notify"
        ));
        assert!(parse_ctl_args(&svec(&["notify", "--body", "missing title"])).is_err());

        assert_eq!(
            parse_ctl_args(&svec(&["editor", "open", "src/main.rs", "--line", "12"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/editor/open".to_string(),
                body: Some(json!({ "path": "src/main.rs", "line": 12 })),
            })
        );
        assert!(matches!(
            parse_ctl_args(&svec(&["diff"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/diff/open"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&["browser", "open", "https://example.com"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/browser/open"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&["browser", "bookmarks"])),
            Ok(CtlAction::Request { method: "GET", ref path, .. }) if path == "/browser/bookmarks"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&[
                "browser",
                "bookmark",
                "--title",
                "Example",
                "--url",
                "https://example.com",
                "--folder",
                "Refs"
            ])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/browser/bookmark"
        ));
        assert_eq!(
            parse_ctl_args(&svec(&["terminal", "run", "ls -la", "--new-tab"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/terminal/run".to_string(),
                body: Some(json!({ "command": "ls -la", "new_tab": true })),
            })
        );
        assert_eq!(
            parse_ctl_args(&svec(&["design", "list"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/design/list".to_string(),
                body: Some(json!({})),
            })
        );
        assert_eq!(
            parse_ctl_args(&svec(&[
                "design", "create", "--title", "help", "--design", "App",
                "--viewport", "mobile", "--html", "<div>Hi</div>",
            ])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/design/create".to_string(),
                body: Some(json!({
                    "artboard_title": "help", "design_title": "App",
                    "viewport": "mobile", "html": "<div>Hi</div>",
                })),
            })
        );
        assert!(parse_ctl_args(&svec(&["design", "create", "--title", "Home"])).is_err());

        assert!(matches!(
            parse_ctl_args(&svec(&["whiteboard", "list"])),
            Ok(CtlAction::Request { method: "GET", ref path, .. }) if path == "/whiteboard/list"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&[
                "whiteboard",
                "mermaid",
                "flowchart TD; A-->B",
                "--board",
                "System"
            ])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/whiteboard/mermaid"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&["notes", "list"])),
            Ok(CtlAction::Request { method: "GET", ref path, .. }) if path == "/notes/list"
        ));
        assert!(matches!(
            parse_ctl_args(&svec(&[
                "notes",
                "write",
                "--title",
                "Spec",
                "--content",
                "# Spec",
                "--open"
            ])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/notes/write"
        ));
        assert!(parse_ctl_args(&svec(&["notes", "write", "--title", "Spec"])).is_err());
    }

    #[test]
    fn design_cli_requires_revision_for_capture_and_exclusive_html_input_for_update() {
        let target = [
            "--space-id",
            "space",
            "--design-id",
            "web",
            "--artboard-id",
            "home",
        ];
        let mut capture = svec(&["design", "capture"]);
        capture.extend(svec(&target));
        assert!(parse_ctl_args(&capture).unwrap_err().contains("revision"));
        capture.extend(svec(&["--revision", "r1", "--viewport", "mobile"]));
        assert_eq!(
            parse_ctl_args(&capture),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/design/capture".to_string(),
                body: Some(json!({
                    "space_id": "space", "design_id": "web",
                    "artboard_id": "home", "revision": "r1", "viewport": "mobile",
                })),
            })
        );

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("draft.html");
        let html = "\n<main>Draft</main>\n";
        fs::write(&path, html).unwrap();
        let mut update = svec(&["design", "update"]);
        update.extend(svec(&target));
        update.extend(svec(&["--revision", "r1", "--html-file", path.to_str().unwrap()]));
        assert!(matches!(
            parse_ctl_args(&update),
            Ok(CtlAction::Request { method: "POST", path, body: Some(body) })
                if path == "/design/update" && body["html"] == html
        ));
        update.extend(svec(&["--html", "<p>Other</p>"]));
        assert!(parse_ctl_args(&update).unwrap_err().contains("only one"));
    }

    #[test]
    fn sync_termemu_agent_skills_to_dirs_is_idempotent() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dirs = default_termemu_skill_dirs(tmp.path());
        assert_eq!(dirs.len(), 5);

        let first = sync_termemu_agent_skills_to_dirs(&dirs);
        assert_eq!(first.len(), 5);
        for p in &first {
            let content = fs::read_to_string(p).expect("read skill");
            assert!(content.contains("name: termemu-app"));
            assert!(content.contains("TERMEMU_CLI_PATH"));
        }

        // Second pass must be a no-op (0 files rewritten)
        let second = sync_termemu_agent_skills_to_dirs(&dirs);
        assert!(second.is_empty());

        // Modifying one file causes only that file to be repaired
        fs::write(&first[0], "stale").expect("corrupt skill");
        let third = sync_termemu_agent_skills_to_dirs(&dirs);
        assert_eq!(third, vec![first[0].clone()]);
        assert_eq!(
            fs::read_to_string(&first[0]).expect("repaired"),
            TERMEMU_SKILL_MARKDOWN
        );
    }
}
