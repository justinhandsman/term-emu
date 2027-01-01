//! Core `Tool` trait, registry, and execution context shared by `emu_tools`, `emu_ide`, and `emu_core`.

use crate::permissions::ToolSideEffect;
use async_trait::async_trait;
use emu_llm::ImageAttachment;
use emu_protocol::acp::{PlanEntryWire, ToolCallDiff};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolLoadMode {
    /// Always included in model tool definitions on turn 1.
    Essential,
    /// Summarized lazily; activated on demand to guard the context window.
    Discoverable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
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

impl ToolCategory {
    pub fn acp_kind(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Shell => "execute",
            Self::Search => "search",
            Self::Web => "fetch",
            Self::Todo => "think",
            Self::Other => "other",
            _ => "other",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: String,
    pub category: ToolCategory,
    pub description: String,
    pub parameters: Value,
    pub load_mode: ToolLoadMode,
    pub side_effect: ToolSideEffect,
}

#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    pub diffs: Vec<ToolCallDiff>,
    pub images: Vec<ImageAttachment>,
    pub exit_code: Option<i32>,
    pub plan_entries: Option<Vec<PlanEntryWire>>,
    pub meta: Value,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            ..Default::default()
        }
    }

    pub fn err(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolStreamDelta {
    pub tool_call_id: String,
    pub chunk: String,
}

/// Callback interface allowing `ask_user` / `exit_plan_mode` tools to trigger structured UI elicitation.
#[async_trait]
pub trait ElicitationBridge: Send + Sync {
    async fn elicit(
        &self,
        message: String,
        schema: Value,
        meta: Option<Value>,
    ) -> anyhow::Result<Value>;
}

/// Callback interface for optional client-hosted filesystem/terminal delegation (ACP `fs/*`).
#[async_trait]
pub trait ClientFsBridge: Send + Sync {
    async fn read_text_file(&self, path: &str) -> Option<(String, bool)>;
    async fn write_text_file(&self, path: &str, content: &str) -> Option<anyhow::Result<()>>;
}

/// Hook run after a file edit (e.g., `emu_ide::LspManager` post-edit diagnostics).
#[async_trait]
pub trait PostEditHook: Send + Sync {
    async fn after_edit(&self, path: &PathBuf) -> Option<String>;
}

/// Runtime context passed into every tool execution.
#[derive(Clone)]
pub struct ToolContext {
    pub session_id: String,
    pub agent_id: String,
    pub tool_call_id: String,
    pub cwd: PathBuf,
    pub cancel: CancellationToken,
    pub output_tx: Option<mpsc::UnboundedSender<ToolStreamDelta>>,
    pub elicitation: Option<Arc<dyn ElicitationBridge>>,
    pub client_fs: Option<Arc<dyn ClientFsBridge>>,
    pub post_edit: Option<Arc<dyn PostEditHook>>,
    pub secret_values: Arc<Vec<String>>,
    pub redact_secrets: bool,
}

impl ToolContext {
    pub fn emit_stream(&self, chunk: impl Into<String>) {
        if let Some(ref tx) = self.output_tx {
            let _ = tx.send(ToolStreamDelta {
                tool_call_id: self.tool_call_id.clone(),
                chunk: chunk.into(),
            });
        }
    }

    pub fn redact(&self, text: &str) -> String {
        if !self.redact_secrets || self.secret_values.is_empty() {
            return text.to_string();
        }
        let mut out = text.to_string();
        for secret in self.secret_values.iter() {
            if secret.len() >= 8 && out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), "[REDACTED]");
            }
        }
        out
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// Optional target string (path or shell command) evaluated by `PermissionEngine`.
    fn permission_target(&self, input: &Value) -> Option<String> {
        input
            .get("path")
            .or_else(|| input.get("file_path"))
            .or_else(|| input.get("command"))
            .or_else(|| input.get("url"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput;
}

/// Thread-safe, hot-reloadable tool registry supporting essential + discoverable tools.
#[derive(Default)]
pub struct ToolRegistry {
    tools: RwLock<BTreeMap<String, Arc<dyn Tool>>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, tool: Arc<dyn Tool>) {
        let name = tool.spec().name;
        self.tools.write().insert(name, tool);
    }

    pub fn unregister(&self, name: &str) -> bool {
        self.tools.write().remove(name).is_some()
    }

    pub fn remove_with_prefix(&self, prefix: &str) -> usize {
        let mut map = self.tools.write();
        let before = map.len();
        map.retain(|k, _| !k.starts_with(prefix));
        before - map.len()
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.read().get(name).cloned()
    }

    pub fn all_specs(&self) -> Vec<ToolSpec> {
        self.tools.read().values().map(|t| t.spec()).collect()
    }

    pub fn essential_llm_definitions(&self) -> Vec<emu_llm::ToolDefinition> {
        self.tools
            .read()
            .values()
            .map(|t| t.spec())
            .filter(|s| s.load_mode == ToolLoadMode::Essential)
            .map(|s| emu_llm::ToolDefinition {
                name: s.name,
                description: s.description,
                parameters: s.parameters,
            })
            .collect()
    }

    pub fn discoverable_summary(&self) -> Vec<String> {
        self.tools
            .read()
            .values()
            .map(|t| t.spec())
            .filter(|s| s.load_mode == ToolLoadMode::Discoverable)
            .map(|s| format!("{}: {}", s.name, s.description))
            .collect()
    }
}
