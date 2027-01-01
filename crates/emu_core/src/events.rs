//! Typed event stream & human-in-the-loop interaction traits decoupling `emu_core`
//! from ACP, scrollback CLI, `--tui`, and headless runners.

use crate::tools_api::ToolCategory;
use async_trait::async_trait;
use emu_llm::StopReason;
use emu_protocol::acp::{PlanEntryWire, ToolCallDiff};
use emu_protocol::emu_ext::{
    CheckpointRecordedNotification, CompactionEndNotification, CompactionStartNotification,
    IrcPacketNotification, NoticeSeverity, RetryEndNotification, RetryStartNotification,
    SubagentProgressNotification,
};
use emu_protocol::usage::DetailedUsageBreakdown;
use serde_json::Value;

#[derive(Debug, Clone)]
pub enum AgentEvent {
    TurnStarted {
        session_id: String,
        turn_idx: usize,
    },
    ThinkingDelta {
        session_id: String,
        delta: String,
    },
    TextDelta {
        session_id: String,
        delta: String,
    },
    ToolCallStarted {
        session_id: String,
        call_id: String,
        tool_name: String,
        category: ToolCategory,
        title: String,
        raw_input: Value,
    },
    ToolCallOutputDelta {
        session_id: String,
        call_id: String,
        chunk: String,
    },
    ToolCallCompleted {
        session_id: String,
        call_id: String,
        tool_name: String,
        category: ToolCategory,
        content: String,
        is_error: bool,
        diffs: Vec<ToolCallDiff>,
        exit_code: Option<i32>,
        duration_ms: u64,
        meta: Value,
    },
    UsageUpdated {
        session_id: String,
        step: DetailedUsageBreakdown,
        cumulative: DetailedUsageBreakdown,
    },
    PlanUpdated {
        session_id: String,
        entries: Vec<PlanEntryWire>,
    },
    SubagentProgress(SubagentProgressNotification),
    IrcMessage(IrcPacketNotification),
    CompactionStarted(CompactionStartNotification),
    CompactionEnded(CompactionEndNotification),
    RetryStarted(RetryStartNotification),
    RetryEnded(RetryEndNotification),
    CheckpointRecorded(CheckpointRecordedNotification),
    SessionTitleUpdated {
        session_id: String,
        title: String,
    },
    Notice {
        session_id: String,
        severity: NoticeSeverity,
        source: String,
        message: String,
    },
    TurnFinished {
        session_id: String,
        turn_idx: usize,
        stop_reason: StopReason,
        usage: DetailedUsageBreakdown,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionResolution {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Debug, Clone)]
pub struct PermissionPromptRequest {
    pub session_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub title: String,
    pub reason: String,
    pub pattern_key: String,
    pub raw_input: Value,
}

#[async_trait]
pub trait InteractionHandler: Send + Sync {
    async fn request_permission(&self, req: PermissionPromptRequest) -> PermissionResolution;

    async fn request_elicitation(
        &self,
        session_id: &str,
        message: String,
        schema: Value,
        meta: Option<Value>,
    ) -> anyhow::Result<Value>;
}

/// Default non-interactive handler used in headless/test contexts.
pub struct AutoDenyInteractionHandler {
    pub allow_all: bool,
}

#[async_trait]
impl InteractionHandler for AutoDenyInteractionHandler {
    async fn request_permission(&self, _req: PermissionPromptRequest) -> PermissionResolution {
        if self.allow_all {
            PermissionResolution::AllowOnce
        } else {
            PermissionResolution::Deny
        }
    }

    async fn request_elicitation(
        &self,
        _session_id: &str,
        _message: String,
        _schema: Value,
        _meta: Option<Value>,
    ) -> anyhow::Result<Value> {
        Ok(serde_json::json!({ "action": "cancel" }))
    }
}
