use crate::agent::{McpConfigScope, McpServerEntry, McpTransport};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub const BROWSER_MCP_SERVER_NAME: &str = "termemu-browser";
pub const DEFAULT_BROWSER_URL: &str = "https://op.tngl.io/meridian/";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserPlacement {
    #[default]
    Pane,
    Pip,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BrowserCommand {
    Open {
        #[serde(default)]
        url: String,
        #[serde(default)]
        mode: BrowserPlacement,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Navigate {
        url: String,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Snapshot {
        #[serde(default)]
        pane_id: Option<String>,
        #[serde(default)]
        max_chars: Option<usize>,
    },
    Eval {
        script: String,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Click {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Type {
        selector: String,
        text: String,
        #[serde(default)]
        clear: Option<bool>,
        #[serde(default)]
        submit: Option<bool>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Scroll {
        #[serde(default)]
        dx: Option<f64>,
        #[serde(default)]
        dy: Option<f64>,
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Back {
        #[serde(default)]
        pane_id: Option<String>,
    },
    Forward {
        #[serde(default)]
        pane_id: Option<String>,
    },
    Reload {
        #[serde(default)]
        pane_id: Option<String>,
    },
    SetMode {
        mode: String,
        #[serde(default)]
        pane_id: Option<String>,
    },
    List,
    Close {
        #[serde(default)]
        pane_id: Option<String>,
    },
    Screenshot {
        #[serde(default)]
        pane_id: Option<String>,
        #[serde(default)]
        full_page: Option<bool>,
    },
    Press {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    SelectOption {
        selector: String,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    WaitForSelector {
        selector: String,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    Console {
        #[serde(default)]
        pane_id: Option<String>,
        #[serde(default)]
        clear: Option<bool>,
        #[serde(default)]
        level: Option<String>,
    },
    Batch {
        steps: Vec<emu_protocol::termemu_ipc::BrowserBatchStep>,
        #[serde(default)]
        pane_id: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl BrowserResponse {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrowserPaneSummary {
    pub pane_id: String,
    pub url: String,
    pub title: String,
    pub mode: BrowserPlacement,
    pub loading: bool,
}

pub struct BrowserIpcRequest {
    pub command: BrowserCommand,
    pub caller_pane_id: Option<String>,
    pub caller_tab_id: Option<String>,
    pub reply_tx: mpsc::Sender<BrowserResponse>,
}

pub struct BrowserIpcGuard {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl BrowserIpcGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for BrowserIpcGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.path);
        let _ = fs::remove_file(&self.path);
    }
}

pub fn default_browser_socket_path() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("TERMEMU_BROWSER_SOCK") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    dirs::data_dir().map(|base| base.join("term-emu").join("browser.sock"))
}

/// Normalizes user/agent URL input (`localhost:3000`, `example.com`, `https://...`, or search query).
pub fn normalize_browser_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_BROWSER_URL.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("about:")
        || lower.starts_with("data:")
    {
        return trimmed.to_string();
    }
    if lower == "localhost"
        || lower.starts_with("localhost:")
        || lower.starts_with("localhost/")
        || lower.starts_with("127.0.0.1")
        || lower.starts_with("0.0.0.0")
        || lower.starts_with("[::1]")
    {
        return format!("http://{trimmed}");
    }
    if !trimmed.contains(char::is_whitespace) && trimmed.contains('.') {
        return format!("https://{trimmed}");
    }
    format!(
        "https://duckduckgo.com/?q={}",
        percent_encode_query(trimmed)
    )
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 12);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Short human-friendly label for a browser URL (used in tab/pane headers before title loads).
pub fn display_label_for_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return "Browser".to_string();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or(without_scheme)
        .strip_prefix("www.")
        .unwrap_or_else(|| without_scheme.split('/').next().unwrap_or(without_scheme));
    if host.is_empty() {
        "Browser".to_string()
    } else {
        host.to_string()
    }
}

/// Builds the built-in `termemu-browser` stdio MCP server entry that launches `term-emu browser-mcp`.
pub fn build_builtin_browser_mcp_server() -> Option<McpServerEntry> {
    build_builtin_browser_mcp_server_for_pane(None)
}

/// Builds the built-in `termemu-browser` stdio MCP server entry bound to a specific agent pane
/// via `--caller-pane-id` so background agents always target their own tab even if an agent host
/// scrubs `TERMEMU_PANE_ID` from child MCP server environments.
pub fn build_builtin_browser_mcp_server_for_pane(
    caller_pane_id: Option<&str>,
) -> Option<McpServerEntry> {
    let exe = std::env::current_exe().ok()?;
    let mut args = vec!["browser-mcp".to_string()];
    if let Some(pid) = caller_pane_id.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--caller-pane-id".to_string());
        args.push(pid.to_string());
    }
    Some(McpServerEntry {
        name: BROWSER_MCP_SERVER_NAME.to_string(),
        source: "TermEmu Built-in Browser".to_string(),
        scope: McpConfigScope::Custom,
        transport: McpTransport::Stdio {
            command: exe.to_string_lossy().into_owned(),
            args,
        },
        enabled: true,
    })
}

/// Starts a bidirectional Unix domain socket server for browser automation commands.
/// Each client writes one JSON `BrowserCommand` line and receives one JSON `BrowserResponse` line.
pub fn start_browser_ipc_server<F>(socket_path: PathBuf, on_request: F) -> Result<BrowserIpcGuard>
where
    F: Fn(BrowserIpcRequest) + Send + Sync + 'static,
{
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create browser socket dir {}", parent.display()))?;
    }
    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }
    let listener = UnixListener::bind(&socket_path)
        .with_context(|| format!("failed to bind browser socket {}", socket_path.display()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let callback = Arc::new(on_request);

    thread::Builder::new()
        .name("termemu-browser-sock".to_string())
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
                    handle_browser_ipc_client(stream, cb);
                });
            }
        })
        .context("failed to spawn browser IPC listener thread")?;

    Ok(BrowserIpcGuard {
        path: socket_path,
        stop,
    })
}

fn handle_browser_ipc_client<F>(mut stream: UnixStream, on_request: Arc<F>)
where
    F: Fn(BrowserIpcRequest) + Send + Sync + 'static,
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return;
        }
    }

    let response = match parse_browser_ipc_line(line.trim()) {
        Ok((command, caller_pane_id, caller_tab_id)) => {
            let (tx, rx) = mpsc::channel();
            on_request(BrowserIpcRequest {
                command,
                caller_pane_id,
                caller_tab_id,
                reply_tx: tx,
            });
            match rx.recv_timeout(Duration::from_secs(30)) {
                Ok(resp) => resp,
                Err(_) => BrowserResponse::err("Browser command timed out after 30s"),
            }
        }
        Err(err) => BrowserResponse::err(format!("Invalid browser command: {err}")),
    };

    if let Ok(encoded) = serde_json::to_string(&response) {
        let _ = stream.write_all(encoded.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn encode_browser_ipc_line(
    command: &BrowserCommand,
    caller_pane_id: Option<&str>,
    caller_tab_id: Option<&str>,
) -> Result<String> {
    let mut val = serde_json::to_value(command)?;
    if let Some(obj) = val.as_object_mut() {
        if let Some(pid) = caller_pane_id.map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("_caller_pane_id".into(), Value::String(pid.to_string()));
        }
        if let Some(tid) = caller_tab_id.map(str::trim).filter(|s| !s.is_empty()) {
            obj.insert("_caller_tab_id".into(), Value::String(tid.to_string()));
        }
    }
    Ok(serde_json::to_string(&val)?)
}

fn parse_browser_ipc_line(
    raw: &str,
) -> Result<(BrowserCommand, Option<String>, Option<String>), serde_json::Error> {
    let mut val: Value = serde_json::from_str(raw)?;
    let (caller_pane_id, caller_tab_id) = if let Some(obj) = val.as_object_mut() {
        let pid = obj
            .remove("_caller_pane_id")
            .and_then(|v| v.as_str().map(str::to_string));
        let tid = obj
            .remove("_caller_tab_id")
            .and_then(|v| v.as_str().map(str::to_string));
        (pid, tid)
    } else {
        (None, None)
    };
    let command: BrowserCommand = serde_json::from_value(val)?;
    Ok((command, caller_pane_id, caller_tab_id))
}

/// Sends a single `BrowserCommand` to a running TermEmu instance and awaits its `BrowserResponse`.
/// Automatically attaches `TERMEMU_PANE_ID` / `TERMEMU_TAB_ID` from the caller's environment so
/// background agents target their own tab instead of whichever tab the user is currently viewing.
pub fn send_browser_command(socket_path: &Path, command: &BrowserCommand) -> Result<BrowserResponse> {
    send_browser_command_with_caller(socket_path, command, None, None)
}

/// Sends a single `BrowserCommand` with optional explicit caller pane/tab IDs (falling back to
/// `TERMEMU_PANE_ID` / `TERMEMU_TAB_ID` from the environment when omitted).
pub fn send_browser_command_with_caller(
    socket_path: &Path,
    command: &BrowserCommand,
    explicit_caller_pane_id: Option<&str>,
    explicit_caller_tab_id: Option<&str>,
) -> Result<BrowserResponse> {
    let mut stream = UnixStream::connect(socket_path).with_context(|| {
        format!(
            "TermEmu browser socket not reachable at {} (is TermEmu running?)",
            socket_path.display()
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(35)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let env_pane = std::env::var("TERMEMU_PANE_ID").ok();
    let env_tab = std::env::var("TERMEMU_TAB_ID").ok();
    let caller_pane = explicit_caller_pane_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(env_pane.as_deref());
    let caller_tab = explicit_caller_tab_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(env_tab.as_deref());
    let encoded = encode_browser_ipc_line(command, caller_pane, caller_tab)?;
    stream.write_all(encoded.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let mut resp_line = String::new();
    let mut reader = BufReader::new(&stream);
    reader
        .read_line(&mut resp_line)
        .context("failed to read response from TermEmu browser socket")?;
    let trimmed = resp_line.trim();
    if trimmed.is_empty() {
        return Ok(BrowserResponse::err("Empty response from TermEmu browser"));
    }
    let resp: BrowserResponse =
        serde_json::from_str(trimmed).context("malformed response from TermEmu browser socket")?;
    Ok(resp)
}

/// Returns the MCP tool manifest advertised by `termemu-browser`.
pub fn browser_mcp_tools_manifest() -> Value {
    json!([
        {
            "name": "browser_open",
            "description": "Open a URL in TermEmu's built-in browser pane (split alongside the agent) or as a floating Picture-in-Picture (pip) overlay window in the bottom-right corner.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "URL to open (e.g. http://localhost:3000 or https://example.com)" },
                    "mode": { "type": "string", "enum": ["pane", "pip"], "description": "Placement: 'pane' for a split pane (default) or 'pip' for a floating bottom-right overlay window" },
                    "pane_id": { "type": "string", "description": "Optional existing browser pane ID to reuse" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "browser_navigate",
            "description": "Navigate the active (or specified) built-in browser pane to a URL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Target URL" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "browser_snapshot",
            "description": "Inspect the live page in TermEmu's built-in browser: returns title, URL, scroll position, visible text excerpt, and interactive elements (links, buttons, inputs) with CSS selectors.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" },
                    "max_chars": { "type": "integer", "description": "Max visible text characters to return (default 4000)" }
                }
            }
        },
        {
            "name": "browser_click",
            "description": "Click an element in TermEmu's built-in browser by CSS selector or visible text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector to click" },
                    "text": { "type": "string", "description": "Visible button/link text to match if selector is omitted" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                }
            }
        },
        {
            "name": "browser_type",
            "description": "Type text into an input, textarea, or contenteditable element in TermEmu's built-in browser.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector for the input element" },
                    "text": { "type": "string", "description": "Text to enter" },
                    "clear": { "type": "boolean", "description": "Clear existing value first (default true)" },
                    "submit": { "type": "boolean", "description": "Press Enter / submit form after typing (default false)" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["selector", "text"]
            }
        },
        {
            "name": "browser_eval",
            "description": "Evaluate JavaScript inside TermEmu's built-in browser and return the JSON-serializable result (supports async expressions/Promises).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": { "type": "string", "description": "JavaScript expression or body to evaluate" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["script"]
            }
        },
        {
            "name": "browser_scroll",
            "description": "Scroll the page or a specific scrollable container in TermEmu's built-in browser.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "dx": { "type": "number", "description": "Horizontal pixels to scroll (default 0)" },
                    "dy": { "type": "number", "description": "Vertical pixels to scroll (e.g. 500 down, -500 up)" },
                    "selector": { "type": "string", "description": "Optional CSS selector of scrollable container" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                }
            }
        },
        {
            "name": "browser_history",
            "description": "Navigate browser history: 'back', 'forward', or 'reload'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["back", "forward", "reload"] },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "browser_set_mode",
            "description": "Switch a built-in browser pane between tiled split ('pane'), floating bottom-right Picture-in-Picture overlay ('pip'), or 'close'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["pane", "pip", "close"] },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["mode"]
            }
        },
        {
            "name": "browser_list",
            "description": "List all open TermEmu built-in browser panes (IDs, URLs, titles, tiled vs PiP mode).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "browser_screenshot",
            "description": "Capture a PNG screenshot of TermEmu's native WKWebView browser pane (returns dimensions, temp file path, and base64 PNG).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" },
                    "full_page": { "type": "boolean", "description": "Capture full page if supported (default false)" }
                }
            }
        },
        {
            "name": "browser_press",
            "description": "Dispatch a keyboard key press (Enter, Escape, Tab, ArrowDown, etc.) with optional modifiers (Shift, Control, Alt, Meta) to the active element or a selector.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "KeyboardEvent.key value (e.g. Enter, Escape, Tab, ArrowDown, a)" },
                    "modifiers": { "type": "array", "items": { "type": "string" }, "description": "Optional modifiers: Shift, Control, Alt, Meta" },
                    "selector": { "type": "string", "description": "Optional CSS selector to focus before dispatching key" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["key"]
            }
        },
        {
            "name": "browser_select_option",
            "description": "Select an option in an HTML <select> element by value, visible label, or 0-based index.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector for the <select> element" },
                    "value": { "type": "string", "description": "Option value attribute" },
                    "label": { "type": "string", "description": "Option visible text label" },
                    "index": { "type": "integer", "description": "0-based option index" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["selector"]
            }
        },
        {
            "name": "browser_wait_for_selector",
            "description": "Poll the DOM until a CSS selector reaches a target state ('attached', 'visible', or 'hidden') within timeout_ms (default 5000, max 25000).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": { "type": "string", "description": "CSS selector to wait for" },
                    "state": { "type": "string", "enum": ["attached", "visible", "hidden"], "description": "Desired state (default 'visible')" },
                    "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (default 5000, max 25000)" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["selector"]
            }
        },
        {
            "name": "browser_console",
            "description": "Read captured console logs (log, info, warn, error) and uncaught page exceptions from TermEmu's built-in browser.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" },
                    "clear": { "type": "boolean", "description": "Clear the ring buffer after reading (default false)" },
                    "level": { "type": "string", "enum": ["all", "log", "info", "warn", "error"], "description": "Optional level filter" }
                }
            }
        },
        {
            "name": "browser_batch",
            "description": "Execute a sequence of browser steps (click, type, press, select_option, scroll, wait_for_selector, snapshot, eval) in one round-trip, stopping on first error.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "steps": { "type": "array", "description": "Ordered list of browser step objects with an 'op' field" },
                    "pane_id": { "type": "string", "description": "Optional browser pane ID" }
                },
                "required": ["steps"]
            }
        }
    ])
}

/// Maps an MCP `tools/call` invocation (`name`, `arguments`) to a `BrowserCommand`.
pub fn parse_mcp_tool_call(name: &str, args: &Value) -> Result<BrowserCommand, String> {
    let opt_str = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let pane_id = opt_str("pane_id");
    match name {
        "browser_open" => {
            let url = opt_str("url").unwrap_or_else(|| DEFAULT_BROWSER_URL.to_string());
            let mode = match opt_str("mode").as_deref() {
                Some("pip") => BrowserPlacement::Pip,
                _ => BrowserPlacement::Pane,
            };
            Ok(BrowserCommand::Open { url, mode, pane_id })
        }
        "browser_navigate" => {
            let url = opt_str("url").ok_or_else(|| "missing required argument 'url'".to_string())?;
            Ok(BrowserCommand::Navigate { url, pane_id })
        }
        "browser_snapshot" => {
            let max_chars = args.get("max_chars").and_then(Value::as_u64).map(|v| v as usize);
            Ok(BrowserCommand::Snapshot { pane_id, max_chars })
        }
        "browser_click" => {
            let selector = opt_str("selector");
            let text = opt_str("text");
            if selector.is_none() && text.is_none() {
                return Err("provide either 'selector' or 'text'".to_string());
            }
            Ok(BrowserCommand::Click {
                selector,
                text,
                pane_id,
            })
        }
        "browser_type" => {
            let selector = opt_str("selector")
                .ok_or_else(|| "missing required argument 'selector'".to_string())?;
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required argument 'text'".to_string())?
                .to_string();
            let clear = args.get("clear").and_then(Value::as_bool);
            let submit = args.get("submit").and_then(Value::as_bool);
            Ok(BrowserCommand::Type {
                selector,
                text,
                clear,
                submit,
                pane_id,
            })
        }
        "browser_eval" => {
            let script = args
                .get("script")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required argument 'script'".to_string())?
                .to_string();
            Ok(BrowserCommand::Eval { script, pane_id })
        }
        "browser_scroll" => {
            let dx = args.get("dx").and_then(Value::as_f64);
            let dy = args.get("dy").and_then(Value::as_f64);
            let selector = opt_str("selector");
            Ok(BrowserCommand::Scroll {
                dx,
                dy,
                selector,
                pane_id,
            })
        }
        "browser_history" => {
            let action = opt_str("action")
                .ok_or_else(|| "missing required argument 'action'".to_string())?;
            match action.as_str() {
                "back" => Ok(BrowserCommand::Back { pane_id }),
                "forward" => Ok(BrowserCommand::Forward { pane_id }),
                "reload" => Ok(BrowserCommand::Reload { pane_id }),
                other => Err(format!("unknown history action '{other}'")),
            }
        }
        "browser_set_mode" => {
            let mode =
                opt_str("mode").ok_or_else(|| "missing required argument 'mode'".to_string())?;
            if mode == "close" {
                Ok(BrowserCommand::Close { pane_id })
            } else {
                Ok(BrowserCommand::SetMode { mode, pane_id })
            }
        }
        "browser_list" => Ok(BrowserCommand::List),
        "browser_screenshot" => Ok(BrowserCommand::Screenshot {
            pane_id,
            full_page: args.get("full_page").and_then(Value::as_bool),
        }),
        "browser_press" => {
            let key = opt_str("key").ok_or_else(|| "missing required argument 'key'".to_string())?;
            let modifiers = args
                .get("modifiers")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Ok(BrowserCommand::Press {
                key,
                modifiers,
                selector: opt_str("selector"),
                pane_id,
            })
        }
        "browser_select_option" => {
            let selector = opt_str("selector")
                .ok_or_else(|| "missing required argument 'selector'".to_string())?;
            Ok(BrowserCommand::SelectOption {
                selector,
                value: opt_str("value"),
                label: opt_str("label"),
                index: args.get("index").and_then(Value::as_u64).map(|v| v as usize),
                pane_id,
            })
        }
        "browser_wait_for_selector" => {
            let selector = opt_str("selector")
                .ok_or_else(|| "missing required argument 'selector'".to_string())?;
            Ok(BrowserCommand::WaitForSelector {
                selector,
                state: opt_str("state"),
                timeout_ms: args.get("timeout_ms").and_then(Value::as_u64),
                pane_id,
            })
        }
        "browser_console" => Ok(BrowserCommand::Console {
            pane_id,
            clear: args.get("clear").and_then(Value::as_bool),
            level: opt_str("level"),
        }),
        "browser_batch" => {
            let steps_val = args
                .get("steps")
                .ok_or_else(|| "missing required argument 'steps'".to_string())?;
            let steps: Vec<emu_protocol::termemu_ipc::BrowserBatchStep> =
                serde_json::from_value(steps_val.clone())
                    .map_err(|e| format!("invalid 'steps' array: {e}"))?;
            Ok(BrowserCommand::Batch { steps, pane_id })
        }
        other => Err(format!("unknown browser tool '{other}'")),
    }
}

/// Runs the built-in MCP JSON-RPC 2.0 stdio server (`term-emu browser-mcp`).
pub fn run_browser_mcp_stdio(socket_path: PathBuf) {
    run_browser_mcp_stdio_with_caller(socket_path, None, None);
}

/// Runs the built-in MCP JSON-RPC 2.0 stdio server bound to optional caller pane/tab IDs.
pub fn run_browser_mcp_stdio_with_caller(
    socket_path: PathBuf,
    caller_pane_id: Option<String>,
    caller_tab_id: Option<String>,
) {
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

        // JSON-RPC notifications have no `id` and expect no reply.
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
                            "name": BROWSER_MCP_SERVER_NAME,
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
                    "tools": browser_mcp_tools_manifest()
                }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let tool_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let call_res = match parse_mcp_tool_call(tool_name, &tool_args) {
                    Ok(cmd) => match send_browser_command_with_caller(
                        &socket_path,
                        &cmd,
                        caller_pane_id.as_deref(),
                        caller_tab_id.as_deref(),
                    ) {
                        Ok(resp) if resp.ok => {
                            let body = resp
                                .data
                                .map(|d| serde_json::to_string_pretty(&d).unwrap_or_else(|_| d.to_string()))
                                .unwrap_or_else(|| "ok".to_string());
                            json!({
                                "content": [{ "type": "text", "text": body }],
                                "isError": false
                            })
                        }
                        Ok(resp) => {
                            let err = resp.error.unwrap_or_else(|| "browser command failed".to_string());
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
    fn normalizes_urls_and_queries() {
        assert_eq!(normalize_browser_url("localhost:3000"), "http://localhost:3000");
        assert_eq!(normalize_browser_url("127.0.0.1:8080/api"), "http://127.0.0.1:8080/api");
        assert_eq!(normalize_browser_url("op.tngl.io/meridian/"), "https://op.tngl.io/meridian/");
        assert_eq!(normalize_browser_url("https://gpui.rs"), "https://gpui.rs");
        assert_eq!(
            normalize_browser_url("rust gpui servo"),
            "https://duckduckgo.com/?q=rust+gpui+servo"
        );
    }

    #[test]
    fn mcp_tool_manifest_and_parsing_roundtrip() {
        let manifest = browser_mcp_tools_manifest();
        let tools = manifest.as_array().expect("manifest array");
        assert_eq!(tools.len(), 16);

        let open = parse_mcp_tool_call(
            "browser_open",
            &json!({"url": "localhost:5173", "mode": "pip"}),
        )
        .unwrap();
        assert_eq!(
            open,
            BrowserCommand::Open {
                url: "localhost:5173".to_string(),
                mode: BrowserPlacement::Pip,
                pane_id: None
            }
        );

        let click = parse_mcp_tool_call("browser_click", &json!({"text": "Sign in"})).unwrap();
        assert_eq!(
            click,
            BrowserCommand::Click {
                selector: None,
                text: Some("Sign in".to_string()),
                pane_id: None
            }
        );

        let wait = parse_mcp_tool_call(
            "browser_wait_for_selector",
            &json!({"selector": "#ready", "state": "visible", "timeout_ms": 2500}),
        )
        .unwrap();
        assert_eq!(
            wait,
            BrowserCommand::WaitForSelector {
                selector: "#ready".to_string(),
                state: Some("visible".to_string()),
                timeout_ms: Some(2500),
                pane_id: None,
            }
        );

        let batch = parse_mcp_tool_call(
            "browser_batch",
            &json!({
                "steps": [
                    {"op": "press", "key": "Enter", "modifiers": ["Meta"]},
                    {"op": "screenshot", "full_page": false}
                ]
            }),
        )
        .unwrap();
        match batch {
            BrowserCommand::Batch { steps, .. } => assert_eq!(steps.len(), 2),
            other => panic!("expected batch, got {other:?}"),
        }
    }

    #[test]
    fn browser_ipc_socket_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("browser.sock");
        let _guard = start_browser_ipc_server(sock.clone(), |req| {
            let reply = match req.command {
                BrowserCommand::List => BrowserResponse::ok(json!({"panes": []})),
                other => BrowserResponse::ok(json!({"echo": format!("{other:?}")})),
            };
            let _ = req.reply_tx.send(reply);
        })
        .unwrap();

        let resp = send_browser_command(&sock, &BrowserCommand::List).unwrap();
        assert!(resp.ok);
        assert_eq!(resp.data, Some(json!({"panes": []})));
    }

    #[test]
    fn browser_ipc_line_preserves_caller_context_and_legacy_compat() {
        let cmd = BrowserCommand::Eval {
            script: "document.title".to_string(),
            pane_id: Some("11111111-1111-1111-1111-111111111111".to_string()),
        };
        let encoded = encode_browser_ipc_line(
            &cmd,
            Some("22222222-2222-2222-2222-222222222222"),
            Some("33333333-3333-3333-3333-333333333333"),
        )
        .unwrap();
        let (decoded, caller_pane, caller_tab) = parse_browser_ipc_line(&encoded).unwrap();
        assert_eq!(decoded, cmd);
        assert_eq!(
            caller_pane.as_deref(),
            Some("22222222-2222-2222-2222-222222222222")
        );
        assert_eq!(
            caller_tab.as_deref(),
            Some("33333333-3333-3333-3333-333333333333")
        );

        // Legacy payloads without caller metadata still deserialize cleanly.
        let legacy = serde_json::to_string(&cmd).unwrap();
        let (decoded_legacy, p, t) = parse_browser_ipc_line(&legacy).unwrap();
        assert_eq!(decoded_legacy, cmd);
        assert!(p.is_none());
        assert!(t.is_none());
    }

    #[test]
    fn builtin_browser_mcp_server_binds_caller_pane_id_arg() {
        let entry = build_builtin_browser_mcp_server_for_pane(Some("pane-abc")).unwrap();
        match entry.transport {
            McpTransport::Stdio { args, .. } => {
                assert_eq!(args, vec!["browser-mcp", "--caller-pane-id", "pane-abc"]);
            }
            other => panic!("expected stdio transport, got {other:?}"),
        }
    }
}
