//! Direct Unix-socket native TermEmu Tool Suite (Phase 12) — zero extra MCP child processes,
//! working identically inside `emu acp` (Visual AgentPane) AND standalone `emu` CLI in TermEmu!

use async_trait::async_trait;
use base64::Engine;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolRegistry, ToolSideEffect,
    ToolSpec,
};
use emu_llm::ImageAttachment;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Debug, Clone)]
pub struct TermEmuSocketConfig {
    pub workspace_sock: PathBuf,
    pub browser_sock: PathBuf,
    pub notify_sock: PathBuf,
    pub caller_pane_id: Option<String>,
    pub caller_tab_id: Option<String>,
}

impl TermEmuSocketConfig {
    pub fn detect() -> Option<Self> {
        let app_dir = dirs::data_dir().map(|d| d.join("term-emu"))?;
        let workspace_sock = std::env::var("TERMEMU_WORKSPACE_SOCK")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| app_dir.join("workspace.sock"));
        let browser_sock = std::env::var("TERMEMU_BROWSER_SOCK")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| app_dir.join("browser.sock"));
        let notify_sock = std::env::var("TERMEMU_NOTIFY_SOCK")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| app_dir.join("notify.sock"));

        if !workspace_sock.exists() && !browser_sock.exists() && !notify_sock.exists() {
            return None;
        }
        Some(Self {
            workspace_sock,
            browser_sock,
            notify_sock,
            caller_pane_id: std::env::var("TERMEMU_PANE_ID").ok().filter(|s| !s.is_empty()),
            caller_tab_id: std::env::var("TERMEMU_TAB_ID").ok().filter(|s| !s.is_empty()),
        })
    }

    pub async fn send_workspace(&self, payload: Value) -> Result<Value, String> {
        send_unix_json_rpc(&self.workspace_sock, payload).await
    }

    pub async fn send_browser(&self, mut payload: Value) -> Result<Value, String> {
        if let Some(obj) = payload.as_object_mut() {
            if let Some(ref pid) = self.caller_pane_id {
                obj.entry("_caller_pane_id".to_string())
                    .or_insert_with(|| Value::String(pid.clone()));
            }
            if let Some(ref tid) = self.caller_tab_id {
                obj.entry("_caller_tab_id".to_string())
                    .or_insert_with(|| Value::String(tid.clone()));
            }
        }
        send_unix_json_rpc(&self.browser_sock, payload).await
    }

    pub async fn send_notify(&self, payload: Value) -> Result<(), String> {
        let mut stream = UnixStream::connect(&self.notify_sock)
            .await
            .map_err(|e| format!("TermEmu notify socket unavailable: {e}"))?;
        let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        line.push('\n');
        stream
            .write_all(line.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let _ = stream.shutdown().await;
        Ok(())
    }
}

async fn send_unix_json_rpc(sock_path: &PathBuf, payload: Value) -> Result<Value, String> {
    let stream = UnixStream::connect(sock_path)
        .await
        .map_err(|e| format!("cannot connect to {}: {e}", sock_path.display()))?;
    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    writer.flush().await.map_err(|e| e.to_string())?;

    let mut resp_line = String::new();
    let mut br = BufReader::new(reader);
    tokio::time::timeout(std::time::Duration::from_secs(25), br.read_line(&mut resp_line))
        .await
        .map_err(|_| "TermEmu IPC timed out".to_string())?
        .map_err(|e| format!("TermEmu IPC read error: {e}"))?;

    let val: Value = serde_json::from_str(resp_line.trim())
        .map_err(|e| format!("invalid TermEmu IPC JSON: {e}"))?;
    if val.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(val.get("data").cloned().unwrap_or(Value::Null))
    } else {
        Err(val
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("TermEmu IPC returned error")
            .to_string())
    }
}

/// Registers all native TermEmu bridge tools when TermEmu's Unix sockets are detected.
pub fn register_termemu_tools(registry: &ToolRegistry, cfg: Arc<TermEmuSocketConfig>) {
    registry.register(Arc::new(TermEmuBrowserTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuWorkspaceTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuEditorTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuTerminalTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuDiffGitTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuAutomationsTool { cfg: cfg.clone() }));
    registry.register(Arc::new(TermEmuNotifyTool { cfg }));
}

struct TermEmuBrowserTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuBrowserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "browser".into(),
            category: ToolCategory::Browser,
            description: "Control TermEmu's native built-in WKWebView browser: open, navigate, snapshot, screenshot (returns image to model!), click, type, press, select_option, scroll, wait_for_selector, eval, console, back, forward, reload, batch, set_mode, close, list.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": ["open", "navigate", "snapshot", "screenshot", "click", "type", "press", "select_option", "scroll", "wait_for_selector", "eval", "console", "back", "forward", "reload", "batch", "set_mode", "close", "list"]
                    },
                    "url": { "type": "string" },
                    "pane_id": { "type": "string" },
                    "selector": { "type": "string" },
                    "text": { "type": "string" },
                    "key": { "type": "string" },
                    "modifiers": { "type": "array", "items": { "type": "string" } },
                    "value": { "type": "string" },
                    "label": { "type": "string" },
                    "index": { "type": "integer" },
                    "script": { "type": "string" },
                    "mode": { "type": "string", "enum": ["pane", "pip"] },
                    "clear": { "type": "boolean" },
                    "submit": { "type": "boolean" },
                    "dx": { "type": "number" },
                    "dy": { "type": "number" },
                    "state": { "type": "string" },
                    "timeout_ms": { "type": "integer" },
                    "max_chars": { "type": "integer" },
                    "full_page": { "type": "boolean" },
                    "steps": { "type": "array" }
                },
                "required": ["op"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::Network,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        let is_screenshot = input.get("op").and_then(|v| v.as_str()) == Some("screenshot");
        match self.cfg.send_browser(input).await {
            Ok(data) => {
                let mut images = Vec::new();
                if is_screenshot
                    && let Some(b64) = data.get("png_base64").and_then(|v| v.as_str())
                    && !b64.is_empty()
                {
                    // Validate base64 before attaching as multimodal vision block
                    if base64::engine::general_purpose::STANDARD.decode(b64).is_ok() {
                        images.push(ImageAttachment {
                            media_type: "image/png".into(),
                            data_base64: b64.to_string(),
                        });
                    }
                    let summary = json!({
                        "pane_id": data.get("pane_id"),
                        "width": data.get("width"),
                        "height": data.get("height"),
                        "temp_path": data.get("temp_path"),
                        "attached_image": true
                    });
                    return ToolOutput {
                        content: serde_json::to_string_pretty(&summary).unwrap_or_default(),
                        is_error: false,
                        images,
                        meta: summary,
                        ..Default::default()
                    };
                }
                ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default())
            }
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuWorkspaceTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuWorkspaceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "workspace".into(),
            category: ToolCategory::Other,
            description: "Control TermEmu tabs, groups, split panes, layouts, PiP, and open any of TermEmu's 10 pane types (terminal, agent, browser, file_preview, diff_review, settings, usage_insights, automations, secrets_vault, memory).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "cmd": {
                        "type": "string",
                        "enum": [
                            "list", "create_tab", "create_group", "rename_tab", "set_tab_group",
                            "rename_group", "focus_tab", "close_tab", "send_prompt",
                            "split_pane", "close_pane", "focus_pane", "swap_pane", "rebalance",
                            "toggle_maximize", "open_pane", "toggle_pip", "set_layout", "toggle_panel",
                            "settings_get", "vault_status",
                            "marketplace_search_skills", "marketplace_install_skill",
                            "marketplace_search_mcp", "marketplace_install_mcp"
                        ]
                    }
                },
                "required": ["cmd"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuEditorTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuEditorTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "editor".into(),
            category: ToolCategory::Read,
            description: "Interact with TermEmu's Code Editor & File Explorer: open files at line/col, list open editors, read live unsaved dirty buffers, save, or reveal in Explorer.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["open", "list", "get_buffer", "save", "reveal"] },
                    "path": { "type": "string" },
                    "line": { "type": "integer" },
                    "col": { "type": "integer" },
                    "split": { "type": "boolean" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, mut input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("list").to_string();
        if let Some(obj) = input.as_object_mut() {
            obj.remove("action");
            obj.insert("cmd".into(), Value::String(format!("editor_{action}")));
        }
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuTerminalTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuTerminalTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "terminal_pane".into(),
            category: ToolCategory::Shell,
            description: "Inspect or drive TermEmu's live Terminal panes: list terminals, read viewport/scrollback, check CWD/status, or run a command in an active or new terminal tab.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "read", "run", "status"] },
                    "pane_id": { "type": "string" },
                    "command": { "type": "string" },
                    "lines": { "type": "integer" },
                    "include_scrollback": { "type": "boolean" },
                    "new_tab": { "type": "boolean" },
                    "cwd": { "type": "string" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, mut input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("list").to_string();
        if let Some(obj) = input.as_object_mut() {
            obj.remove("action");
            obj.insert("cmd".into(), Value::String(format!("terminal_{action}")));
        }
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuDiffGitTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuDiffGitTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "diff_review".into(),
            category: ToolCategory::Checkpoint,
            description: "Open TermEmu's DiffReview pane (Git working/staged/commit or AgentReview hunks), inspect/restore checkpoints, query Git status/worktrees, or open a worktree tab.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "cmd": {
                        "type": "string",
                        "enum": ["diff_open", "checkpoint_list", "checkpoint_restore", "git_status", "git_worktrees", "git_open_worktree_tab"]
                    },
                    "mode": { "type": "string" },
                    "path": { "type": "string" },
                    "agent_pane_id": { "type": "string" },
                    "turn_idx": { "type": "integer" },
                    "cwd": { "type": "string" },
                    "kind": { "type": "string" },
                    "agent": { "type": "string" }
                },
                "required": ["cmd"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuAutomationsTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuAutomationsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "automations".into(),
            category: ToolCategory::Other,
            description: "List, simulate, trigger, or inspect run history of TermEmu DAG Automations workflows.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "trigger", "runs"] },
                    "workflow_id": { "type": "string" },
                    "simulate": { "type": "boolean" },
                    "payload": { "type": "object" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ExecuteCommand,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, mut input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("list").to_string();
        if let Some(obj) = input.as_object_mut() {
            obj.remove("action");
            obj.insert("cmd".into(), Value::String(format!("automations_{action}")));
        }
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}

struct TermEmuNotifyTool {
    cfg: Arc<TermEmuSocketConfig>,
}

#[async_trait]
impl Tool for TermEmuNotifyTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "notify".into(),
            category: ToolCategory::Other,
            description: "Send a live TermEmu workspace toast / macOS notification, or list/mark-read inbox notifications.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["push", "list", "mark_read"] },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "kind": { "type": "string", "enum": ["info", "completed", "needs_input", "error"] },
                    "unread_only": { "type": "boolean" },
                    "id": { "type": "string" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, mut input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("push").to_string();
        if action == "push" {
            let payload = json!({
                "pane_id": self.cfg.caller_pane_id,
                "tab_id": self.cfg.caller_tab_id,
                "agent": "emu",
                "kind": input.get("kind").and_then(|v| v.as_str()).unwrap_or("info"),
                "title": input.get("title").and_then(|v| v.as_str()).unwrap_or("Emu"),
                "body": input.get("body").and_then(|v| v.as_str()).unwrap_or(""),
            });
            return match self.cfg.send_notify(payload).await {
                Ok(()) => ToolOutput::ok("Notification sent."),
                Err(e) => ToolOutput::err(e),
            };
        }
        if let Some(obj) = input.as_object_mut() {
            obj.remove("action");
            obj.insert("cmd".into(), Value::String(format!("notifications_{action}")));
        }
        match self.cfg.send_workspace(input).await {
            Ok(data) => ToolOutput::ok(serde_json::to_string_pretty(&data).unwrap_or_default()),
            Err(e) => ToolOutput::err(e),
        }
    }
}
