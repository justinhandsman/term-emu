//! First-party `_emu/*` structured ACP extension notifications & requests.
//!
//! Negotiated cleanly during `initialize` via `_meta.emu_protocol = 1`.
//! Eliminates all 10 OMP-era workarounds in TermEmu (JSONL polling, `omp models` probes,
//! disk tailing, XML IRC scraping, 12-line plan truncation, cancel retry races, live echo
//! suppression, dropped MCP env/headers, and policy/auth subprocess respawns).

use crate::acp::{McpServerWireSpec, PromptContentBlock};
use crate::config_schema::{PermissionMode, SandboxMode};
use crate::usage::DetailedUsageBreakdown;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Agent -> Client Notifications
pub const METHOD_EMU_USAGE: &str = "_emu/usage";
pub const METHOD_EMU_SUBAGENT_LIFECYCLE: &str = "_emu/subagent/lifecycle";
pub const METHOD_EMU_SUBAGENT_PROGRESS: &str = "_emu/subagent/progress";
pub const METHOD_EMU_IRC: &str = "_emu/irc";
pub const METHOD_EMU_COMPACTION_START: &str = "_emu/compaction/start";
pub const METHOD_EMU_COMPACTION_END: &str = "_emu/compaction/end";
pub const METHOD_EMU_RETRY_START: &str = "_emu/retry/start";
pub const METHOD_EMU_RETRY_END: &str = "_emu/retry/end";
pub const METHOD_EMU_CHECKPOINT_RECORDED: &str = "_emu/checkpoint/recorded";
pub const METHOD_EMU_STARTUP_NOTICE: &str = "_emu/startup/notice";

// Client -> Agent Requests
pub const METHOD_EMU_STEERING: &str = "_emu/steering";
pub const METHOD_EMU_SUBAGENT_STEER: &str = "_emu/subagent/steer";
pub const METHOD_EMU_POLICY_UPDATE: &str = "_emu/policy/update";
pub const METHOD_EMU_MCP_RELOAD: &str = "_emu/mcp/reload";
pub const METHOD_EMU_SKILLS_RELOAD: &str = "_emu/skills/reload";
pub const METHOD_EMU_AUTH_UPDATE: &str = "_emu/auth/update";
pub const METHOD_EMU_CONFIG_UPDATE: &str = "_emu/config/update";
pub const METHOD_EMU_MODELS_LIST: &str = "_emu/models/list";
pub const METHOD_EMU_TREE_LIST: &str = "_emu/tree/list";
pub const METHOD_EMU_TREE_CHECKOUT: &str = "_emu/tree/checkout";
pub const METHOD_EMU_UNDO: &str = "_emu/undo";
pub const METHOD_EMU_REDO: &str = "_emu/redo";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuUsageNotification {
    pub session_id: String,
    pub step: DetailedUsageBreakdown,
    pub cumulative: DetailedUsageBreakdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStepSummary {
    pub call_id: String,
    pub tool_name: String,
    pub label: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Real-time subagent progress carrying unique `call_id`s per ADR-012.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentProgressNotification {
    pub session_id: String,
    pub subagent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_tool_call_id: Option<String>,
    pub title: String,
    pub role: String,
    pub model: String,
    pub status: SubagentStatus,
    pub is_background: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    #[serde(default)]
    pub recent_steps: Vec<SubagentStepSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub usage: DetailedUsageBreakdown,
}

/// Native bidirectional Agent IRC packet (eliminates `agent://` writes and `<irc>` XML scraping).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IrcPacketNotification {
    pub session_id: String,
    pub message_id: String,
    pub from: String,
    pub to: String,
    pub body: String,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionStartNotification {
    pub session_id: String,
    pub tokens_before: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionEndNotification {
    pub session_id: String,
    pub tokens_before: u64,
    pub tokens_after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryStartNotification {
    pub session_id: String,
    pub attempt: u32,
    pub max_attempts: u32,
    pub delay_ms: u64,
    pub error_message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryEndNotification {
    pub session_id: String,
    pub success: bool,
    pub attempt: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRecordedNotification {
    pub session_id: String,
    pub turn_idx: usize,
    pub label: String,
    pub snapshot_oid: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupNoticeNotification {
    pub severity: NoticeSeverity,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SteeringQueueMode {
    Steering,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuSteeringParams {
    pub session_id: String,
    pub queue: SteeringQueueMode,
    pub prompt: Vec<PromptContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuSubagentSteerParams {
    pub session_id: String,
    pub subagent_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuPolicyUpdateParams {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<SandboxMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_access: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_dirs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_hosts: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuMcpReloadParams {
    pub session_id: String,
    pub mcp_servers: Vec<McpServerWireSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuAuthUpdateParams {
    /// Providers whose credentials changed in TermEmu's Secrets Vault or `~/.emu/auth.json`.
    #[serde(default)]
    pub providers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmuConfigUpdateParams {
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeNodeSummary {
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    pub turn_idx: usize,
    pub kind: String,
    pub preview: String,
    pub is_active: bool,
    pub created_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoRedoResult {
    pub ok: bool,
    pub turn_idx: usize,
    pub restored_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Structured skill metadata attached to `session/prompt._meta.skill` so TermEmu & `emu`
/// render compact `/skill:<name>` pills without heuristic string scraping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInvocationMeta {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
}
