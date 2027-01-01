//! Declarative configuration, role routing, permission, and sandbox metadata types
//! shared between `emu_core` (runtime engine) and `term_app` (Settings Studio).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Cognitive role for multi-model routing (inspired by `omp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Default,
    Plan,
    Task,
    Advisor,
    Smol,
    Vision,
    Designer,
}

impl ModelRole {
    pub const ALL: &'static [ModelRole] = &[
        ModelRole::Default,
        ModelRole::Plan,
        ModelRole::Task,
        ModelRole::Advisor,
        ModelRole::Smol,
        ModelRole::Vision,
        ModelRole::Designer,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ModelRole::Default => "default",
            ModelRole::Plan => "plan",
            ModelRole::Task => "task",
            ModelRole::Advisor => "advisor",
            ModelRole::Smol => "smol",
            ModelRole::Vision => "vision",
            ModelRole::Designer => "designer",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ModelRole::Default => "Default (Primary)",
            ModelRole::Plan => "Plan (Architecture)",
            ModelRole::Task => "Task (Subagents)",
            ModelRole::Advisor => "Advisor (Review)",
            ModelRole::Smol => "Smol (Fast / Commits / Compact)",
            ModelRole::Vision => "Vision (Screenshots / Images)",
            ModelRole::Designer => "Designer (UI / Layout)",
        }
    }
}

/// Normalized reasoning / thinking effort level across Anthropic, OpenAI, Gemini, and Bedrock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingEffort {
    Off,
    Minimal,
    Low,
    #[default]
    Medium,
    High,
    Max,
}

impl ThinkingEffort {
    pub const ALL: &'static [ThinkingEffort] = &[
        ThinkingEffort::Off,
        ThinkingEffort::Minimal,
        ThinkingEffort::Low,
        ThinkingEffort::Medium,
        ThinkingEffort::High,
        ThinkingEffort::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ThinkingEffort::Off => "off",
            ThinkingEffort::Minimal => "minimal",
            ThinkingEffort::Low => "low",
            ThinkingEffort::Medium => "medium",
            ThinkingEffort::High => "high",
            ThinkingEffort::Max => "max",
        }
    }

    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "0" => Some(Self::Off),
            "minimal" | "min" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" | "med" | "default" | "normal" => Some(Self::Medium),
            "high" => Some(Self::High),
            "max" | "xhigh" | "extra_high" | "maximum" => Some(Self::Max),
            _ => None,
        }
    }
}

/// Runtime permission policy mode (`fx` + `opencode` + TermEmu unified).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Ask before writes, edits, and mutating commands.
    #[default]
    Supervised,
    /// Auto-accept workspace edits; ask before mutating shell/network commands.
    AcceptEdits,
    /// Auto-approve safe heuristics; ask on destructive / external commands.
    Auto,
    /// Approve all tool executions without prompting.
    FullAccess,
    /// Read-only exploration & planning mode; blocks edits and mutating shell commands.
    Plan,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Supervised => "supervised",
            PermissionMode::AcceptEdits => "accept_edits",
            PermissionMode::Auto => "auto",
            PermissionMode::FullAccess => "full_access",
            PermissionMode::Plan => "plan",
        }
    }

    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "supervised" | "ask" | "default" => Some(Self::Supervised),
            "accept_edits" | "auto_accept_edits" | "acceptedits" => Some(Self::AcceptEdits),
            "auto" => Some(Self::Auto),
            "full_access" | "full" | "bypass" | "yolo" => Some(Self::FullAccess),
            "plan" | "read_only" | "readonly" => Some(Self::Plan),
            _ => None,
        }
    }
}

/// Filesystem & network sandboxing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    Off,
    #[default]
    WorkspaceWrite,
    ReadOnly,
}

/// Per-role model assignment serialized in `~/.emu/config.toml` and TermEmu Settings Studio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleModelAssignment {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub effort: ThinkingEffort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
}

/// Value type descriptor for honest, schema-driven Settings Studio rendering (ADR-011).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigValueKind {
    Bool,
    Int {
        min: Option<i64>,
        max: Option<i64>,
        step: Option<i64>,
    },
    Float {
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    String {
        placeholder: Option<String>,
        secret: bool,
    },
    Enum {
        options: Vec<String>,
    },
    StringList,
    Json,
}

/// One live, genuinely wired configuration entry exported by `emu config schema --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigFieldMeta {
    pub key: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub value_kind: ConfigValueKind,
    pub default_value: Value,
    pub current_value: Value,
    pub modified: bool,
    pub hot_reloadable: bool,
}

/// Complete schema snapshot sent from `emu` to TermEmu Settings Studio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigSchemaSnapshot {
    pub schema_version: u32,
    pub config_path: String,
    pub project_config_path: Option<String>,
    pub fields: Vec<ConfigFieldMeta>,
}
