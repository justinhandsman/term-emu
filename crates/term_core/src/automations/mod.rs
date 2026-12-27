pub mod events;
pub mod graph;
pub mod model;
pub mod runner;
pub mod schedule;

pub use events::{
    AutomationWebhookServer, hmac_sha256_hex, matches_event_trigger, parse_incoming_event,
    post_event_to_local_webhook, sample_event_for_source, sample_webhook_payload, sha256,
    slack_url_verification_challenge, verify_webhook_signature,
};
pub use graph::{
    ValidationIssue, ValidationSeverity, auto_layout_workflow, render_template, topological_order,
    validate_workflow, would_create_cycle,
};
pub use model::{
    AutomationWorkflow, AutomationsStore, ConditionRule, EdgeCondition, EventSource,
    EventTriggerFilter, GitOperation, IncomingAutomationEvent, MAX_EVENT_LOG, MAX_RUN_HISTORY,
    RunMode, RunStatus, RunTriggerKind, ScheduleSpec, SimMockOutcome, StepRunRecord,
    StepRunStatus, TriggerSpec, WebhookSecrets, WebhookServerConfig, WorkflowEdge, WorkflowNode,
    WorkflowNodeKind, WorkflowRun, automations_now_ms, format_duration_compact, truncate_one_line,
};
pub use runner::{
    RunExecutionOptions, WorkflowNotifyPayload, build_omp_argv, execute_workflow_run,
};
pub use schedule::{
    CRON_PRESETS, CalendarEntry, CalendarEntryKind, CalendarViewMode, CivilDate, CivilDateTime,
    CronPreset, CronSchedule, build_calendar_entries, describe_cron_human, local_tz_offset_secs,
    parse_rfc822_tz_offset, schedule_due_minute,
};

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub fn default_automations_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("automations.json"))
}

pub fn load_automations_store(path: &Path) -> AutomationsStore {
    if !path.is_file() {
        return seed_starter_store();
    }
    match fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AutomationsStore>(&raw).ok())
    {
        Some(mut store) => {
            if store.workflows.is_empty() {
                store.workflows = starter_workflows();
            }
            store
        }
        None => seed_starter_store(),
    }
}

pub fn save_automations_store(path: &Path, store: &AutomationsStore) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut trimmed = store.clone();
    if trimmed.runs.len() > MAX_RUN_HISTORY {
        trimmed.runs.truncate(MAX_RUN_HISTORY);
    }
    if trimmed.event_logs.len() > MAX_EVENT_LOG {
        trimmed.event_logs.truncate(MAX_EVENT_LOG);
    }
    let data = serde_json::to_string_pretty(&trimmed)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, data).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

pub fn seed_starter_store() -> AutomationsStore {
    AutomationsStore {
        version: 1,
        workflows: starter_workflows(),
        runs: Vec::new(),
        event_logs: Vec::new(),
        webhook: WebhookServerConfig::default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowTemplateKind {
    BlankSchedule,
    GitHubPrReviewGate,
    SentryIncidentTriage,
    WeekdayHealthSweep,
    LinearIssueImplementer,
    SlackMentionHelper,
}

impl WorkflowTemplateKind {
    pub const ALL: &[Self] = &[
        Self::GitHubPrReviewGate,
        Self::SentryIncidentTriage,
        Self::WeekdayHealthSweep,
        Self::LinearIssueImplementer,
        Self::SlackMentionHelper,
        Self::BlankSchedule,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BlankSchedule => "Blank scheduled workflow",
            Self::GitHubPrReviewGate => "GitHub PR review & test gate",
            Self::SentryIncidentTriage => "Sentry error auto-triage + branch fix",
            Self::WeekdayHealthSweep => "Weekday repo health sweep",
            Self::LinearIssueImplementer => "Linear issue → implement & test",
            Self::SlackMentionHelper => "Slack @omp mention helper",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::BlankSchedule => "Start from a single cron trigger and OMP Agent step.",
            Self::GitHubPrReviewGate => "GitHub PR → OMP review → Tests → Pass/Fail recovery branch.",
            Self::SentryIncidentTriage => "Sentry issue → Git branch → OMP patch → Tests → Commit.",
            Self::WeekdayHealthSweep => "Mon–Fri 09:00 → Git status → Tests → OMP digest → Notify.",
            Self::LinearIssueImplementer => "Linear issue → Branch → OMP implement → Tests → PR.",
            Self::SlackMentionHelper => "Slack mention → Read-only OMP investigation → Notify.",
        }
    }
}

pub fn create_workflow_from_template(kind: WorkflowTemplateKind) -> AutomationWorkflow {
    let now = automations_now_ms();
    let mut wf = match kind {
        WorkflowTemplateKind::BlankSchedule => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "New Automation".to_string(),
            description: "Scheduled OMP Agent task.".to_string(),
            enabled: false,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "Schedule".to_string(),
                    x: 56.0,
                    y: 210.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Schedule(ScheduleSpec::default()),
                    },
                },
                WorkflowNode {
                    id: "agent_1".to_string(),
                    label: "OMP Agent".to_string(),
                    x: 352.0,
                    y: 210.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Inspect the repository in {{workspace.cwd}} and summarize recent changes and any open issues.".to_string(),
                        model: String::new(),
                        thinking: "auto".to_string(),
                        approval_mode: "write".to_string(),
                        tools: String::new(),
                        read_only: true,
                        max_cost_usd: Some(0.50),
                        timeout_secs: 300,
                    },
                },
            ],
            edges: vec![WorkflowEdge {
                id: "edge_1".to_string(),
                from: "trigger".to_string(),
                to: "agent_1".to_string(),
                condition: EdgeCondition::Always,
                label: String::new(),
            }],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
        WorkflowTemplateKind::GitHubPrReviewGate => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "PR Review & Test Gate".to_string(),
            description: "Reviews opened GitHub pull requests with OMP, runs tests, and drafts targeted fixes on failure.".to_string(),
            enabled: true,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "GitHub PR".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(EventTriggerFilter {
                            source: EventSource::GitHub,
                            event_types: vec!["pull_request".to_string()],
                            repo_or_project: String::new(),
                            branch_or_label: String::new(),
                            text_contains: String::new(),
                        }),
                    },
                },
                WorkflowNode {
                    id: "agent_review".to_string(),
                    label: "OMP Code Review".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Review {{event.title}} on branch {{event.branch}}.\nContext:\n{{event.body}}\n\nInspect the diff, flag correctness or security issues, and summarize findings concisely.".to_string(),
                        model: String::new(),
                        thinking: "high".to_string(),
                        approval_mode: "always-ask".to_string(),
                        tools: String::new(),
                        read_only: true,
                        max_cost_usd: Some(0.75),
                        timeout_secs: 360,
                    },
                },
                WorkflowNode {
                    id: "tests_ci".to_string(),
                    label: "Run Test Suite".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Tests {
                        command: "cargo test --workspace".to_string(),
                        subdir: String::new(),
                        timeout_secs: 300,
                        sim_outcome: SimMockOutcome::Auto,
                    },
                },
                WorkflowNode {
                    id: "agent_fix".to_string(),
                    label: "OMP Fix Failures".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Tests failed for {{event.title}}.\nTest output:\n{{prev.output}}\n\nDiagnose the root cause and apply a minimal fix.".to_string(),
                        model: String::new(),
                        thinking: "high".to_string(),
                        approval_mode: "yolo".to_string(),
                        tools: String::new(),
                        read_only: false,
                        max_cost_usd: Some(1.50),
                        timeout_secs: 600,
                    },
                },
                WorkflowNode {
                    id: "notify_ok".to_string(),
                    label: "Notify Ready".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "PR gate passed: {{event.title}}".to_string(),
                        body: "OMP review and workspace tests succeeded.".to_string(),
                        severity: "completed".to_string(),
                    },
                },
                WorkflowNode {
                    id: "notify_fix".to_string(),
                    label: "Notify Fix Ready".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "OMP drafted fix for {{event.title}}".to_string(),
                        body: "Review patched changes before committing.".to_string(),
                        severity: "needs-input".to_string(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "edge_1".to_string(),
                    from: "trigger".to_string(),
                    to: "agent_review".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_2".to_string(),
                    from: "agent_review".to_string(),
                    to: "tests_ci".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_3".to_string(),
                    from: "tests_ci".to_string(),
                    to: "notify_ok".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_4".to_string(),
                    from: "tests_ci".to_string(),
                    to: "agent_fix".to_string(),
                    condition: EdgeCondition::OnFailure,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_5".to_string(),
                    from: "agent_fix".to_string(),
                    to: "notify_fix".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
        WorkflowTemplateKind::SentryIncidentTriage => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "Sentry Incident Auto-Triage".to_string(),
            description: "Creates a fix branch on new Sentry issues, runs OMP to patch and add a regression test, verifies tests, and commits.".to_string(),
            enabled: true,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "Sentry Issue".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(EventTriggerFilter {
                            source: EventSource::Sentry,
                            event_types: vec!["issue".to_string(), "event_alert".to_string()],
                            repo_or_project: String::new(),
                            branch_or_label: "error".to_string(),
                            text_contains: String::new(),
                        }),
                    },
                },
                WorkflowNode {
                    id: "git_branch".to_string(),
                    label: "Create Fix Branch".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::CreateBranch,
                        branch: "fix/sentry-auto-triage".to_string(),
                        commit_message: String::new(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "agent_triage".to_string(),
                    label: "OMP Triage & Patch".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Investigate Sentry error: {{event.title}}\nDetails:\n{{event.body}}\nURL: {{event.url}}\n\nLocate the faulty code, fix the root cause, and add a focused unit test.".to_string(),
                        model: String::new(),
                        thinking: "high".to_string(),
                        approval_mode: "yolo".to_string(),
                        tools: String::new(),
                        read_only: false,
                        max_cost_usd: Some(2.00),
                        timeout_secs: 600,
                    },
                },
                WorkflowNode {
                    id: "tests_verify".to_string(),
                    label: "Verify Tests".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Tests {
                        command: "cargo test --workspace".to_string(),
                        subdir: String::new(),
                        timeout_secs: 300,
                        sim_outcome: SimMockOutcome::Auto,
                    },
                },
                WorkflowNode {
                    id: "git_commit".to_string(),
                    label: "Commit Fix".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::StageAndCommit,
                        branch: String::new(),
                        commit_message: "fix: resolve {{event.title}}".to_string(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "notify_done".to_string(),
                    label: "Notify Triage".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "Sentry fix committed".to_string(),
                        body: "{{event.title}} patched and verified on fix/sentry-auto-triage.".to_string(),
                        severity: "completed".to_string(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "edge_1".to_string(),
                    from: "trigger".to_string(),
                    to: "git_branch".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_2".to_string(),
                    from: "git_branch".to_string(),
                    to: "agent_triage".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_3".to_string(),
                    from: "agent_triage".to_string(),
                    to: "tests_verify".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_4".to_string(),
                    from: "tests_verify".to_string(),
                    to: "git_commit".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_5".to_string(),
                    from: "git_commit".to_string(),
                    to: "notify_done".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
        WorkflowTemplateKind::WeekdayHealthSweep => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "Weekday Repo Health Sweep".to_string(),
            description: "Scheduled weekday morning check inspecting git status, running tests, and generating an OMP summary.".to_string(),
            enabled: false,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "Weekdays 09:00".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Schedule(ScheduleSpec {
                            cron: "0 9 * * 1-5".to_string(),
                            timezone_offset_minutes: None,
                        }),
                    },
                },
                WorkflowNode {
                    id: "git_status".to_string(),
                    label: "Git Status".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::Status,
                        branch: String::new(),
                        commit_message: String::new(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "tests_sweep".to_string(),
                    label: "Run Checks".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Tests {
                        command: "cargo check --workspace".to_string(),
                        subdir: String::new(),
                        timeout_secs: 240,
                        sim_outcome: SimMockOutcome::Auto,
                    },
                },
                WorkflowNode {
                    id: "agent_digest".to_string(),
                    label: "OMP Morning Digest".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Produce a crisp 5-bullet repository health brief for {{workspace.cwd}}.\nGit status:\n{{steps.git_status.output}}\nBuild check:\n{{steps.tests_sweep.output}}".to_string(),
                        model: String::new(),
                        thinking: "low".to_string(),
                        approval_mode: "always-ask".to_string(),
                        tools: String::new(),
                        read_only: true,
                        max_cost_usd: Some(0.35),
                        timeout_secs: 180,
                    },
                },
                WorkflowNode {
                    id: "notify_digest".to_string(),
                    label: "Notify Digest".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "Morning Repo Health Digest".to_string(),
                        body: "{{prev.output}}".to_string(),
                        severity: "info".to_string(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "edge_1".to_string(),
                    from: "trigger".to_string(),
                    to: "git_status".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_2".to_string(),
                    from: "git_status".to_string(),
                    to: "tests_sweep".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_3".to_string(),
                    from: "tests_sweep".to_string(),
                    to: "agent_digest".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_4".to_string(),
                    from: "agent_digest".to_string(),
                    to: "notify_digest".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
        WorkflowTemplateKind::LinearIssueImplementer => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "Linear Issue Implementer".to_string(),
            description: "Picks up agent-ready Linear issues, creates a branch, implements with OMP, runs tests, and opens a PR.".to_string(),
            enabled: false,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "Linear Issue".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(EventTriggerFilter {
                            source: EventSource::Linear,
                            event_types: vec!["Issue".to_string()],
                            repo_or_project: String::new(),
                            branch_or_label: "agent-ready".to_string(),
                            text_contains: String::new(),
                        }),
                    },
                },
                WorkflowNode {
                    id: "git_branch".to_string(),
                    label: "Feature Branch".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::CreateBranch,
                        branch: "feat/linear-auto".to_string(),
                        commit_message: String::new(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "agent_impl".to_string(),
                    label: "OMP Implement".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Implement Linear issue {{event.title}}.\nSpecification:\n{{event.body}}\nLink: {{event.url}}\n\nWrite clean, idiomatic code and unit tests.".to_string(),
                        model: String::new(),
                        thinking: "high".to_string(),
                        approval_mode: "yolo".to_string(),
                        tools: String::new(),
                        read_only: false,
                        max_cost_usd: Some(3.00),
                        timeout_secs: 600,
                    },
                },
                WorkflowNode {
                    id: "tests_run".to_string(),
                    label: "Run Tests".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Tests {
                        command: "cargo test --workspace".to_string(),
                        subdir: String::new(),
                        timeout_secs: 300,
                        sim_outcome: SimMockOutcome::Auto,
                    },
                },
                WorkflowNode {
                    id: "git_commit".to_string(),
                    label: "Commit Changes".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::StageAndCommit,
                        branch: String::new(),
                        commit_message: "feat: {{event.title}}".to_string(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "git_pr".to_string(),
                    label: "Open PR".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::CreatePr,
                        branch: String::new(),
                        commit_message: String::new(),
                        pr_title: "{{event.title}}".to_string(),
                        pr_body: "Implements {{event.url}}\n\nTests verified by TermEmu workflow.".to_string(),
                        custom_args: String::new(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "edge_1".to_string(),
                    from: "trigger".to_string(),
                    to: "git_branch".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_2".to_string(),
                    from: "git_branch".to_string(),
                    to: "agent_impl".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_3".to_string(),
                    from: "agent_impl".to_string(),
                    to: "tests_run".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_4".to_string(),
                    from: "tests_run".to_string(),
                    to: "git_commit".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_5".to_string(),
                    from: "git_commit".to_string(),
                    to: "git_pr".to_string(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
        WorkflowTemplateKind::SlackMentionHelper => AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "Slack @omp Mention Helper".to_string(),
            description: "Responds to Slack @omp mentions by running a read-only OMP investigation and alerting TermEmu.".to_string(),
            enabled: false,
            cwd: String::new(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".to_string(),
                    label: "Slack Mention".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Event(EventTriggerFilter {
                            source: EventSource::Slack,
                            event_types: vec!["app_mention".to_string()],
                            repo_or_project: String::new(),
                            branch_or_label: String::new(),
                            text_contains: String::new(),
                        }),
                    },
                },
                WorkflowNode {
                    id: "agent_answer".to_string(),
                    label: "OMP Investigate".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Agent {
                        prompt: "Slack message from {{event.author}} in {{event.channel}}:\n{{event.body}}\n\nInvestigate the codebase in {{workspace.cwd}} and write a concise answer with file/line citations.".to_string(),
                        model: String::new(),
                        thinking: "medium".to_string(),
                        approval_mode: "always-ask".to_string(),
                        tools: String::new(),
                        read_only: true,
                        max_cost_usd: Some(0.50),
                        timeout_secs: 240,
                    },
                },
                WorkflowNode {
                    id: "notify_reply".to_string(),
                    label: "Notify Answer".to_string(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "Slack @omp reply ready".to_string(),
                        body: "{{prev.output}}".to_string(),
                        severity: "completed".to_string(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "edge_1".to_string(),
                    from: "trigger".to_string(),
                    to: "agent_answer".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "edge_2".to_string(),
                    from: "agent_answer".to_string(),
                    to: "notify_reply".to_string(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        },
    };
    auto_layout_workflow(&mut wf);
    wf
}

pub fn starter_workflows() -> Vec<AutomationWorkflow> {
    vec![
        create_workflow_from_template(WorkflowTemplateKind::GitHubPrReviewGate),
        create_workflow_from_template(WorkflowTemplateKind::SentryIncidentTriage),
        create_workflow_from_template(WorkflowTemplateKind::WeekdayHealthSweep),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn cron_parsing_and_calendar_projection_day_week_month() {
        let cron = CronSchedule::parse("0 9 * * 1-5").expect("valid weekday cron");
        // 2026-12-28 is Monday
        let mon = CivilDate::new(2026, 12, 28);
        assert_eq!(mon.weekday_sun0(), 1);
        let dt_ok = CivilDateTime {
            date: mon,
            hour: 9,
            minute: 0,
            second: 0,
        };
        assert!(cron.matches(dt_ok));
        // Saturday 2026-12-26 should not match 1-5
        let sat = CivilDate::new(2026, 12, 26);
        assert_eq!(sat.weekday_sun0(), 6);
        assert!(!cron.matches(CivilDateTime {
            date: sat,
            hour: 9,
            minute: 0,
            second: 0,
        }));

        // Project across full week Mon Dec 28..Mon Jan 4 (UTC offset 0) => exactly 5 weekday runs!
        let start_ms = mon.start_of_day_ms(0);
        let end_ms = mon.add_days(7).start_of_day_ms(0);
        let occ = cron.occurrences_in_range(start_ms, end_ms, 0, 50);
        assert_eq!(occ.len(), 5);

        // Month grid is always 42 cells starting on Monday
        let grid = CivilDate::new(2026, 12, 1).month_grid_42();
        assert_eq!(grid.len(), 42);
        assert_eq!(grid[0].weekday_mon0(), 0);
    }

    #[test]
    fn dag_validation_detects_cycles_and_unreachable_nodes() {
        let mut wf = create_workflow_from_template(WorkflowTemplateKind::GitHubPrReviewGate);
        let issues = validate_workflow(&wf);
        assert!(
            issues.iter().all(|i| i.severity != ValidationSeverity::Error),
            "starter template should be valid: {issues:?}"
        );

        // Adding a back-edge creates a cycle
        assert!(would_create_cycle(&wf, "tests_ci", "trigger"));
        wf.edges.push(WorkflowEdge {
            id: "cycle_edge".to_string(),
            from: "tests_ci".to_string(),
            to: "trigger".to_string(),
            condition: EdgeCondition::Always,
            label: String::new(),
        });
        let cyc_issues = validate_workflow(&wf);
        assert!(
            cyc_issues
                .iter()
                .any(|i| i.severity == ValidationSeverity::Error && i.message.contains("cycle"))
        );
    }

    #[test]
    fn webhook_parsing_hmac_verification_and_matching() {
        // GitHub HMAC-SHA256 verification
        let (mut headers, body) = sample_webhook_payload(EventSource::GitHub);
        let secret = "super-secret-gh";
        let sig = format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), body.as_bytes()));
        headers.insert("x-hub-signature-256".to_string(), sig);
        assert!(verify_webhook_signature(EventSource::GitHub, secret, &headers, body.as_bytes()).is_ok());
        assert!(verify_webhook_signature(EventSource::GitHub, "wrong", &headers, body.as_bytes()).is_err());

        let gh_ev = parse_incoming_event(EventSource::GitHub, &headers, &body, false);
        assert_eq!(gh_ev.event_type, "pull_request.opened");
        assert_eq!(gh_ev.repo_or_project, "acme/term-emu");
        assert_eq!(gh_ev.branch_or_channel, "feat/pty-resize-coalescing");

        let filter = EventTriggerFilter {
            source: EventSource::GitHub,
            event_types: vec!["pull_request".to_string()],
            repo_or_project: "term-emu".to_string(),
            branch_or_label: "needs-review".to_string(),
            text_contains: "PTY".to_string(),
        };
        assert!(matches_event_trigger(&filter, &gh_ev));

        // Slack URL verification challenge
        let slack_challenge = r#"{"type":"url_verification","challenge":"abc123xyz"}"#;
        assert_eq!(
            slack_url_verification_challenge(slack_challenge).as_deref(),
            Some("abc123xyz")
        );

        // Slack HMAC-SHA256
        let mut s_hdrs = HashMap::new();
        s_hdrs.insert("x-slack-request-timestamp".to_string(), "1700000000".to_string());
        let base = format!("v0:1700000000:{slack_challenge}");
        let s_sig = format!("v0={}", hmac_sha256_hex(b"slack-sec", base.as_bytes()));
        s_hdrs.insert("x-slack-signature".to_string(), s_sig);
        assert!(verify_webhook_signature(EventSource::Slack, "slack-sec", &s_hdrs, slack_challenge.as_bytes()).is_ok());

        // Linear & Sentry sample parsing
        let lin = sample_event_for_source(EventSource::Linear);
        assert!(lin.title.starts_with("ENG-412:"));
        assert_eq!(lin.repo_or_project, "ENG");

        let sen = sample_event_for_source(EventSource::Sentry);
        assert_eq!(sen.repo_or_project, "term-emu-desktop");
        assert!(sen.body.contains("terminal.rs:412"));
    }

    #[test]
    fn simulation_routes_pass_and_fail_branches_without_mutations() {
        let wf = create_workflow_from_template(WorkflowTemplateKind::GitHubPrReviewGate);
        let ev = sample_event_for_source(EventSource::GitHub);
        let dir = tempfile::tempdir().unwrap();

        // Pass path simulation
        let pass_run = execute_workflow_run(
            &wf,
            RunExecutionOptions {
                mode: RunMode::Simulation,
                trigger: RunTriggerKind::Event(EventSource::GitHub),
                trigger_detail: "Simulated GitHub PR".to_string(),
                fallback_cwd: dir.path().to_path_buf(),
                omp_binary_override: None,
                event: Some(ev.clone()),
                simulate_fail_branch: false,
                simulation_step_delay_ms: 0,
            },
            Arc::new(AtomicBool::new(false)),
            |_| {},
            |_| panic!("simulation must never send live notifications"),
        );
        assert!(matches!(pass_run.status, RunStatus::Succeeded | RunStatus::Warning));
        assert_eq!(
            pass_run.step_for_node("notify_ok").unwrap().status,
            StepRunStatus::Succeeded
        );
        assert_eq!(
            pass_run.step_for_node("agent_fix").unwrap().status,
            StepRunStatus::Skipped
        );
        assert!(
            pass_run
                .step_for_node("agent_review")
                .unwrap()
                .resolved_prompt
                .contains("PR #418")
        );

        // Fail path simulation: tests fail -> routes into OMP Fix Failures -> Notify Fix Ready!
        let fail_run = execute_workflow_run(
            &wf,
            RunExecutionOptions {
                mode: RunMode::Simulation,
                trigger: RunTriggerKind::Event(EventSource::GitHub),
                trigger_detail: "Simulated GitHub PR (fail path)".to_string(),
                fallback_cwd: dir.path().to_path_buf(),
                omp_binary_override: None,
                event: Some(ev),
                simulate_fail_branch: true,
                simulation_step_delay_ms: 0,
            },
            Arc::new(AtomicBool::new(false)),
            |_| {},
            |_| panic!("simulation must never send live notifications"),
        );
        assert_eq!(
            fail_run.step_for_node("tests_ci").unwrap().status,
            StepRunStatus::Failed
        );
        assert!(
            fail_run
                .step_for_node("agent_fix")
                .unwrap()
                .status
                .is_terminal_ok()
        );
        assert_eq!(
            fail_run.step_for_node("notify_fix").unwrap().status,
            StepRunStatus::Succeeded
        );
        assert_eq!(
            fail_run.step_for_node("notify_ok").unwrap().status,
            StepRunStatus::Skipped
        );
    }

    #[test]
    fn live_webhook_server_receives_and_normalizes_github_and_slack() {
        let received = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let rec_bg = Arc::clone(&received);
        let server = AutomationWebhookServer::start(
            0,
            WebhookSecrets::default(),
            move |ev, sim| {
                rec_bg.lock().push((ev, sim));
            },
        )
        .expect("bind ephemeral port");

        let port = server.addr.port();
        let (_, gh_body) = sample_webhook_payload(EventSource::GitHub);
        let resp = post_event_to_local_webhook(
            port,
            EventSource::GitHub,
            Some("pull_request"),
            &gh_body,
            true,
        )
        .expect("POST github webhook");
        assert!(resp.contains("\"accepted\":true"));
        assert!(resp.contains("\"simulate\":true"));

        let got = received.lock();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0.source, EventSource::GitHub);
        assert!(got[0].1);
    }

    #[test]
    fn live_runner_executes_real_git_tests_condition_and_notify_steps() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();

        // Initialize a real temporary git repo so Git steps run for real.
        let run_git = |args: &[&str]| {
            let st = std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .status()
                .expect("git installed");
            assert!(st.success(), "git {args:?} failed");
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.email", "test@term-emu.local"]);
        run_git(&["config", "user.name", "TermEmu Test"]);
        std::fs::write(cwd.join("hello.txt"), "initial\n").unwrap();
        run_git(&["add", "-A"]);
        run_git(&["commit", "-m", "init"]);

        let now = automations_now_ms();
        let wf = AutomationWorkflow {
            id: Uuid::new_v4(),
            name: "Live Git + Tests Pipeline".to_string(),
            description: "End-to-end live runner test".to_string(),
            enabled: true,
            cwd: cwd.to_string_lossy().into_owned(),
            nodes: vec![
                WorkflowNode {
                    id: "trigger".into(),
                    label: "Manual".into(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Trigger {
                        trigger: TriggerSpec::Manual,
                    },
                },
                WorkflowNode {
                    id: "git_branch".into(),
                    label: "Create Branch".into(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Git {
                        operation: GitOperation::CreateBranch,
                        branch: "auto/live-test".into(),
                        commit_message: String::new(),
                        pr_title: String::new(),
                        pr_body: String::new(),
                        custom_args: String::new(),
                    },
                },
                WorkflowNode {
                    id: "tests_ok".into(),
                    label: "Run Check".into(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Tests {
                        command: "echo 'test result: ok. 3 passed; 0 failed'".into(),
                        subdir: String::new(),
                        timeout_secs: 30,
                        sim_outcome: SimMockOutcome::Auto,
                    },
                },
                WorkflowNode {
                    id: "cond_ok".into(),
                    label: "Check Passed".into(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Condition {
                        rule: ConditionRule::OutputContains,
                        pattern: "3 passed".into(),
                    },
                },
                WorkflowNode {
                    id: "notify_done".into(),
                    label: "Notify".into(),
                    x: 0.0,
                    y: 0.0,
                    kind: WorkflowNodeKind::Notify {
                        title: "{{workflow.name}} passed".into(),
                        body: "Branch ready".into(),
                        severity: "completed".into(),
                    },
                },
            ],
            edges: vec![
                WorkflowEdge {
                    id: "e1".into(),
                    from: "trigger".into(),
                    to: "git_branch".into(),
                    condition: EdgeCondition::Always,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "e2".into(),
                    from: "git_branch".into(),
                    to: "tests_ok".into(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "e3".into(),
                    from: "tests_ok".into(),
                    to: "cond_ok".into(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
                WorkflowEdge {
                    id: "e4".into(),
                    from: "cond_ok".into(),
                    to: "notify_done".into(),
                    condition: EdgeCondition::OnSuccess,
                    label: String::new(),
                },
            ],
            created_at_ms: now,
            updated_at_ms: now,
            last_scheduled_minute: None,
        };

        let notifications = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let n_cb = Arc::clone(&notifications);
        let run = execute_workflow_run(
            &wf,
            RunExecutionOptions {
                mode: RunMode::Live,
                trigger: RunTriggerKind::Manual,
                trigger_detail: "Unit test live run".into(),
                fallback_cwd: cwd.to_path_buf(),
                omp_binary_override: None,
                event: None,
                simulate_fail_branch: false,
                simulation_step_delay_ms: 0,
            },
            Arc::new(AtomicBool::new(false)),
            |_| {},
            move |payload| n_cb.lock().push(payload),
        );

        assert_eq!(run.status, RunStatus::Succeeded);
        assert_eq!(run.step_for_node("git_branch").unwrap().status, StepRunStatus::Succeeded);
        assert_eq!(run.step_for_node("tests_ok").unwrap().status, StepRunStatus::Succeeded);
        assert!(run.step_for_node("tests_ok").unwrap().summary.contains("3 passed"));
        assert_eq!(run.step_for_node("cond_ok").unwrap().status, StepRunStatus::Succeeded);
        assert_eq!(run.step_for_node("notify_done").unwrap().status, StepRunStatus::Succeeded);

        // Verify git actually switched to the created branch.
        let ctx = crate::workspace::detect_git_context(cwd).expect("git context");
        assert_eq!(ctx.branch.as_deref(), Some("auto/live-test"));

        // Verify Notify step actually emitted notification payload with interpolated workflow name.
        let notifs = notifications.lock();
        assert_eq!(notifs.len(), 1);
        assert_eq!(notifs[0].title, "Live Git + Tests Pipeline passed");
    }

    #[test]
    fn omp_argv_builder_and_store_roundtrip_and_calendar_filtering() {
        let argv = build_omp_argv(
            Some(Path::new("/usr/local/bin/omp")),
            Path::new("/tmp/repo"),
            "11111111-2222-3333-4444-555555555555",
            "claude-sonnet",
            "high",
            "yolo",
            "",
            true,
            Some(1.25),
            240,
        );
        assert!(argv.contains(&"--session-id".to_string()));
        assert!(argv.contains(&"11111111-2222-3333-4444-555555555555".to_string()));
        assert!(argv.contains(&"--model".to_string()));
        assert!(argv.contains(&"--thinking".to_string()));
        assert!(argv.contains(&"--no-tools".to_string()));
        assert!(argv.contains(&"--max-cost".to_string()));
        assert!(argv.contains(&"1.25".to_string()));

        // Store persistence round-trip
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("automations.json");
        let mut store = seed_starter_store();
        let day = CivilDate::new(2026, 12, 28);
        let run_ts = CivilDateTime {
            date: day,
            hour: 10,
            minute: 30,
            second: 0,
        }
        .to_unix_ms(0);
        store.runs.push(WorkflowRun {
            id: Uuid::new_v4(),
            workflow_id: store.workflows[0].id,
            workflow_name: store.workflows[0].name.clone(),
            mode: RunMode::Simulation,
            trigger: RunTriggerKind::Event(EventSource::GitHub),
            trigger_detail: "Sim run".into(),
            cwd: "/tmp".into(),
            status: RunStatus::Succeeded,
            started_at_ms: run_ts,
            finished_at_ms: Some(run_ts + 500),
            steps: Vec::new(),
            traversed_edges: Vec::new(),
            total_cost_usd: 0.0,
            event_payload: None,
        });
        save_automations_store(&store_path, &store).expect("save store");
        let loaded = load_automations_store(&store_path);
        assert_eq!(loaded.workflows.len(), store.workflows.len());
        assert_eq!(loaded.runs.len(), 1);

        // Calendar filtering (with vs without simulations & upcoming)
        let start_ms = day.start_of_day_ms(0);
        let end_ms = day.add_days(7).start_of_day_ms(0);
        let all_entries = build_calendar_entries(
            &loaded.workflows,
            &loaded.runs,
            start_ms,
            end_ms,
            start_ms,
            0,
            true,
            true,
        );
        // 1 sim run + 5 weekday scheduled runs for WeekdayHealthSweep = 6 entries
        assert_eq!(all_entries.len(), 6);

        let no_sim = build_calendar_entries(
            &loaded.workflows,
            &loaded.runs,
            start_ms,
            end_ms,
            start_ms,
            0,
            true,
            false,
        );
        assert_eq!(no_sim.len(), 5);

        let no_upcoming = build_calendar_entries(
            &loaded.workflows,
            &loaded.runs,
            start_ms,
            end_ms,
            start_ms,
            0,
            false,
            true,
        );
        assert_eq!(no_upcoming.len(), 1);
    }
}
