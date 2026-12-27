use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub fn automations_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    GitHub,
    Slack,
    Linear,
    Sentry,
}

impl EventSource {
    pub const ALL: &[Self] = &[Self::GitHub, Self::Slack, Self::Linear, Self::Sentry];

    pub fn id(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Slack => "slack",
            Self::Linear => "linear",
            Self::Sentry => "sentry",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::Slack => "Slack",
            Self::Linear => "Linear",
            Self::Sentry => "Sentry",
        }
    }

    pub fn webhook_path(self) -> &'static str {
        match self {
            Self::GitHub => "/hooks/github",
            Self::Slack => "/hooks/slack",
            Self::Linear => "/hooks/linear",
            Self::Sentry => "/hooks/sentry",
        }
    }

    pub fn default_event_types(self) -> &'static [&'static str] {
        match self {
            Self::GitHub => &[
                "pull_request",
                "push",
                "issues",
                "check_run",
                "workflow_run",
                "issue_comment",
            ],
            Self::Slack => &["app_mention", "message", "reaction_added", "slash_command"],
            Self::Linear => &["Issue", "Comment", "Cycle", "Project"],
            Self::Sentry => &["issue", "event_alert", "metric_alert", "error"],
        }
    }

    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "github" | "gh" => Some(Self::GitHub),
            "slack" => Some(Self::Slack),
            "linear" => Some(Self::Linear),
            "sentry" => Some(Self::Sentry),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleSpec {
    /// Standard 5-field cron expression: `minute hour day-of-month month day-of-week`.
    pub cron: String,
    /// Optional explicit UTC offset in minutes; `None` uses the system's local timezone offset.
    #[serde(default)]
    pub timezone_offset_minutes: Option<i32>,
}

impl Default for ScheduleSpec {
    fn default() -> Self {
        Self {
            cron: "0 9 * * 1-5".to_string(),
            timezone_offset_minutes: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventTriggerFilter {
    pub source: EventSource,
    /// Matched against the event's `event_type` (prefix or exact match). Empty matches all.
    #[serde(default)]
    pub event_types: Vec<String>,
    /// Optional repo / channel / team / project substring filter.
    #[serde(default)]
    pub repo_or_project: String,
    /// Optional branch / label / environment / priority substring filter.
    #[serde(default)]
    pub branch_or_label: String,
    /// Optional case-insensitive text substring filter against event title and body.
    #[serde(default)]
    pub text_contains: String,
}

impl EventTriggerFilter {
    pub fn new(source: EventSource) -> Self {
        let default_event = source
            .default_event_types()
            .first()
            .map(|s| vec![(*s).to_string()])
            .unwrap_or_default();
        Self {
            source,
            event_types: default_event,
            repo_or_project: String::new(),
            branch_or_label: String::new(),
            text_contains: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerSpec {
    Schedule(ScheduleSpec),
    Event(EventTriggerFilter),
    Manual,
}

impl Default for TriggerSpec {
    fn default() -> Self {
        Self::Schedule(ScheduleSpec::default())
    }
}

impl TriggerSpec {
    pub fn short_label(&self) -> String {
        match self {
            Self::Schedule(s) => format!("Cron {}", s.cron),
            Self::Event(e) => {
                if let Some(first) = e.event_types.first() {
                    if e.event_types.len() > 1 {
                        format!("{} · {} +{}", e.source.label(), first, e.event_types.len() - 1)
                    } else {
                        format!("{} · {}", e.source.label(), first)
                    }
                } else {
                    format!("{} · any event", e.source.label())
                }
            }
            Self::Manual => "Manual".to_string(),
        }
    }

    pub fn is_schedule(&self) -> bool {
        matches!(self, Self::Schedule(_))
    }

    pub fn event_source(&self) -> Option<EventSource> {
        match self {
            Self::Event(e) => Some(e.source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GitOperation {
    #[default]
    Status,
    Diff,
    CreateBranch,
    StageAndCommit,
    Push,
    CreatePr,
    Custom,
}

impl GitOperation {
    pub const ALL: &[Self] = &[
        Self::Status,
        Self::Diff,
        Self::CreateBranch,
        Self::StageAndCommit,
        Self::Push,
        Self::CreatePr,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Diff => "Diff",
            Self::CreateBranch => "Create branch",
            Self::StageAndCommit => "Stage & commit",
            Self::Push => "Push branch",
            Self::CreatePr => "Open pull request",
            Self::Custom => "Custom git command",
        }
    }

    pub fn is_mutating(self) -> bool {
        !matches!(self, Self::Status | Self::Diff)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConditionRule {
    #[default]
    PreviousSucceeded,
    PreviousFailed,
    OutputContains,
    OutputMatchesRegex,
    EventContains,
}

impl ConditionRule {
    pub const ALL: &[Self] = &[
        Self::PreviousSucceeded,
        Self::PreviousFailed,
        Self::OutputContains,
        Self::OutputMatchesRegex,
        Self::EventContains,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PreviousSucceeded => "Previous step passed",
            Self::PreviousFailed => "Previous step failed",
            Self::OutputContains => "Output contains text",
            Self::OutputMatchesRegex => "Output matches regex",
            Self::EventContains => "Event text contains",
        }
    }

    pub fn needs_pattern(self) -> bool {
        matches!(
            self,
            Self::OutputContains | Self::OutputMatchesRegex | Self::EventContains
        )
    }
}

/// Controls how a Tests or Condition step behaves during dry-run Simulation so users
/// can test both the pass and fail branches of their canvas before running live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SimMockOutcome {
    #[default]
    Auto,
    ForcePass,
    ForceFail,
}

impl SimMockOutcome {
    pub const ALL: &[Self] = &[Self::Auto, Self::ForcePass, Self::ForceFail];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (pass)",
            Self::ForcePass => "Simulate pass",
            Self::ForceFail => "Simulate fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkflowNodeKind {
    Trigger {
        trigger: TriggerSpec,
    },
    Agent {
        prompt: String,
        #[serde(default)]
        model: String,
        #[serde(default = "default_thinking")]
        thinking: String,
        #[serde(default = "default_approval_mode")]
        approval_mode: String,
        #[serde(default)]
        tools: String,
        #[serde(default)]
        read_only: bool,
        #[serde(default)]
        max_cost_usd: Option<f64>,
        #[serde(default = "default_agent_timeout")]
        timeout_secs: u64,
    },
    Tests {
        command: String,
        #[serde(default)]
        subdir: String,
        #[serde(default = "default_test_timeout")]
        timeout_secs: u64,
        #[serde(default)]
        sim_outcome: SimMockOutcome,
    },
    Git {
        operation: GitOperation,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        commit_message: String,
        #[serde(default)]
        pr_title: String,
        #[serde(default)]
        pr_body: String,
        #[serde(default)]
        custom_args: String,
    },
    Condition {
        rule: ConditionRule,
        #[serde(default)]
        pattern: String,
    },
    Notify {
        title: String,
        body: String,
        #[serde(default = "default_notify_severity")]
        severity: String,
    },
}

fn default_thinking() -> String {
    "auto".to_string()
}

fn default_approval_mode() -> String {
    "yolo".to_string()
}

fn default_agent_timeout() -> u64 {
    600
}

fn default_test_timeout() -> u64 {
    300
}

fn default_notify_severity() -> String {
    "completed".to_string()
}

impl WorkflowNodeKind {
    pub fn type_key(&self) -> &'static str {
        match self {
            Self::Trigger { .. } => "trigger",
            Self::Agent { .. } => "agent",
            Self::Tests { .. } => "tests",
            Self::Git { .. } => "git",
            Self::Condition { .. } => "condition",
            Self::Notify { .. } => "notify",
        }
    }

    pub fn type_label(&self) -> &'static str {
        match self {
            Self::Trigger { .. } => "Trigger",
            Self::Agent { .. } => "OMP Agent",
            Self::Tests { .. } => "Tests",
            Self::Git { .. } => "Git",
            Self::Condition { .. } => "Condition",
            Self::Notify { .. } => "Notify",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Trigger { trigger } => trigger.short_label(),
            Self::Agent {
                prompt,
                model,
                read_only,
                ..
            } => {
                let first_line = prompt
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map(str::trim)
                    .unwrap_or("Configure prompt…");
                let prefix = if !model.trim().is_empty() {
                    format!("{} · ", model.trim())
                } else if *read_only {
                    "Read-only · ".to_string()
                } else {
                    String::new()
                };
                truncate_one_line(&format!("{prefix}{first_line}"), 56)
            }
            Self::Tests { command, .. } => {
                let cmd = command.trim();
                if cmd.is_empty() {
                    "Configure test command…".to_string()
                } else {
                    truncate_one_line(cmd, 56)
                }
            }
            Self::Git {
                operation,
                branch,
                commit_message,
                pr_title,
                custom_args,
                ..
            } => match operation {
                GitOperation::Status => "git status --short --branch".to_string(),
                GitOperation::Diff => "git diff --stat".to_string(),
                GitOperation::CreateBranch => {
                    let b = if branch.trim().is_empty() {
                        "auto/fix"
                    } else {
                        branch.trim()
                    };
                    format!("checkout -b {}", truncate_one_line(b, 36))
                }
                GitOperation::StageAndCommit => {
                    let msg = if commit_message.trim().is_empty() {
                        "chore: automated update"
                    } else {
                        commit_message.trim()
                    };
                    format!("commit \"{}\"", truncate_one_line(msg, 34))
                }
                GitOperation::Push => {
                    let b = if branch.trim().is_empty() {
                        "HEAD"
                    } else {
                        branch.trim()
                    };
                    format!("push origin {}", truncate_one_line(b, 34))
                }
                GitOperation::CreatePr => {
                    let title = if pr_title.trim().is_empty() {
                        "Automated PR"
                    } else {
                        pr_title.trim()
                    };
                    format!("gh pr create \"{}\"", truncate_one_line(title, 30))
                }
                GitOperation::Custom => format!("git {}", truncate_one_line(custom_args.trim(), 42)),
            },
            Self::Condition { rule, pattern } => {
                if rule.needs_pattern() && !pattern.trim().is_empty() {
                    format!("{}: {}", rule.label(), truncate_one_line(pattern.trim(), 28))
                } else {
                    rule.label().to_string()
                }
            }
            Self::Notify { title, .. } => {
                let t = title.trim();
                if t.is_empty() {
                    "Send TermEmu notification".to_string()
                } else {
                    truncate_one_line(t, 52)
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowNode {
    pub id: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub kind: WorkflowNodeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EdgeCondition {
    #[default]
    Always,
    OnSuccess,
    OnFailure,
}

impl EdgeCondition {
    pub const ALL: &[Self] = &[Self::Always, Self::OnSuccess, Self::OnFailure];

    pub fn label(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::OnSuccess => "On pass",
            Self::OnFailure => "On fail",
        }
    }

    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::Always => None,
            Self::OnSuccess => Some("Pass"),
            Self::OnFailure => Some("Fail"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Always => Self::OnSuccess,
            Self::OnSuccess => Self::OnFailure,
            Self::OnFailure => Self::Always,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub condition: EdgeCondition,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationWorkflow {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub enabled: bool,
    /// Empty string means use the active TermEmu workspace directory.
    #[serde(default)]
    pub cwd: String,
    pub nodes: Vec<WorkflowNode>,
    pub edges: Vec<WorkflowEdge>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    /// Last Unix minute (`timestamp_secs / 60`) fired by the scheduler so a cron expression
    /// never fires twice in the same minute.
    #[serde(default)]
    pub last_scheduled_minute: Option<i64>,
}

impl AutomationWorkflow {
    pub fn trigger_node(&self) -> Option<&WorkflowNode> {
        self.nodes
            .iter()
            .find(|n| matches!(n.kind, WorkflowNodeKind::Trigger { .. }))
    }

    pub fn trigger_spec(&self) -> TriggerSpec {
        self.trigger_node()
            .and_then(|n| match &n.kind {
                WorkflowNodeKind::Trigger { trigger } => Some(trigger.clone()),
                _ => None,
            })
            .unwrap_or(TriggerSpec::Manual)
    }

    pub fn node_by_id(&self, id: &str) -> Option<&WorkflowNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_by_id_mut(&mut self, id: &str) -> Option<&mut WorkflowNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn outgoing_edges(&self, node_id: &str) -> Vec<&WorkflowEdge> {
        self.edges.iter().filter(|e| e.from == node_id).collect()
    }

    pub fn incoming_edges(&self, node_id: &str) -> Vec<&WorkflowEdge> {
        self.edges.iter().filter(|e| e.to == node_id).collect()
    }

    pub fn next_node_id(&self, prefix: &str) -> String {
        let mut n = 1usize;
        loop {
            let candidate = format!("{prefix}_{n}");
            if !self.nodes.iter().any(|node| node.id == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    pub fn next_edge_id(&self) -> String {
        let mut n = 1usize;
        loop {
            let candidate = format!("edge_{n}");
            if !self.edges.iter().any(|e| e.id == candidate) {
                return candidate;
            }
            n += 1;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingAutomationEvent {
    pub id: Uuid,
    pub received_at_ms: u64,
    pub source: EventSource,
    pub event_type: String,
    #[serde(default)]
    pub repo_or_project: String,
    #[serde(default)]
    pub branch_or_channel: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub raw_json: String,
    #[serde(default)]
    pub matched_workflows: Vec<Uuid>,
    #[serde(default)]
    pub simulated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Live,
    Simulation,
}

impl RunMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Simulation => "Simulation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTriggerKind {
    Schedule,
    Event(EventSource),
    Manual,
}

impl RunTriggerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Schedule => "Schedule",
            Self::Event(src) => src.label(),
            Self::Manual => "Manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepRunStatus {
    Pending,
    Running,
    Succeeded,
    Warning,
    Failed,
    Skipped,
    Cancelled,
}

impl StepRunStatus {
    pub fn label(self, mode: RunMode) -> &'static str {
        match (self, mode) {
            (Self::Pending, _) => "Queued",
            (Self::Running, RunMode::Simulation) => "Simulating",
            (Self::Running, RunMode::Live) => "Running",
            (Self::Succeeded, RunMode::Simulation) => "Sim OK",
            (Self::Succeeded, RunMode::Live) => "Passed",
            (Self::Warning, RunMode::Simulation) => "Sim Warn",
            (Self::Warning, RunMode::Live) => "Warning",
            (Self::Failed, RunMode::Simulation) => "Sim Fail",
            (Self::Failed, RunMode::Live) => "Failed",
            (Self::Skipped, _) => "Skipped",
            (Self::Cancelled, _) => "Stopped",
        }
    }

    pub fn is_terminal_ok(self) -> bool {
        matches!(self, Self::Succeeded | Self::Warning)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRunRecord {
    pub node_id: String,
    pub node_label: String,
    pub node_type: String,
    pub status: StepRunStatus,
    pub started_at_ms: u64,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub command_preview: String,
    #[serde(default)]
    pub resolved_prompt: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub omp_session_id: Option<String>,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tokens_total: u64,
}

impl StepRunRecord {
    pub fn duration_ms(&self) -> u64 {
        let end = self.finished_at_ms.unwrap_or_else(automations_now_ms);
        end.saturating_sub(self.started_at_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Succeeded,
    Warning,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label(self, mode: RunMode) -> &'static str {
        match (self, mode) {
            (Self::Queued, _) => "Queued",
            (Self::Running, RunMode::Simulation) => "Simulating…",
            (Self::Running, RunMode::Live) => "Running…",
            (Self::Succeeded, RunMode::Simulation) => "Simulation passed",
            (Self::Succeeded, RunMode::Live) => "Succeeded",
            (Self::Warning, RunMode::Simulation) => "Simulation warnings",
            (Self::Warning, RunMode::Live) => "Completed with warnings",
            (Self::Failed, RunMode::Simulation) => "Simulation failed",
            (Self::Failed, RunMode::Live) => "Failed",
            (Self::Cancelled, _) => "Cancelled",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: Uuid,
    pub workflow_id: Uuid,
    pub workflow_name: String,
    pub mode: RunMode,
    pub trigger: RunTriggerKind,
    #[serde(default)]
    pub trigger_detail: String,
    #[serde(default)]
    pub cwd: String,
    pub status: RunStatus,
    pub started_at_ms: u64,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub steps: Vec<StepRunRecord>,
    #[serde(default)]
    pub traversed_edges: Vec<String>,
    #[serde(default)]
    pub total_cost_usd: f64,
    #[serde(default)]
    pub event_payload: Option<IncomingAutomationEvent>,
}

impl WorkflowRun {
    pub fn duration_ms(&self) -> u64 {
        let end = self.finished_at_ms.unwrap_or_else(automations_now_ms);
        end.saturating_sub(self.started_at_ms)
    }

    pub fn step_for_node(&self, node_id: &str) -> Option<&StepRunRecord> {
        self.steps.iter().find(|s| s.node_id == node_id)
    }

    pub fn warning_count(&self) -> usize {
        self.steps.iter().map(|s| s.warnings.len()).sum()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookSecrets {
    #[serde(default)]
    pub github: String,
    #[serde(default)]
    pub slack: String,
    #[serde(default)]
    pub linear: String,
    #[serde(default)]
    pub sentry: String,
}

impl WebhookSecrets {
    pub fn for_source(&self, source: EventSource) -> &str {
        match source {
            EventSource::GitHub => &self.github,
            EventSource::Slack => &self.slack,
            EventSource::Linear => &self.linear,
            EventSource::Sentry => &self.sentry,
        }
    }

    pub fn for_source_mut(&mut self, source: EventSource) -> &mut String {
        match source {
            EventSource::GitHub => &mut self.github,
            EventSource::Slack => &mut self.slack,
            EventSource::Linear => &mut self.linear,
            EventSource::Sentry => &mut self.sentry,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookServerConfig {
    #[serde(default = "default_webhook_enabled")]
    pub enabled: bool,
    #[serde(default = "default_webhook_port")]
    pub port: u16,
    #[serde(default)]
    pub secrets: WebhookSecrets,
}

fn default_webhook_enabled() -> bool {
    true
}

fn default_webhook_port() -> u16 {
    18765
}

impl Default for WebhookServerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: default_webhook_port(),
            secrets: WebhookSecrets::default(),
        }
    }
}

pub const MAX_RUN_HISTORY: usize = 500;
pub const MAX_EVENT_LOG: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationsStore {
    #[serde(default = "default_store_version")]
    pub version: u32,
    #[serde(default)]
    pub workflows: Vec<AutomationWorkflow>,
    #[serde(default)]
    pub runs: Vec<WorkflowRun>,
    #[serde(default)]
    pub event_logs: Vec<IncomingAutomationEvent>,
    #[serde(default)]
    pub webhook: WebhookServerConfig,
}

fn default_store_version() -> u32 {
    1
}

impl Default for AutomationsStore {
    fn default() -> Self {
        Self {
            version: default_store_version(),
            workflows: Vec::new(),
            runs: Vec::new(),
            event_logs: Vec::new(),
            webhook: WebhookServerConfig::default(),
        }
    }
}

pub fn truncate_one_line(s: &str, max_chars: usize) -> String {
    let single: String = s
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    let trimmed = single.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn format_duration_compact(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let total_secs = ms / 1000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs:02}s")
    }
}
