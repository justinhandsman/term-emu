//! Shared IPC protocol types for TermEmu's expanded control surfaces
//! (`workspace.sock`, `browser.sock`, `notify.sock`).
//!
//! Used by both `term_core`/`term_app` (server) and `emu_tools` (direct Unix-socket client).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Single step in an atomic multi-action `browser.batch` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BrowserBatchStep {
    Navigate {
        url: String,
    },
    Click {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        text: Option<String>,
    },
    Type {
        selector: String,
        text: String,
        #[serde(default = "default_true")]
        clear: bool,
        #[serde(default)]
        submit: bool,
    },
    Press {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
        #[serde(default)]
        selector: Option<String>,
    },
    SelectOption {
        selector: String,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    Scroll {
        #[serde(default)]
        dx: f64,
        #[serde(default = "default_scroll_dy")]
        dy: f64,
        #[serde(default)]
        selector: Option<String>,
    },
    WaitForSelector {
        selector: String,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        timeout_ms: Option<u64>,
    },
    Snapshot {
        #[serde(default)]
        max_chars: Option<usize>,
    },
    Screenshot {
        #[serde(default)]
        full_page: bool,
    },
    Eval {
        script: String,
    },
}

fn default_true() -> bool {
    true
}

fn default_scroll_dy() -> f64 {
    400.0
}

/// Captured browser console entry from `WKUserScript` injection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserConsoleEntry {
    pub level: String,
    pub message: String,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Screenshot result returned by `browser.sock` `screenshot` op.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserScreenshotResult {
    pub pane_id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub png_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_path: Option<String>,
}

/// Extended TermEmu workspace/app control envelope carried over `workspace.sock` alongside
/// legacy `WorkspaceCommand` variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ExtendedAppCommand {
    // Workspace / Pane Layout Controls
    ClosePane {
        pane_id: String,
    },
    FocusPane {
        pane_id: String,
    },
    SwapPane {
        pane_a: String,
        pane_b: String,
    },
    Rebalance {
        #[serde(default)]
        tab_id: Option<String>,
    },
    ToggleMaximize {
        #[serde(default)]
        pane_id: Option<String>,
    },
    OpenPane {
        kind: String,
        #[serde(default)]
        tab_id: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        split: bool,
    },
    TogglePip {
        #[serde(default)]
        pane_id: Option<String>,
    },
    SetLayout {
        layout: String,
    },
    TogglePanel {
        panel: String,
        #[serde(default)]
        open: Option<bool>,
    },

    // Code Editor (`FilePreviewPaneView`)
    EditorOpen {
        path: String,
        #[serde(default)]
        line: Option<usize>,
        #[serde(default)]
        col: Option<usize>,
        #[serde(default)]
        split: bool,
    },
    EditorList,
    EditorGetBuffer {
        path: String,
    },
    EditorSave {
        path: String,
    },
    EditorReveal {
        path: String,
    },

    // Diff Review & Checkpoints
    DiffOpen {
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        agent_pane_id: Option<String>,
    },
    CheckpointList {
        agent_pane_id: String,
    },
    CheckpointRestore {
        agent_pane_id: String,
        turn_idx: usize,
    },

    // Git & Worktrees
    GitStatus {
        #[serde(default)]
        cwd: Option<String>,
    },
    GitWorktrees {
        #[serde(default)]
        cwd: Option<String>,
    },
    GitOpenWorktreeTab {
        path: String,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        agent: Option<String>,
    },

    // Live Terminal Panes
    TerminalList,
    TerminalRead {
        #[serde(default)]
        pane_id: Option<String>,
        #[serde(default)]
        lines: Option<usize>,
        #[serde(default)]
        include_scrollback: bool,
    },
    TerminalRun {
        command: String,
        #[serde(default)]
        pane_id: Option<String>,
        #[serde(default)]
        new_tab: bool,
        #[serde(default)]
        cwd: Option<String>,
    },
    TerminalStatus {
        #[serde(default)]
        pane_id: Option<String>,
    },

    // Automations
    AutomationsList,
    AutomationsTrigger {
        workflow_id: String,
        #[serde(default)]
        simulate: bool,
        #[serde(default)]
        payload: Option<Value>,
    },
    AutomationsRuns {
        #[serde(default)]
        workflow_id: Option<String>,
    },

    // Notifications
    NotificationsList {
        #[serde(default)]
        unread_only: bool,
    },
    NotificationsMarkRead {
        #[serde(default)]
        id: Option<String>,
    },
    NotificationsPush {
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        kind: Option<String>,
    },

    // Marketplaces
    MarketplaceSearchSkills {
        query: String,
    },
    MarketplaceInstallSkill {
        source: String,
        #[serde(default)]
        global: bool,
    },
    MarketplaceSearchMcp {
        query: String,
    },
    MarketplaceInstallMcp {
        name: String,
        #[serde(default)]
        global: bool,
    },

    // Safe Settings & Non-Secret Vault Status
    SettingsGet {
        #[serde(default)]
        keys: Vec<String>,
    },
    VaultStatus,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::{McpServerWireSpec, NameValuePair};
    use crate::emu_ext::{
        CompactionEndNotification, EmuUsageNotification, SubagentProgressNotification,
        SubagentStatus, SubagentStepSummary,
    };
    use crate::usage::DetailedUsageBreakdown;

    #[test]
    fn mcp_server_wire_spec_preserves_env_and_headers() {
        let stdio = McpServerWireSpec::Stdio {
            name: "my-mcp".into(),
            command: "npx".into(),
            args: vec!["-y".into(), "server".into()],
            env: vec![NameValuePair {
                name: "API_TOKEN".into(),
                value: "secret".into(),
            }],
        };
        let encoded = stdio.to_acp_value();
        let decoded = McpServerWireSpec::from_acp_value(&encoded).expect("decode stdio");
        assert_eq!(stdio, decoded);

        let http = McpServerWireSpec::Http {
            name: "remote".into(),
            url: "https://example.com/mcp".into(),
            headers: vec![NameValuePair {
                name: "Authorization".into(),
                value: "Bearer tok".into(),
            }],
        };
        let encoded_http = http.to_acp_value();
        let decoded_http = McpServerWireSpec::from_acp_value(&encoded_http).expect("decode http");
        assert_eq!(http, decoded_http);
    }

    #[test]
    fn emu_extension_events_round_trip() {
        let usage = EmuUsageNotification {
            session_id: "sess-1".into(),
            step: DetailedUsageBreakdown {
                input_tokens: 1000,
                output_tokens: 250,
                cache_read_tokens: 800,
                cache_write_tokens: 200,
                reasoning_tokens: 120,
                total_tokens: 1250,
                context_tokens: 2250,
                context_window: 200_000,
                cost_usd: 0.0042,
                provider: Some("anthropic".into()),
                model: Some("claude-sonnet-4-5".into()),
                role: Some("default".into()),
            },
            cumulative: DetailedUsageBreakdown::default(),
        };
        let json = serde_json::to_string(&usage).unwrap();
        let back: EmuUsageNotification = serde_json::from_str(&json).unwrap();
        assert_eq!(usage, back);

        let sub = SubagentProgressNotification {
            session_id: "sess-1".into(),
            subagent_id: "worker-1".into(),
            parent_tool_call_id: Some("call_parent".into()),
            title: "Audit tests".into(),
            role: "task".into(),
            model: "anthropic/claude-haiku-4-5".into(),
            status: SubagentStatus::Running,
            is_background: true,
            worktree_path: Some("/tmp/wt-1".into()),
            current_tool: Some("grep".into()),
            recent_steps: vec![SubagentStepSummary {
                call_id: "c1".into(),
                tool_name: "read".into(),
                label: "src/lib.rs".into(),
                status: "completed".into(),
                duration_ms: Some(12),
            }],
            output_preview: Some("scanning...".into()),
            structured_result: None,
            error: None,
            usage: DetailedUsageBreakdown::default(),
        };
        let sub_json = serde_json::to_string(&sub).unwrap();
        let sub_back: SubagentProgressNotification = serde_json::from_str(&sub_json).unwrap();
        assert_eq!(sub, sub_back);

        let comp = CompactionEndNotification {
            session_id: "sess-1".into(),
            tokens_before: 180_000,
            tokens_after: 32_000,
            summary_preview: Some("Compacted 42 turns".into()),
            error_message: None,
        };
        let cjson = serde_json::to_string(&comp).unwrap();
        let cback: CompactionEndNotification = serde_json::from_str(&cjson).unwrap();
        assert_eq!(comp, cback);
    }

    #[test]
    fn extended_app_commands_round_trip() {
        let cmd = ExtendedAppCommand::EditorOpen {
            path: "crates/term_core/src/agent.rs".into(),
            line: Some(42),
            col: Some(1),
            split: true,
        };
        let val = serde_json::to_value(&cmd).unwrap();
        assert_eq!(val["cmd"], "editor_open");
        let back: ExtendedAppCommand = serde_json::from_value(val).unwrap();
        assert_eq!(cmd, back);

        let step = BrowserBatchStep::WaitForSelector {
            selector: "#submit".into(),
            state: Some("visible".into()),
            timeout_ms: Some(5000),
        };
        let sval = serde_json::to_value(&step).unwrap();
        assert_eq!(sval["op"], "wait_for_selector");
        let sback: BrowserBatchStep = serde_json::from_value(sval).unwrap();
        assert_eq!(step, sback);
    }
}
