use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Built-in agent skill automatically installed into Emu/OMP, Pi, Claude Code, Codex, and Gemini CLI
/// skill directories so every agent running inside TermEmu knows how to inspect and control workspace panes.
pub const TERMEMU_SKILL_MARKDOWN: &str = r###"---
name: termemu-app
description: Control and inspect the running TermEmu workbench (Terminals, Emu, File Explorer, Code Editor, Project Search, Git, and Git Diff) via "$TERMEMU_CLI_PATH" ctl ...
---

# TermEmu App Control (`termemu-app`)

When running inside TermEmu, the environment already defines:
- `$TERMEMU_CLI_PATH` — absolute path to the `term-emu` CLI binary
- `$TERMEMU_BRIDGE_URL` — local loopback control bridge (`http://127.0.0.1:<port>`)
- `$TERMEMU_BRIDGE_TOKEN` — ephemeral per-launch bearer token

Always invoke `"$TERMEMU_CLI_PATH" ctl ...` (returns JSON on stdout, exits 0 on success).

## Commands

- Inspect workspace state (workspaces, open panes, cwd, git branch):
  `"$TERMEMU_CLI_PATH" ctl state`
- Focus or open a workbench surface (`terminal|agent|emu|editor|files|search|git|scm|worktrees|diff|settings`):
  `"$TERMEMU_CLI_PATH" ctl navigate editor`
- Send a workspace notification:
  `"$TERMEMU_CLI_PATH" ctl notify --title "Build Ready" [--body "All tests passed"] [--error]`
- Open a file in Code Editor (optional 1-based line):
  `"$TERMEMU_CLI_PATH" ctl editor open src/main.rs [--line 42]`
- Open Git Diff viewer:
  `"$TERMEMU_CLI_PATH" ctl diff`
- Run a command in the active or a new Terminal tab:
  `"$TERMEMU_CLI_PATH" ctl terminal run "cargo test" [--new-tab]`
"###;

/// Compact summary of a TermEmu Workspace exposed over `TermEmuAppBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeSpaceSummary {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub tab_count: usize,
}

/// Compact summary of an open pane in the active Workspace exposed over `TermEmuAppBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgePaneSummary {
    pub pane_id: String,
    pub kind: String,
    pub title: String,
    pub cwd: String,
}

/// Live semantic snapshot of the TermEmu workbench updated by `WorkspaceView`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppBridgeStateSnapshot {
    pub active_space_id: String,
    pub active_space_name: String,
    pub cwd: String,
    pub git_branch: Option<String>,
    pub spaces: Vec<BridgeSpaceSummary>,
    pub open_panes: Vec<BridgePaneSummary>,
}

/// Actionable command queued by an agent or `term-emu ctl` into `WorkspaceView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AppBridgeCommand {
    Navigate {
        target: String,
    },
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
    TerminalRun {
        command: String,
        new_tab: bool,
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
        let shutdown = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let token_bg = auth_token.clone();
        let cmds_bg = Arc::clone(&pending_commands);
        let shutdown_bg = Arc::clone(&shutdown);

        thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&state_bg);
                        let tok = token_bg.clone();
                        let cmds = Arc::clone(&cmds_bg);
                        thread::spawn(move || {
                            let _ = handle_tcp_connection(stream, &st, &tok, &cmds);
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

    /// Updates the fast in-memory workspace state snapshot.
    pub fn update_live_state(
        &self,
        active_space_id: String,
        active_space_name: String,
        cwd: String,
        git_branch: Option<String>,
        spaces: Vec<BridgeSpaceSummary>,
        open_panes: Vec<BridgePaneSummary>,
    ) {
        let mut guard = self.state.lock();
        guard.active_space_id = active_space_id;
        guard.active_space_name = active_space_name;
        guard.cwd = cwd;
        guard.git_branch = git_branch;
        guard.spaces = spaces;
        guard.open_panes = open_panes;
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
}

impl Drop for TermEmuAppBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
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

/// Pure, socket-free HTTP request router for `TermEmuAppBridge`.
/// Used directly by the TCP server and unit-tested in-memory without touching sockets.
pub fn handle_app_bridge_request(
    method: &str,
    raw_target: &str,
    auth_header: Option<&str>,
    body: &[u8],
    expected_token: &str,
    state: &AppBridgeStateSnapshot,
    pending_commands: &mut Vec<AppBridgeCommand>,
) -> (u16, Value) {
    let path = raw_target.split_once('?').map_or(raw_target, |(p, _)| p);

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
                    | "emu"
                    | "editor"
                    | "code_editor"
                    | "diff"
                    | "search"
                    | "scm"
                    | "git"
                    | "worktrees"
                    | "files"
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
            (
                200,
                json!({ "ok": true, "queued": "navigate", "target": normalized }),
            )
        }

        ("POST", "/notify" | "/inbox/notify") => {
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
) -> Result<()> {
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

    let snapshot = state.lock().clone();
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
    if !queued.is_empty() {
        pending_commands.lock().extend(queued);
    }

    write_http_json(&mut stream, status, &payload)?;
    Ok(())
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
        "",
        "Usage:",
        "  term-emu ctl state",
        "  term-emu ctl navigate <terminal|agent|emu|editor|files|search|git|scm|worktrees|diff|settings>",
        "  term-emu ctl notify --title \"...\" [--body \"...\"] [--error]",
        "  term-emu ctl editor open <path> [--line N]",
        "  term-emu ctl diff",
        "  term-emu ctl terminal run \"<cmd>\" [--new-tab]",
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
    if args.is_empty() || args.iter().any(is_help) {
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

        "notify" => parse_notify_ctl(rest),
        "editor" => parse_editor_ctl(rest),
        "diff" => Ok(CtlAction::Request {
            method: "POST",
            path: "/diff/open".to_string(),
            body: Some(json!({})),
        }),
        "terminal" => parse_terminal_ctl(rest),

        other => Err(format!(
            "unknown subcommand '{other}'. Run `term-emu ctl --help` for usage."
        )),
    }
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
        path: "/notify".to_string(),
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

fn parse_loopback_bridge_addr(bridge_url: &str) -> Result<SocketAddr> {
    let trimmed = bridge_url.trim().trim_end_matches('/');
    let without_scheme = trimmed.strip_prefix("http://").unwrap_or(trimmed);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    let addr: SocketAddr = authority.parse().map_err(|_| {
        anyhow!(
            "invalid {TERMEMU_BRIDGE_URL} '{bridge_url}' (expected http://127.0.0.1:<port>)"
        )
    })?;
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
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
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

    let mut resp_bytes = Vec::new();
    if let Some(len) = content_length {
        if len > MAX_APP_BRIDGE_BODY_BYTES {
            return Err(anyhow!(
                "TermEmu app bridge response exceeds {MAX_APP_BRIDGE_BODY_BYTES} bytes"
            ));
        }
        resp_bytes.resize(len, 0);
        reader.read_exact(&mut resp_bytes)?;
    } else {
        reader
            .take((MAX_APP_BRIDGE_BODY_BYTES + 1) as u64)
            .read_to_end(&mut resp_bytes)?;
        if resp_bytes.len() > MAX_APP_BRIDGE_BODY_BYTES {
            return Err(anyhow!(
                "TermEmu app bridge response exceeds {MAX_APP_BRIDGE_BODY_BYTES} bytes"
            ));
        }
    }
    let resp_text =
        String::from_utf8(resp_bytes).context("TermEmu app bridge response is not UTF-8")?;
    Ok((status_code, resp_text))
}

/// Entrypoint for `term-emu ctl ...`. Reads `TERMEMU_BRIDGE_URL` and `TERMEMU_BRIDGE_TOKEN` from
/// the environment, executes the loopback HTTP/1.1 request, and returns the JSON response body.
pub fn run_app_bridge_ctl_cli(args: &[String]) -> Result<String, String> {
    let action = parse_ctl_args(args)?;
    match action {
        CtlAction::Help(text) => Ok(text),
        CtlAction::Request { method, path, body } => {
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

    fn sample_snapshot() -> AppBridgeStateSnapshot {
        AppBridgeStateSnapshot {
            active_space_id: "space-1".to_string(),
            active_space_name: "TermEmu".to_string(),
            cwd: "/tmp/term-emu".to_string(),
            git_branch: Some("main".to_string()),
            spaces: vec![BridgeSpaceSummary {
                id: "space-1".to_string(),
                name: "TermEmu".to_string(),
                cwd: "/tmp/term-emu".to_string(),
                tab_count: 2,
            }],
            open_panes: vec![BridgePaneSummary {
                pane_id: "pane-1".to_string(),
                kind: "terminal".to_string(),
                title: "zsh".to_string(),
                cwd: "/tmp/term-emu".to_string(),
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
        assert_eq!(state_json["spaces"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn in_memory_routes_cover_core_surfaces_and_reject_removed_ones() {
        let state = sample_snapshot();
        let auth = Some("Bearer tok-123");
        let mut cmds = Vec::new();

        let (s, _) = handle_app_bridge_request(
            "POST",
            "/navigate",
            auth,
            br#"{"target":"git"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 200);
        assert_eq!(
            cmds.last(),
            Some(&AppBridgeCommand::Navigate {
                target: "git".to_string()
            })
        );

        // Removed targets return 400
        let (s, _) = handle_app_bridge_request(
            "POST",
            "/navigate",
            auth,
            br#"{"target":"kanban"}"#,
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 400);

        // Notify works on /notify and legacy /inbox/notify alias
        for route in ["/notify", "/inbox/notify"] {
            let (s, _) = handle_app_bridge_request(
                "POST",
                route,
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
        }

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

        // Removed routes return 404
        let (s, _) = handle_app_bridge_request(
            "GET",
            "/kanban/tasks",
            auth,
            b"",
            "tok-123",
            &state,
            &mut cmds,
        );
        assert_eq!(s, 404);
    }

    fn svec(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parse_ctl_args_covers_core_subcommands_help_and_errors() {
        assert!(matches!(
            parse_ctl_args(&svec(&["--help"])),
            Ok(CtlAction::Help(ref h)) if h.contains("term-emu ctl state")
        ));
        assert!(matches!(parse_ctl_args(&[]), Ok(CtlAction::Help(_))));

        assert_eq!(
            parse_ctl_args(&svec(&["state"])),
            Ok(CtlAction::Request {
                method: "GET",
                path: "/state".to_string(),
                body: None,
            })
        );
        assert_eq!(
            parse_ctl_args(&svec(&["navigate", "editor"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/navigate".to_string(),
                body: Some(json!({ "target": "editor" })),
            })
        );
        assert!(matches!(
            parse_ctl_args(&svec(&["notify", "--title", "Done", "--body", "OK", "--error"])),
            Ok(CtlAction::Request { method: "POST", ref path, .. }) if path == "/notify"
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
        assert_eq!(
            parse_ctl_args(&svec(&["terminal", "run", "ls -la", "--new-tab"])),
            Ok(CtlAction::Request {
                method: "POST",
                path: "/terminal/run".to_string(),
                body: Some(json!({ "command": "ls -la", "new_tab": true })),
            })
        );
        assert!(parse_ctl_args(&svec(&["kanban", "list"])).is_err());
        assert!(parse_ctl_args(&svec(&["browser", "open", "https://example.com"])).is_err());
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

        let second = sync_termemu_agent_skills_to_dirs(&dirs);
        assert!(second.is_empty());

        fs::write(&first[0], "stale").expect("corrupt skill");
        let third = sync_termemu_agent_skills_to_dirs(&dirs);
        assert_eq!(third, vec![first[0].clone()]);
        assert_eq!(
            fs::read_to_string(&first[0]).expect("repaired"),
            TERMEMU_SKILL_MARKDOWN
        );
    }
}
