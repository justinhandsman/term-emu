use crate::agent::{PlanStep, PlanStepStatus};
use crate::kanban::{IssueSyncProvider, KanbanTask, TaskColumn, TaskPriority, today_utc_ymd};
use crate::split_tree::PaneId;
use crate::workspace::SpaceId;
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

/// Maximum number of read item IDs persisted to disk so `inbox_read.json` stays bounded.
pub const MAX_PERSISTED_READ_IDS: usize = 500;

/// Origin tracker for a unified Work Inbox item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxSource {
    GitHubPr,
    GitHubIssue,
    Linear,
    Jira,
    LocalTask,
    Agent,
    Todo,
    Notification,
    Automation,
}

impl InboxSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHubPr => "GitHub PR",
            Self::GitHubIssue => "GitHub Issue",
            Self::Linear => "Linear",
            Self::Jira => "Jira",
            Self::LocalTask => "Local Task",
            Self::Agent => "Agent",
            Self::Todo => "Todo",
            Self::Notification => "Notification",
            Self::Automation => "Automation",
        }
    }
}

/// Typed diagnostic returned when fetching GitHub PRs via `gh` fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxFetchError {
    GhNotInstalled,
    GhUnauthenticated(String),
    NotGitHubRepo(String),
    CommandFailed(String),
}

impl fmt::Display for InboxFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GhNotInstalled => write!(f, "GitHub CLI (`gh`) is not installed"),
            Self::GhUnauthenticated(detail) => {
                if detail.trim().is_empty() {
                    write!(f, "GitHub CLI is not authenticated")
                } else {
                    write!(f, "GitHub CLI authentication required: {detail}")
                }
            }
            Self::NotGitHubRepo(detail) => {
                if detail.trim().is_empty() {
                    write!(f, "Current directory is not a GitHub repository")
                } else {
                    write!(f, "Not a GitHub repository: {detail}")
                }
            }
            Self::CommandFailed(detail) => {
                if detail.trim().is_empty() {
                    write!(f, "GitHub CLI command failed")
                } else {
                    write!(f, "{detail}")
                }
            }
        }
    }
}

impl std::error::Error for InboxFetchError {}

/// Unified work item aggregated from Agents, GitHub PRs/Issues, Linear, Jira, local Kanban tasks,
/// Todos (agent plans & subtasks), Notifications, and Automations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxItem {
    pub id: String,
    pub source: InboxSource,
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub checks_summary: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub updated_ms: Option<u64>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub pane_id: Option<PaneId>,
    #[serde(default)]
    pub space_id: Option<SpaceId>,
    #[serde(default)]
    pub task_id: Option<Uuid>,
    #[serde(default)]
    pub is_urgent: bool,
}

/// Snapshot of a live Coding Agent pane for aggregation into the unified Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxAgentSnapshot {
    pub pane_id: PaneId,
    pub space_id: SpaceId,
    pub space_name: String,
    pub title: String,
    pub backend_label: String,
    pub status_label: String, // "Needs Approval", "Running", "Completed", "Error"
    pub summary: String,
    pub needs_attention: bool,
    pub is_error: bool,
    pub is_running: bool,
    pub updated_ms: u64,
    pub plan_steps: Vec<PlanStep>,
    pub subagent_count: usize,
    pub running_subagents: usize,
}

/// Recent workspace notification, terminal alert, permission request, or automation run entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxNotificationEntry {
    pub id: String,
    pub title: String,
    pub body: String,
    pub category: String, // "Notification", "Terminal", "Automation", "Permission"
    pub is_error: bool,
    pub is_automation: bool,
    pub pane_id: Option<PaneId>,
    pub space_id: Option<SpaceId>,
    pub timestamp_ms: u64,
}

fn agent_key_from_backend(backend_label: &str) -> String {
    let trimmed = backend_label.trim();
    if trimmed.is_empty() {
        return "AGENT".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("emu") {
        return "EMU".to_string();
    }
    let first_word = trimmed
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find(|part| !part.is_empty())
        .unwrap_or("AGENT");
    let upper: String = first_word.chars().take(8).collect::<String>().to_ascii_uppercase();
    if upper.is_empty() {
        "AGENT".to_string()
    } else {
        upper
    }
}

/// Converts live Coding Agent pane snapshots into `InboxSource::Agent` items
/// plus `InboxSource::Todo` items for every incomplete `PlanStep` in each agent's plan checklist.
pub fn inbox_items_from_agents(agents: &[InboxAgentSnapshot]) -> Vec<InboxItem> {
    let mut items = Vec::with_capacity(agents.len());
    for agent in agents {
        let key = agent_key_from_backend(&agent.backend_label);
        let agent_title = if agent.title.trim().is_empty() {
            if agent.backend_label.trim().is_empty() {
                "Agent session".to_string()
            } else {
                format!("{} session", agent.backend_label.trim())
            }
        } else {
            agent.title.trim().to_string()
        };
        let state = if agent.status_label.trim().is_empty() {
            if agent.needs_attention {
                "Needs Approval".to_string()
            } else if agent.is_error {
                "Error".to_string()
            } else if agent.is_running {
                "Running".to_string()
            } else {
                "Done".to_string()
            }
        } else {
            agent.status_label.trim().to_string()
        };

        let is_urgent = agent.needs_attention || agent.is_error;
        let unread = agent.needs_attention || agent.is_error || !agent.is_running;
        let updated_ms = (agent.updated_ms > 0).then_some(agent.updated_ms);
        let space_label = agent.space_name.trim();

        let mut labels = Vec::new();
        if !space_label.is_empty() {
            labels.push(space_label.to_string());
        }
        if !agent.backend_label.trim().is_empty() {
            labels.push(agent.backend_label.trim().to_string());
        }
        if agent.subagent_count > 0 {
            if agent.running_subagents > 0 {
                labels.push(format!(
                    "{}/{} subagents active",
                    agent.running_subagents, agent.subagent_count
                ));
            } else {
                labels.push(format!(
                    "{} {}",
                    agent.subagent_count,
                    if agent.subagent_count == 1 {
                        "subagent"
                    } else {
                        "subagents"
                    }
                ));
            }
        }

        let mut body_sections = Vec::new();
        if !agent.summary.trim().is_empty() {
            body_sections.push(agent.summary.trim().to_string());
        }
        if agent.subagent_count > 0 {
            body_sections.push(format!(
                "**Subagents:** {} total ({} running)",
                agent.subagent_count, agent.running_subagents
            ));
        }
        if !agent.plan_steps.is_empty() {
            let mut plan_lines = vec!["### Plan".to_string()];
            for step in &agent.plan_steps {
                let marker = match step.status {
                    PlanStepStatus::Completed => "[x]",
                    PlanStepStatus::Skipped => "[-]",
                    PlanStepStatus::InProgress => "[~]",
                    PlanStepStatus::Pending => "[ ]",
                };
                plan_lines.push(format!("- {marker} {}", step.label.trim()));
            }
            body_sections.push(plan_lines.join("\n"));
        }

        items.push(InboxItem {
            id: format!("agent:{}", agent.pane_id.0),
            source: InboxSource::Agent,
            key,
            title: agent_title.clone(),
            author: (!space_label.is_empty()).then(|| space_label.to_string()),
            state,
            url: String::new(),
            body: body_sections.join("\n\n"),
            checks_summary: None,
            branch: None,
            updated_at: None,
            updated_ms,
            labels,
            unread,
            pane_id: Some(agent.pane_id),
            space_id: Some(agent.space_id),
            task_id: None,
            is_urgent,
        });

        for (idx, step) in agent.plan_steps.iter().enumerate() {
            if matches!(
                step.status,
                PlanStepStatus::Completed | PlanStepStatus::Skipped
            ) {
                continue;
            }
            let step_title = step.label.trim();
            if step_title.is_empty() {
                continue;
            }
            let step_id = if step.id.trim().is_empty() {
                idx.to_string()
            } else {
                step.id.trim().to_string()
            };
            let step_state = match step.status {
                PlanStepStatus::InProgress => "In Progress",
                _ => "Todo",
            };
            let mut todo_labels = Vec::new();
            if !space_label.is_empty() {
                todo_labels.push(space_label.to_string());
            }
            todo_labels.push("Agent Plan".to_string());
            let body = if space_label.is_empty() {
                format!(
                    "Unfinished plan step in **{}** ({}).",
                    agent_title,
                    agent.backend_label.trim()
                )
            } else {
                format!(
                    "Unfinished plan step in **{}** ({}) · space **{}**.",
                    agent_title,
                    agent.backend_label.trim(),
                    space_label
                )
            };

            items.push(InboxItem {
                id: format!("agent-todo:{}:{step_id}", agent.pane_id.0),
                source: InboxSource::Todo,
                key: format!("PLAN-{}", idx + 1),
                title: step_title.to_string(),
                author: (!space_label.is_empty()).then(|| space_label.to_string()),
                state: step_state.to_string(),
                url: String::new(),
                body,
                checks_summary: None,
                branch: None,
                updated_at: None,
                updated_ms,
                labels: todo_labels,
                unread: true,
                pane_id: Some(agent.pane_id),
                space_id: Some(agent.space_id),
                task_id: None,
                is_urgent,
            });
        }
    }
    items
}

/// Emits `InboxSource::Todo` items for every uncompleted `KanbanSubtask` on non-Done tasks.
pub fn inbox_items_from_task_subtasks(tasks: &[KanbanTask], space_id: SpaceId) -> Vec<InboxItem> {
    let today = today_utc_ymd();
    let mut items = Vec::new();
    for task in tasks {
        if task.column == TaskColumn::Done || task.subtasks.is_empty() {
            continue;
        }
        let parent_key = if let Some(ext) = &task.external {
            ext.key.clone()
        } else {
            let short_id: String = task
                .id
                .simple()
                .to_string()
                .chars()
                .take(6)
                .collect::<String>()
                .to_ascii_uppercase();
            format!("TASK-{short_id}")
        };
        let parent_urgent = task.priority == TaskPriority::Urgent || task.is_overdue(&today);
        let effective_ms = task.effective_updated_ms();
        let parent_url = task
            .external
            .as_ref()
            .map(|e| e.url.clone())
            .unwrap_or_default();

        for (idx, subtask) in task.subtasks.iter().enumerate() {
            if subtask.done {
                continue;
            }
            let sub_title = subtask.title.trim();
            if sub_title.is_empty() {
                continue;
            }
            let mut body = format!("Subtask of **{}** (`{parent_key}`)", task.title.trim());
            if !task.description.trim().is_empty() {
                body.push_str("\n\n");
                body.push_str(task.description.trim());
            }
            items.push(InboxItem {
                id: format!("subtask:{}:{}", task.id, subtask.id),
                source: InboxSource::Todo,
                key: format!("{parent_key}·{}", idx + 1),
                title: sub_title.to_string(),
                author: task.effective_assignee().map(str::to_string),
                state: task.column.label().to_string(),
                url: parent_url.clone(),
                body,
                checks_summary: None,
                branch: task.effective_branch_name().map(str::to_string),
                updated_at: None,
                updated_ms: (effective_ms > 0).then_some(effective_ms),
                labels: vec![
                    format!("Subtask · {parent_key}"),
                    format!("{} priority", task.priority.label()),
                ],
                unread: true,
                pane_id: task.linked_pane_id,
                space_id: Some(space_id),
                task_id: Some(task.id),
                is_urgent: parent_urgent,
            });
        }
    }
    items
}

/// Converts workspace notifications, terminal alerts, permission alerts, and automation runs
/// into `InboxSource::Notification` or `InboxSource::Automation` items.
pub fn inbox_items_from_notifications(entries: &[InboxNotificationEntry]) -> Vec<InboxItem> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let (source, id_prefix) = if entry.is_automation {
            (InboxSource::Automation, "auto")
        } else {
            (InboxSource::Notification, "notif")
        };
        let raw_id = entry.id.trim();
        let id = if raw_id.starts_with("auto:") || raw_id.starts_with("notif:") {
            raw_id.to_string()
        } else {
            format!("{id_prefix}:{raw_id}")
        };
        let category = entry.category.trim();
        let key = if entry.is_automation {
            "AUTO".to_string()
        } else if !category.is_empty() {
            category.to_ascii_uppercase()
        } else {
            "ALERT".to_string()
        };
        let title = if entry.title.trim().is_empty() {
            entry
                .body
                .lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Workspace Notification")
                .to_string()
        } else {
            entry.title.trim().to_string()
        };
        let state = if entry.is_error {
            "Error".to_string()
        } else if entry.is_automation && category == "Automation launch" {
            "Dispatched".to_string()
        } else if entry.is_automation {
            "Completed".to_string()
        } else if category.eq_ignore_ascii_case("permission") {
            "Needs Approval".to_string()
        } else {
            "Alert".to_string()
        };
        let labels = if !category.is_empty() {
            vec![category.to_string()]
        } else {
            Vec::new()
        };
        let is_urgent = entry.is_error || category.eq_ignore_ascii_case("permission");

        items.push(InboxItem {
            id,
            source,
            key,
            title,
            author: None,
            state,
            url: String::new(),
            body: entry.body.clone(),
            checks_summary: None,
            branch: None,
            updated_at: None,
            updated_ms: (entry.timestamp_ms > 0).then_some(entry.timestamp_ms),
            labels,
            unread: true,
            pane_id: entry.pane_id,
            space_id: entry.space_id,
            task_id: None,
            is_urgent,
        });
    }
    items
}

/// Converts synced Linear and Jira `KanbanTask` cards into unified `InboxItem`s.
/// Local-only tasks without an external issue reference are skipped.
pub fn inbox_items_from_kanban(tasks: &[KanbanTask]) -> Vec<InboxItem> {
    let today = today_utc_ymd();
    let mut items = Vec::new();
    for task in tasks {
        let Some(ext) = &task.external else {
            continue;
        };
        let (source, prefix) = match ext.provider {
            IssueSyncProvider::Linear => (InboxSource::Linear, "linear"),
            IssueSyncProvider::Jira => (InboxSource::Jira, "jira"),
        };
        let id_suffix = if ext.external_id.trim().is_empty() {
            ext.key.trim()
        } else {
            ext.external_id.trim()
        };
        let state = if ext.remote_status.trim().is_empty() {
            task.column.label().to_string()
        } else {
            ext.remote_status.trim().to_string()
        };

        let effective_ms = task.effective_updated_ms();
        let is_urgent = task.column != TaskColumn::Done
            && (task.priority == TaskPriority::Urgent || task.is_overdue(&today));
        items.push(InboxItem {
            id: format!("{prefix}:{id_suffix}"),
            source,
            key: ext.key.clone(),
            title: task.title.clone(),
            author: task.effective_assignee().map(str::to_string),
            state,
            url: ext.url.clone(),
            body: task.description.clone(),
            checks_summary: None,
            branch: task.effective_branch_name().map(str::to_string),
            updated_at: None,
            updated_ms: (effective_ms > 0).then_some(effective_ms),
            labels: ext.labels.clone(),
            unread: task.column != TaskColumn::Done,
            pane_id: task.linked_pane_id,
            space_id: None,
            task_id: Some(task.id),
            is_urgent,
        });
    }
    items
}

/// Converts local-only `KanbanTask` cards (those without an external Linear/Jira link)
/// into `InboxItem`s so Work Inbox remains actionable offline and in non-GitHub repos.
pub fn local_task_inbox_items(tasks: &[KanbanTask]) -> Vec<InboxItem> {
    let today = today_utc_ymd();
    let mut items = Vec::new();
    for task in tasks {
        if task.external.is_some() {
            continue;
        }
        let short_id: String = task
            .id
            .simple()
            .to_string()
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase();

        let effective_ms = task.effective_updated_ms();
        let is_urgent = task.column != TaskColumn::Done
            && (task.priority == TaskPriority::Urgent || task.is_overdue(&today));
        items.push(InboxItem {
            id: format!("local:{}", task.id),
            source: InboxSource::LocalTask,
            key: format!("TASK-{short_id}"),
            title: task.title.clone(),
            author: task.effective_assignee().map(str::to_string),
            state: task.column.label().to_string(),
            url: String::new(),
            body: task.description.clone(),
            checks_summary: None,
            branch: None,
            updated_at: None,
            updated_ms: (effective_ms > 0).then_some(effective_ms),
            labels: vec![format!("{} priority", task.priority.label())],
            unread: task.column != TaskColumn::Done,
            pane_id: task.linked_pane_id,
            space_id: None,
            task_id: Some(task.id),
            is_urgent,
        });
    }
    items
}

/// Parses JSON output from
/// `gh pr list --json number,title,url,state,author,body,statusCheckRollup,headRefName,updatedAt,labels`.
pub fn parse_gh_pr_list_json(raw: &str) -> Result<Vec<InboxItem>> {
    let parsed: Value =
        serde_json::from_str(raw).context("failed to parse gh pr list JSON output")?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| anyhow!("expected JSON array from gh pr list"))?;

    let mut items = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(number) = obj.get("number").and_then(Value::as_u64) else {
            continue;
        };
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let state = obj
            .get("state")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("OPEN")
            .to_string();
        let body = obj
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let author = obj.get("author").and_then(|a| {
            if let Some(s) = a.as_str() {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            } else {
                a.get("login")
                    .or_else(|| a.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            }
        });

        let checks_summary = obj
            .get("statusCheckRollup")
            .and_then(Value::as_array)
            .and_then(|checks| summarize_status_checks(checks));

        let branch = obj
            .get("headRefName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let updated_at = obj
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let updated_ms = updated_at.as_deref().and_then(parse_iso8601_utc_ms);

        let labels = obj
            .get("labels")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        v.as_str()
                            .or_else(|| v.get("name").and_then(Value::as_str))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let unread =
            !state.eq_ignore_ascii_case("MERGED") && !state.eq_ignore_ascii_case("CLOSED");

        items.push(InboxItem {
            id: format!("gh-pr-{number}"),
            source: InboxSource::GitHubPr,
            key: format!("#{number}"),
            title,
            author,
            state,
            url,
            body,
            checks_summary,
            branch,
            updated_at,
            updated_ms,
            labels,
            unread,
            pane_id: None,
            space_id: None,
            task_id: None,
            is_urgent: false,
        });
    }

    Ok(items)
}

fn summarize_status_checks(checks: &[Value]) -> Option<String> {
    if checks.is_empty() {
        return None;
    }

    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut pending = 0usize;
    let mut total = 0usize;

    for check in checks {
        let Some(obj) = check.as_object() else {
            continue;
        };
        total += 1;
        let outcome = obj
            .get("conclusion")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| obj.get("state").and_then(Value::as_str))
            .or_else(|| obj.get("status").and_then(Value::as_str))
            .unwrap_or("");

        match outcome.to_ascii_uppercase().as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => passed += 1,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" | "STALE" => failed += 1,
            _ => pending += 1,
        }
    }

    if total == 0 {
        return None;
    }

    if failed > 0 && pending > 0 {
        Some(format!(
            "{failed} failed, {pending} pending, {passed}/{total} passed"
        ))
    } else if failed > 0 {
        Some(format!("{failed} failed, {passed}/{total} passed"))
    } else if pending > 0 {
        Some(format!("{pending} pending, {passed}/{total} passed"))
    } else {
        Some(format!("{passed}/{total} passed"))
    }
}

/// Classifies a non-zero `gh` CLI invocation into a typed `InboxFetchError`.
pub fn classify_gh_failure(stderr: &str, stdout: &str, exit_code: Option<i32>) -> InboxFetchError {
    let trimmed_err = stderr.trim();
    let trimmed_out = stdout.trim();
    let detail = if !trimmed_err.is_empty() {
        trimmed_err.to_string()
    } else if !trimmed_out.is_empty() {
        trimmed_out.to_string()
    } else if let Some(code) = exit_code {
        format!("gh exited with status code {code}")
    } else {
        "gh terminated unexpectedly".to_string()
    };

    let lower = detail.to_ascii_lowercase();

    if lower.contains("gh auth login")
        || lower.contains("not logged into")
        || lower.contains("to get started with github cli")
        || lower.contains("authentication failed")
        || lower.contains("bad credentials")
        || lower.contains("http 401")
        || lower.contains("gh_token")
    {
        return InboxFetchError::GhUnauthenticated(detail);
    }

    if lower.contains("not a git repository")
        || lower.contains("no git remotes")
        || lower.contains("none of the git remotes")
        || lower.contains("could not resolve to a repository")
        || lower.contains("no default remote")
        || lower.contains("failed to run git")
        || lower.contains("not a github")
    {
        return InboxFetchError::NotGitHubRepo(detail);
    }

    InboxFetchError::CommandFailed(detail)
}

/// Fetches open pull requests for `cwd` via `gh pr list`, returning a typed diagnostic error
/// when `gh` is missing, unauthenticated, run outside a GitHub repository, or fails.
pub fn fetch_github_inbox_prs_checked(cwd: &Path) -> Result<Vec<InboxItem>, InboxFetchError> {
    if !cwd.is_dir() {
        return Err(InboxFetchError::NotGitHubRepo(format!(
            "Directory does not exist: {}",
            cwd.display()
        )));
    }

    let output = Command::new("gh")
        .args([
            "pr",
            "list",
            "--limit",
            "25",
            "--json",
            "number,title,url,state,author,body,statusCheckRollup,headRefName,updatedAt,labels",
        ])
        .current_dir(cwd)
        .output()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                InboxFetchError::GhNotInstalled
            } else {
                InboxFetchError::CommandFailed(format!("Failed to run gh: {err}"))
            }
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(classify_gh_failure(&stderr, &stdout, output.status.code()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_gh_pr_list_json(&stdout)
        .map_err(|err| InboxFetchError::CommandFailed(format!("Invalid gh output: {err}")))
}

/// Fetches open pull requests for `repo_root` via `gh pr list`.
/// Gracefully returns an empty `Vec` if `gh` is unavailable, unauthenticated, or not in a GitHub repo.
pub fn fetch_github_inbox_prs(repo_root: &Path) -> Vec<InboxItem> {
    fetch_github_inbox_prs_checked(repo_root).unwrap_or_default()
}

/// Resolves the default persistence path for Work Inbox read item IDs:
/// `~/.config/term-emu/inbox_read.json`.
pub fn default_inbox_read_path() -> PathBuf {
    dirs::home_dir()
        .map(|home| home.join(".config").join("term-emu").join("inbox_read.json"))
        .or_else(|| dirs::config_dir().map(|d| d.join("term-emu").join("inbox_read.json")))
        .unwrap_or_else(|| PathBuf::from(".term-emu/inbox_read.json"))
}

/// Loads persisted read item IDs from `path`, returning an empty set if missing or unreadable.
pub fn load_read_ids_from(path: &Path) -> HashSet<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return HashSet::new();
    };
    let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw) else {
        return HashSet::new();
    };
    parsed
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .take(MAX_PERSISTED_READ_IDS)
        .collect()
}

/// Atomically persists a bounded set of read item IDs to `path`.
pub fn save_read_ids_to(path: &Path, ids: &HashSet<String>) -> Result<()> {
    let parent = path
        .parent()
        .context("inbox read state path missing parent directory")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create config dir {}", parent.display()))?;

    let mut ordered: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    ordered.sort_unstable();
    ordered.truncate(MAX_PERSISTED_READ_IDS);

    let json =
        serde_json::to_string_pretty(&ordered).context("failed to serialize inbox read IDs")?;
    let tmp_path = parent.join(format!(".inbox_read.{}.tmp", Uuid::new_v4()));
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write temp inbox read file {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to replace inbox read file {}",
                path.display()
            )
        });
    }
    Ok(())
}

/// Loads persisted Work Inbox read IDs from `~/.config/term-emu/inbox_read.json`.
pub fn load_read_ids() -> HashSet<String> {
    load_read_ids_from(&default_inbox_read_path())
}

/// Persists Work Inbox read IDs to `~/.config/term-emu/inbox_read.json`.
pub fn save_read_ids(ids: &HashSet<String>) -> Result<()> {
    save_read_ids_to(&default_inbox_read_path(), ids)
}

type InboxArchives = std::collections::BTreeMap<PathBuf, HashSet<String>>;

fn inbox_archive_path() -> Result<PathBuf> {
    let path = default_inbox_read_path().with_file_name("inbox_archived.json");
    // Unlike read markers, never fall back to a path relative to the project.
    anyhow::ensure!(
        path.is_absolute(),
        "no user config directory for inbox archive"
    );
    Ok(path)
}

fn read_archives(path: &Path) -> Result<InboxArchives> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid inbox archive {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(InboxArchives::new()),
        Err(err) => Err(err).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Loads the canonical project root's archived IDs from user config. Missing state is empty.
pub fn load_archived_ids(root: &Path) -> Result<HashSet<String>> {
    Ok(read_archives(&inbox_archive_path()?)?
        .remove(&root.canonicalize()?)
        .unwrap_or_default())
}

/// Applies a project-local delta to the latest on-disk archive. Removal wins on overlap.
/// Updates are serialized within this process; malformed state is never overwritten.
pub fn update_archived_ids(
    root: &Path,
    add: &HashSet<String>,
    remove: &HashSet<String>,
) -> Result<()> {
    update_archive_at(&inbox_archive_path()?, root, add, remove)
}

fn update_archive_at(
    path: &Path,
    root: &Path,
    add: &HashSet<String>,
    remove: &HashSet<String>,
) -> Result<()> {
    static LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    let root = root.canonicalize()?;
    let _guard = LOCK.lock();
    let mut archives = read_archives(path)?;
    let ids = archives.entry(root.clone()).or_default();
    ids.extend(add.iter().cloned());
    ids.retain(|id| !remove.contains(id));
    if ids.is_empty() {
        archives.remove(&root);
    }

    let parent = path.parent().context("missing inbox archive directory")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut tmp, &archives)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .with_context(|| format!("cannot replace inbox archive {}", path.display()))?;
    Ok(())
}

/// Parses an RFC 3339 / ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or fractional seconds)
/// into Unix epoch milliseconds without external date-time crates.
pub fn parse_iso8601_utc_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let without_z = trimmed
        .strip_suffix('Z')
        .or_else(|| trimmed.strip_suffix('z'))?;
    let (date_part, time_part) = without_z
        .split_once('T')
        .or_else(|| without_z.split_once('t'))?;

    let mut date_iter = date_part.split('-');
    let year: i64 = date_iter.next()?.parse().ok()?;
    let month: u32 = date_iter.next()?.parse().ok()?;
    let day: u32 = date_iter.next()?.parse().ok()?;
    if !(1970..=9999).contains(&year) {
        return None;
    }
    if date_iter.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let time_whole = time_part.split('.').next()?;
    let mut time_iter = time_whole.split(':');
    let hour: u64 = time_iter.next()?.parse().ok()?;
    let minute: u64 = time_iter.next()?.parse().ok()?;
    let second: u64 = time_iter.next()?.parse().ok()?;
    if time_iter.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    let total_secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    total_secs.checked_mul(1_000)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Formats a compact human-readable relative timestamp such as `"just now"`, `"12m ago"`, `"3h ago"`, `"4d ago"`.
pub fn format_relative_timestamp(updated_ms: u64, now_ms: u64) -> String {
    if updated_ms == 0 {
        return String::new();
    }
    let diff_secs = now_ms.saturating_sub(updated_ms) / 1_000;
    if diff_secs < 60 {
        "just now".to_string()
    } else if diff_secs < 3_600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3_600)
    } else if diff_secs < 86_400 * 30 {
        format!("{}d ago", diff_secs / 86_400)
    } else if diff_secs < 86_400 * 365 {
        format!("{}mo ago", diff_secs / (86_400 * 30))
    } else {
        format!("{}y ago", diff_secs / (86_400 * 365))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kanban::{ExternalIssueRef, IssueSyncProvider, TaskPriority};

    #[test]
    fn classify_gh_failure_detects_auth_non_repo_and_generic_errors() {
        assert!(matches!(
            classify_gh_failure("To get started with GitHub CLI, please run: gh auth login", "", Some(4)),
            InboxFetchError::GhUnauthenticated(_)
        ));
        assert!(matches!(
            classify_gh_failure("You are not logged into any GitHub hosts.", "", Some(1)),
            InboxFetchError::GhUnauthenticated(_)
        ));
        assert!(matches!(
            classify_gh_failure("fatal: not a git repository (or any of the parent directories): .git", "", Some(128)),
            InboxFetchError::NotGitHubRepo(_)
        ));
        assert!(matches!(
            classify_gh_failure("none of the git remotes configured for this repository point to a known GitHub host", "", Some(1)),
            InboxFetchError::NotGitHubRepo(_)
        ));
        assert!(matches!(
            classify_gh_failure("no git remotes found", "", Some(1)),
            InboxFetchError::NotGitHubRepo(_)
        ));
        assert!(matches!(
            classify_gh_failure("HTTP 502: Bad Gateway", "", Some(1)),
            InboxFetchError::CommandFailed(_)
        ));
        assert!(matches!(
            classify_gh_failure("", "", Some(2)),
            InboxFetchError::CommandFailed(ref msg) if msg.contains("2")
        ));
    }

    #[test]
    fn fetch_github_inbox_prs_checked_reports_missing_dir() {
        let missing = PathBuf::from("/nonexistent-term-emu-inbox-path-99999");
        let err = fetch_github_inbox_prs_checked(&missing).unwrap_err();
        assert!(matches!(err, InboxFetchError::NotGitHubRepo(_)));
        assert!(fetch_github_inbox_prs(&missing).is_empty());
    }

    #[test]
    fn archive_deltas_preserve_concurrent_ids_and_other_projects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config/inbox_archived.json");
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        fs::create_dir(&one)?;
        fs::create_dir(&two)?;
        assert!(read_archives(&path)?.is_empty());
        let first = HashSet::from(["first".to_owned()]);
        let second = HashSet::from(["second".to_owned()]);
        let empty = HashSet::new();
        update_archive_at(&path, &two, &first, &empty)?;
        std::thread::scope(|scope| {
            scope.spawn(|| update_archive_at(&path, &one, &first, &empty).unwrap());
            scope.spawn(|| update_archive_at(&path, &one, &second, &empty).unwrap());
        });
        assert_eq!(
            read_archives(&path)?[&one.canonicalize()?],
            &first | &second
        );
        update_archive_at(&path, &one, &first, &first)?;
        let archives = read_archives(&path)?;
        assert_eq!(archives[&one.canonicalize()?], second);
        assert_eq!(archives[&two.canonicalize()?], first);
        update_archive_at(&path, &one, &empty, &second)?;
        assert!(!read_archives(&path)?.contains_key(&one.canonicalize()?));
        Ok(())
    }

    #[test]
    fn archive_update_preserves_invalid_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("inbox_archived.json");
        fs::write(&path, "invalid")?;
        let add = HashSet::from(["new".to_owned()]);
        assert!(update_archive_at(&path, dir.path(), &add, &HashSet::new()).is_err());
        assert_eq!(fs::read_to_string(path)?, "invalid");
        Ok(())
    }

    #[test]
    fn read_ids_persistence_roundtrip_and_bound() {
        let dir = std::env::temp_dir().join(format!("term-emu-inbox-test-{}", Uuid::new_v4()));
        let path = dir.join("inbox_read.json");

        // Missing file loads cleanly as empty.
        assert!(load_read_ids_from(&path).is_empty());

        let mut ids = HashSet::new();
        ids.insert("gh-pr-42".to_string());
        ids.insert("linear:ENG-12".to_string());
        ids.insert("local:abc".to_string());
        ids.insert("   ".to_string());

        save_read_ids_to(&path, &ids).expect("save read ids");
        let loaded = load_read_ids_from(&path);
        assert_eq!(loaded.len(), 3);
        assert!(loaded.contains("gh-pr-42"));
        assert!(loaded.contains("linear:ENG-12"));
        assert!(loaded.contains("local:abc"));

        // Verify upper bound enforcement.
        let overflow: HashSet<String> = (0..(MAX_PERSISTED_READ_IDS + 75))
            .map(|i| format!("item-{i:04}"))
            .collect();
        save_read_ids_to(&path, &overflow).expect("save bounded read ids");
        let bounded = load_read_ids_from(&path);
        assert_eq!(bounded.len(), MAX_PERSISTED_READ_IDS);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_task_inbox_items_converts_only_unlinked_tasks() {
        let mut local = KanbanTask::new("Polish inbox layout", "Add responsive view");
        local.priority = TaskPriority::High;
        local.column = TaskColumn::InProgress;

        let mut synced = KanbanTask::new("Synced ticket", "From Linear");
        synced.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-1".to_string(),
            key: "ENG-1".to_string(),
            url: "https://linear.app/issue/ENG-1".to_string(),
            remote_status: "Todo".to_string(),
            assignee: None,
            labels: vec!["ui".to_string()],
            ..Default::default()
        });

        let local_items = local_task_inbox_items(&[local, synced]);
        assert_eq!(local_items.len(), 1);
        assert_eq!(local_items[0].source, InboxSource::LocalTask);
        assert_eq!(local_items[0].state, "In Progress");
        assert!(local_items[0].key.starts_with("TASK-"));
        assert!(local_items[0].unread);
        assert_eq!(local_items[0].labels, vec!["High priority"]);
    }

    #[test]
    fn parse_gh_pr_list_json_extracts_branch_timestamp_and_labels() {
        let raw = r#"[
            {
                "number": 108,
                "title": "Overhaul Work Inbox",
                "url": "https://github.com/acme/term-emu/pull/108",
                "state": "OPEN",
                "author": { "login": "justin" },
                "body": "Full-canvas redesign",
                "headRefName": "feat/inbox-overhaul",
                "updatedAt": "2026-12-06T12:00:00Z",
                "labels": [{ "name": "ux" }, { "name": "priority" }],
                "statusCheckRollup": [{ "conclusion": "SUCCESS" }]
            }
        ]"#;
        let items = parse_gh_pr_list_json(raw).expect("parse gh pr json");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].branch.as_deref(), Some("feat/inbox-overhaul"));
        assert_eq!(items[0].updated_at.as_deref(), Some("2026-12-06T12:00:00Z"));
        assert!(items[0].updated_ms.is_some());
        assert_eq!(items[0].labels, vec!["ux", "priority"]);
    }

    #[test]
    fn parse_iso8601_and_relative_time_formatting() {
        assert_eq!(parse_iso8601_utc_ms("1970-01-01T00:00:00Z"), Some(0));
        let ts = parse_iso8601_utc_ms("2026-12-06T12:00:00Z").expect("valid timestamp");
        assert_eq!(format_relative_timestamp(ts, ts + 25_000), "just now");
        assert_eq!(format_relative_timestamp(ts, ts + 5 * 60_000), "5m ago");
        assert_eq!(format_relative_timestamp(ts, ts + 3 * 3_600_000), "3h ago");
        assert_eq!(format_relative_timestamp(ts, ts + 4 * 86_400_000), "4d ago");
        assert_eq!(parse_iso8601_utc_ms("not-a-timestamp"), None);
    }

    #[test]
    fn parse_iso8601_rejects_out_of_range_and_extreme_years() {
        assert_eq!(parse_iso8601_utc_ms("9223372036854775807-01-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601_utc_ms("9999999999999999-06-15T12:00:00Z"), None);
        assert_eq!(parse_iso8601_utc_ms("10000-01-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601_utc_ms("1969-12-31T23:59:59Z"), None);
        assert_eq!(parse_iso8601_utc_ms("0000-01-01T00:00:00Z"), None);
        assert!(parse_iso8601_utc_ms("9999-12-31T23:59:59Z").is_some());
    }

    #[test]
    fn kanban_inbox_items_use_effective_updated_ms() {
        let mut synced = KanbanTask::new("Synced", "");
        synced.created_ms = 1_000;
        synced.updated_ms = 2_000;
        synced.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-2".into(),
            key: "ENG-2".into(),
            remote_updated_ms: Some(5_000),
            ..Default::default()
        });
        let items = inbox_items_from_kanban(&[synced]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].updated_ms, Some(5_000));

        let mut local = KanbanTask::new("Local", "");
        local.created_ms = 1_000;
        local.updated_ms = 4_000;
        let local_items = local_task_inbox_items(&[local]);
        assert_eq!(local_items.len(), 1);
        assert_eq!(local_items[0].updated_ms, Some(4_000));
    }

    #[test]
    fn inbox_items_from_agents_emits_agent_and_incomplete_plan_todos() {
        let pane_id = PaneId::new();
        let space_id = SpaceId::new();
        let snap = InboxAgentSnapshot {
            pane_id,
            space_id,
            space_name: "term-emu".to_string(),
            title: "Refactor Inbox".to_string(),
            backend_label: "Emu (Pi)".to_string(),
            status_label: "Needs Approval".to_string(),
            summary: "Waiting for shell command approval".to_string(),
            needs_attention: true,
            is_error: false,
            is_running: true,
            updated_ms: 9_000,
            plan_steps: vec![
                PlanStep {
                    id: "s1".to_string(),
                    label: "Expand core model".to_string(),
                    status: PlanStepStatus::Completed,
                },
                PlanStep {
                    id: "s2".to_string(),
                    label: "Wire workspace feed".to_string(),
                    status: PlanStepStatus::InProgress,
                },
                PlanStep {
                    id: "s3".to_string(),
                    label: "Add unit tests".to_string(),
                    status: PlanStepStatus::Pending,
                },
                PlanStep {
                    id: "s4".to_string(),
                    label: "Skipped optional step".to_string(),
                    status: PlanStepStatus::Skipped,
                },
            ],
            subagent_count: 2,
            running_subagents: 1,
        };

        let items = inbox_items_from_agents(&[snap]);
        assert_eq!(items.len(), 3);

        let agent_item = &items[0];
        assert_eq!(agent_item.source, InboxSource::Agent);
        assert_eq!(agent_item.key, "EMU");
        assert_eq!(agent_item.state, "Needs Approval");
        assert_eq!(agent_item.pane_id, Some(pane_id));
        assert_eq!(agent_item.space_id, Some(space_id));
        assert!(agent_item.is_urgent);
        assert!(agent_item.unread);
        assert!(agent_item.labels.iter().any(|l| l.contains("1/2 subagents")));

        // Completed and skipped steps are omitted; only InProgress and Pending emit Todo items.
        assert_eq!(items[1].source, InboxSource::Todo);
        assert_eq!(items[1].title, "Wire workspace feed");
        assert_eq!(items[1].state, "In Progress");
        assert_eq!(items[1].pane_id, Some(pane_id));
        assert_eq!(items[1].space_id, Some(space_id));

        assert_eq!(items[2].source, InboxSource::Todo);
        assert_eq!(items[2].title, "Add unit tests");
        assert_eq!(items[2].state, "Todo");
        assert_eq!(items[2].pane_id, Some(pane_id));
    }

    #[test]
    fn inbox_items_from_task_subtasks_skips_completed_subtasks_and_done_tasks() {
        use crate::kanban::KanbanSubtask;

        let space_id = SpaceId::new();
        let mut open_task = KanbanTask::new("Ship unified inbox", "Aggregate everything");
        open_task.priority = TaskPriority::Urgent;
        open_task.column = TaskColumn::InProgress;
        let mut done_sub = KanbanSubtask::new("Already done");
        done_sub.done = true;
        let open_sub = KanbanSubtask::new("Finish UI polish");
        open_task.subtasks = vec![done_sub, open_sub];

        let mut done_task = KanbanTask::new("Completed ticket", "");
        done_task.column = TaskColumn::Done;
        done_task.subtasks = vec![KanbanSubtask::new("Should be skipped")];

        let items = inbox_items_from_task_subtasks(&[open_task.clone(), done_task], space_id);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, InboxSource::Todo);
        assert_eq!(items[0].title, "Finish UI polish");
        assert_eq!(items[0].task_id, Some(open_task.id));
        assert_eq!(items[0].space_id, Some(space_id));
        assert!(items[0].is_urgent);
        assert!(items[0].body.contains("Ship unified inbox"));
    }

    #[test]
    fn inbox_items_from_notifications_maps_notifications_and_automations() {
        let pane_id = PaneId::new();
        let space_id = SpaceId::new();
        let entries = vec![
            InboxNotificationEntry {
                id: "n1".to_string(),
                title: "Build failed".to_string(),
                body: "cargo test exited with code 101".to_string(),
                category: "Terminal".to_string(),
                is_error: true,
                is_automation: false,
                pane_id: Some(pane_id),
                space_id: Some(space_id),
                timestamp_ms: 10_000,
            },
            InboxNotificationEntry {
                id: "a1".to_string(),
                title: "Nightly PR triage".to_string(),
                body: "Reviewed 4 pull requests".to_string(),
                category: "Automation".to_string(),
                is_error: false,
                is_automation: true,
                pane_id: None,
                space_id: Some(space_id),
                timestamp_ms: 11_000,
            },
        ];

        let items = inbox_items_from_notifications(&entries);
        assert_eq!(items.len(), 2);

        assert_eq!(items[0].source, InboxSource::Notification);
        assert_eq!(items[0].key, "TERMINAL");
        assert_eq!(items[0].state, "Error");
        assert!(items[0].is_urgent);
        assert!(items[0].unread);
        assert_eq!(items[0].pane_id, Some(pane_id));
        assert_eq!(items[0].space_id, Some(space_id));

        assert_eq!(items[1].source, InboxSource::Automation);
        assert_eq!(items[1].key, "AUTO");
        assert_eq!(items[1].state, "Completed");
        assert!(!items[1].is_urgent);
        assert!(items[1].unread);
        assert_eq!(items[1].pane_id, None);
        assert_eq!(items[1].space_id, Some(space_id));

        let mut launch = entries[1].clone();
        launch.category = "Automation launch".to_string();
        let dispatched = inbox_items_from_notifications(std::slice::from_ref(&launch));
        assert_eq!(dispatched[0].state, "Dispatched");
        launch.is_error = true;
        let failed = inbox_items_from_notifications(&[launch]);
        assert_eq!(failed[0].state, "Error");
        assert!(failed[0].is_urgent);
    }

    #[test]
    fn inbox_item_deserializes_backwards_compatibly_without_new_optional_fields() {
        let legacy_json = r##"{
            "id": "gh-pr-42",
            "source": "git_hub_pr",
            "key": "#42",
            "title": "Legacy PR item",
            "state": "OPEN",
            "url": "https://github.com/acme/repo/pull/42",
            "body": "Hello",
            "unread": true
        }"##;
        let parsed: InboxItem =
            serde_json::from_str(legacy_json).expect("deserialize legacy InboxItem");
        assert_eq!(parsed.id, "gh-pr-42");
        assert_eq!(parsed.source, InboxSource::GitHubPr);
        assert_eq!(parsed.pane_id, None);
        assert_eq!(parsed.space_id, None);
        assert_eq!(parsed.task_id, None);
        assert!(!parsed.is_urgent);
    }

    #[test]
    fn kanban_inbox_items_populate_task_id_and_urgency() {
        let mut urgent_task = KanbanTask::new("Fix prod outage", "Critical");
        urgent_task.priority = TaskPriority::Urgent;
        urgent_task.column = TaskColumn::InProgress;

        let mut overdue_task = KanbanTask::new("Past due task", "");
        overdue_task.due_date = Some("2020-01-01".to_string());
        overdue_task.column = TaskColumn::Todo;

        let mut done_urgent = KanbanTask::new("Already shipped", "");
        done_urgent.priority = TaskPriority::Urgent;
        done_urgent.column = TaskColumn::Done;

        let items = local_task_inbox_items(&[
            urgent_task.clone(),
            overdue_task.clone(),
            done_urgent.clone(),
        ]);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].task_id, Some(urgent_task.id));
        assert!(items[0].is_urgent);
        assert_eq!(items[1].task_id, Some(overdue_task.id));
        assert!(items[1].is_urgent);
        assert_eq!(items[2].task_id, Some(done_urgent.id));
        assert!(!items[2].is_urgent);
    }
}
