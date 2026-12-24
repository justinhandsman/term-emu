use crate::activity::now_unix_ms;
use crate::agent::AgentBackend;
use crate::split_tree::PaneId;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub type TaskId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskColumn {
    #[default]
    Todo,
    InProgress,
    Review,
    Done,
}

impl TaskColumn {
    pub const ALL: &[Self] = &[Self::Todo, Self::InProgress, Self::Review, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Review => "Review",
            Self::Done => "Done",
        }
    }

    pub fn prev(self) -> Option<Self> {
        match self {
            Self::Todo => None,
            Self::InProgress => Some(Self::Todo),
            Self::Review => Some(Self::InProgress),
            Self::Done => Some(Self::Review),
        }
    }

    pub fn next(self) -> Option<Self> {
        match self {
            Self::Todo => Some(Self::InProgress),
            Self::InProgress => Some(Self::Review),
            Self::Review => Some(Self::Done),
            Self::Done => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaskPriority {
    Urgent,
    High,
    #[default]
    Medium,
    Low,
    None,
}

impl TaskPriority {
    pub const ALL: [TaskPriority; 5] = [
        Self::Urgent,
        Self::High,
        Self::Medium,
        Self::Low,
        Self::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Urgent => "Urgent",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
            Self::None => "None",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Urgent => "Urgent",
            Self::High => "High",
            Self::Medium => "Med",
            Self::Low => "Low",
            Self::None => "None",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Urgent => 4,
            Self::High => 3,
            Self::Medium => 2,
            Self::Low => 1,
            Self::None => 0,
        }
    }

    pub fn linear_value(self) -> u8 {
        match self {
            Self::Urgent => 1,
            Self::High => 2,
            Self::Medium => 3,
            Self::Low => 4,
            Self::None => 0,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Urgent => Self::High,
            Self::High => Self::Medium,
            Self::Medium => Self::Low,
            Self::Low => Self::None,
            Self::None => Self::Urgent,
        }
    }
}

/// External issue tracker synced with the Task Kanban board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSyncProvider {
    Linear,
    Jira,
}

impl IssueSyncProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Jira => "Jira",
        }
    }
}

/// External issue label with optional hex color from Linear / Jira.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalLabel {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

/// Authenticated viewer identity returned by Linear or Jira sync.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncViewerIdentity {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
}

/// Workspace member returned by Linear or Jira sync for assignee pickers and filtering.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncMember {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
}

/// Metadata linking a Kanban card to a live Linear or Jira issue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalIssueRef {
    pub provider: IssueSyncProvider,
    pub external_id: String,
    pub key: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub remote_status: String,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub assignee_email: Option<String>,
    #[serde(default)]
    pub assignee_avatar_url: Option<String>,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub team_key: Option<String>,
    #[serde(default)]
    pub team_name: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub project_color: Option<String>,
    #[serde(default)]
    pub cycle_name: Option<String>,
    #[serde(default)]
    pub cycle_number: Option<u32>,
    #[serde(default)]
    pub remote_state_id: Option<String>,
    #[serde(default)]
    pub remote_state_type: Option<String>,
    #[serde(default)]
    pub remote_state_color: Option<String>,
    #[serde(default)]
    pub estimate: Option<f32>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub parent_key: Option<String>,
    #[serde(default)]
    pub sub_issue_count: u32,
    #[serde(default)]
    pub sub_issue_done_count: u32,
    #[serde(default)]
    pub comment_count: u32,
    #[serde(default)]
    pub label_colors: Vec<ExternalLabel>,
    #[serde(default)]
    pub remote_created_ms: Option<u64>,
    #[serde(default)]
    pub remote_updated_ms: Option<u64>,
}

impl Default for ExternalIssueRef {
    fn default() -> Self {
        Self {
            provider: IssueSyncProvider::Linear,
            external_id: String::new(),
            key: String::new(),
            url: String::new(),
            remote_status: String::new(),
            assignee: None,
            labels: Vec::new(),
            assignee_id: None,
            assignee_email: None,
            assignee_avatar_url: None,
            creator: None,
            team_key: None,
            team_name: None,
            project_name: None,
            project_color: None,
            cycle_name: None,
            cycle_number: None,
            remote_state_id: None,
            remote_state_type: None,
            remote_state_color: None,
            estimate: None,
            due_date: None,
            branch_name: None,
            parent_key: None,
            sub_issue_count: 0,
            sub_issue_done_count: 0,
            comment_count: 0,
            label_colors: Vec::new(),
            remote_created_ms: None,
            remote_updated_ms: None,
        }
    }
}

/// Per-Space Linear GraphQL sync configuration (falls back to `LINEAR_API_KEY`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LinearSyncConfig {
    #[serde(default, skip_serializing)]
    pub api_key: String,
    #[serde(default)]
    pub team_key: String,
}

impl LinearSyncConfig {
    pub fn resolved_api_key(&self) -> Option<String> {
        let trimmed = self.api_key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        std::env::var("LINEAR_API_KEY")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn is_configured(&self) -> bool {
        self.resolved_api_key().is_some()
    }
}

/// Per-Space Jira Cloud / Server REST API v3 sync configuration
/// (falls back to `JIRA_BASE_URL`, `JIRA_EMAIL`, `JIRA_API_TOKEN`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct JiraSyncConfig {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub email: String,
    #[serde(default, skip_serializing)]
    pub api_token: String,
    #[serde(default)]
    pub project_key: String,
}

impl JiraSyncConfig {
    pub fn resolved_base_url(&self) -> Option<String> {
        let raw = if !self.base_url.trim().is_empty() {
            self.base_url.trim().to_string()
        } else {
            std::env::var("JIRA_BASE_URL").ok()?.trim().to_string()
        };
        let cleaned = raw.trim_end_matches('/').to_string();
        if cleaned.is_empty() {
            return None;
        }
        let lower = cleaned.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            Some(cleaned)
        } else {
            Some(format!("https://{cleaned}"))
        }
    }

    pub fn resolved_email(&self) -> Option<String> {
        let trimmed = self.email.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        std::env::var("JIRA_EMAIL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn resolved_api_token(&self) -> Option<String> {
        let trimmed = self.api_token.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        std::env::var("JIRA_API_TOKEN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    pub fn is_configured(&self) -> bool {
        self.resolved_base_url().is_some()
            && self.resolved_email().is_some()
            && self.resolved_api_token().is_some()
    }
}

/// Persistent per-Space sync configuration for Jira and Linear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KanbanSyncConfig {
    #[serde(default)]
    pub linear: LinearSyncConfig,
    #[serde(default)]
    pub jira: JiraSyncConfig,
    #[serde(default)]
    pub last_sync_ms: Option<u64>,
    #[serde(default)]
    pub last_sync_summary: Option<String>,
    #[serde(default)]
    pub linear_viewer: Option<SyncViewerIdentity>,
    #[serde(default)]
    pub jira_viewer: Option<SyncViewerIdentity>,
    #[serde(default)]
    pub known_members: Vec<SyncMember>,
}

/// Lightweight checklist item nested inside a `KanbanTask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanSubtask {
    pub id: Uuid,
    pub title: String,
    #[serde(default)]
    pub done: bool,
}

impl KanbanSubtask {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            done: false,
        }
    }
}

/// Target insertion slot when dragging or reordering a card onto a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPlacement {
    Before(TaskId),
    After(TaskId),
    End,
}

/// Persistent Kanban task card stored per Space, optionally linked directly to a live Coding Agent pane
/// and synced bidirectionally with Linear or Jira.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KanbanTask {
    pub id: Uuid,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub column: TaskColumn,
    #[serde(default)]
    pub priority: TaskPriority,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub subtasks: Vec<KanbanSubtask>,
    #[serde(default)]
    pub linked_pane_id: Option<PaneId>,
    #[serde(default)]
    pub linked_backend: Option<AgentBackend>,
    #[serde(default)]
    pub external: Option<ExternalIssueRef>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub estimate: Option<f32>,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub updated_ms: u64,
}

impl KanbanTask {
    pub fn new(title: impl Into<String>, description: impl Into<String>) -> Self {
        let now = now_unix_ms();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            description: description.into(),
            column: TaskColumn::Todo,
            priority: TaskPriority::Medium,
            labels: Vec::new(),
            subtasks: Vec::new(),
            linked_pane_id: None,
            linked_backend: None,
            external: None,
            assignee: None,
            due_date: None,
            estimate: None,
            created_ms: now,
            updated_ms: now,
        }
    }

    pub fn touch(&mut self) {
        self.updated_ms = now_unix_ms();
    }

    pub fn effective_assignee(&self) -> Option<&str> {
        self.assignee
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.external
                    .as_ref()
                    .and_then(|e| e.assignee.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }

    pub fn effective_due_date(&self) -> Option<&str> {
        self.due_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.external
                    .as_ref()
                    .and_then(|e| e.due_date.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }

    pub fn effective_estimate(&self) -> Option<f32> {
        self.estimate
            .or_else(|| self.external.as_ref().and_then(|e| e.estimate))
    }

    pub fn effective_updated_ms(&self) -> u64 {
        let remote_updated = self
            .external
            .as_ref()
            .and_then(|e| e.remote_updated_ms)
            .unwrap_or(0);
        let best = self.updated_ms.max(remote_updated);
        if best > 0 {
            best
        } else {
            let remote_created = self
                .external
                .as_ref()
                .and_then(|e| e.remote_created_ms)
                .unwrap_or(0);
            self.created_ms.max(remote_created)
        }
    }

    pub fn effective_branch_name(&self) -> Option<&str> {
        self.external
            .as_ref()
            .and_then(|e| e.branch_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn label_color(&self, label: &str) -> Option<&str> {
        let needle = label.trim();
        if needle.is_empty() {
            return None;
        }
        self.external.as_ref().and_then(|ext| {
            ext.label_colors.iter().find_map(|lc| {
                if lc.name.trim().eq_ignore_ascii_case(needle) {
                    lc.color
                        .as_deref()
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                } else {
                    None
                }
            })
        })
    }

    pub fn is_overdue(&self, today_ymd: &str) -> bool {
        if self.column == TaskColumn::Done {
            return false;
        }
        let today = today_ymd.trim();
        if !is_ymd_date(today) {
            return false;
        }
        let Some(due) = self.effective_due_date() else {
            return false;
        };
        let due_prefix = due.get(..10).unwrap_or(due);
        is_ymd_date(due_prefix) && due_prefix < today
    }

    pub fn matches_viewer(&self, viewer: &SyncViewerIdentity) -> bool {
        if let Some(ext) = &self.external {
            if !viewer.id.trim().is_empty()
                && ext
                    .assignee_id
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|aid| !aid.is_empty() && aid == viewer.id.trim())
            {
                return true;
            }
            if let Some(v_email) = viewer
                .email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && ext
                    .assignee_email
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|ae| ae.eq_ignore_ascii_case(v_email))
            {
                return true;
            }
        }
        if let Some(assignee) = self.effective_assignee() {
            if !viewer.name.trim().is_empty()
                && assignee.eq_ignore_ascii_case(viewer.name.trim())
            {
                return true;
            }
            if !viewer.display_name.trim().is_empty()
                && assignee.eq_ignore_ascii_case(viewer.display_name.trim())
            {
                return true;
            }
        }
        false
    }

    pub fn is_canceled_remote(&self) -> bool {
        self.external
            .as_ref()
            .and_then(|e| e.remote_state_type.as_deref())
            .is_some_and(|t| {
                let lower = t.trim().to_ascii_lowercase();
                lower == "canceled" || lower == "cancelled"
            })
    }

    /// Merges local and external issue labels, preserving order and deduplicating case-insensitively.
    pub fn all_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for lbl in self
            .labels
            .iter()
            .chain(self.external.iter().flat_map(|ext| ext.labels.iter()))
        {
            let trimmed = lbl.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// Returns `(completed, total)` counts for nested checklist subtasks.
    pub fn subtask_progress(&self) -> (usize, usize) {
        let done = self.subtasks.iter().filter(|s| s.done).count();
        (done, self.subtasks.len())
    }

    /// Formats a clean initial prompt sent when dispatching this task to a Coding Agent.
    pub fn agent_prompt(&self) -> String {
        let mut header = String::new();
        if let Some(ext) = &self.external {
            header.push_str(&format!("[{} {}] ", ext.provider.label(), ext.key));
        }
        let desc = self.description.trim();
        let mut prompt = if desc.is_empty() {
            format!("{}{}", header, self.title.trim())
        } else {
            format!("{}{}\n\n{}", header, self.title.trim(), desc)
        };
        if !self.subtasks.is_empty() {
            prompt.push_str("\n\nChecklist:");
            for sub in &self.subtasks {
                let mark = if sub.done { "x" } else { " " };
                prompt.push_str(&format!("\n- [{mark}] {}", sub.title.trim()));
            }
        }
        let mut meta_lines = Vec::new();
        if let Some(assignee) = self.effective_assignee() {
            meta_lines.push(format!("Assignee: {assignee}"));
        }
        if let Some(ext) = &self.external {
            if let Some(project) = ext
                .project_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                meta_lines.push(format!("Project: {project}"));
            }
            if let Some(cycle) = effective_cycle_label(ext) {
                meta_lines.push(format!("Cycle: {cycle}"));
            }
        }
        if let Some(due) = self.effective_due_date() {
            meta_lines.push(format!("Due: {due}"));
        }
        if let Some(branch) = self.effective_branch_name() {
            meta_lines.push(format!("Git Branch: {branch}"));
        }
        if !meta_lines.is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(&meta_lines.join("\n"));
        }
        if let Some(ext) = &self.external
            && !ext.url.is_empty()
        {
            prompt.push_str(&format!("\n\nIssue URL: {}", ext.url));
        }
        prompt
    }
}

fn is_ymd_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10 {
        return false;
    }
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

fn effective_cycle_label(ext: &ExternalIssueRef) -> Option<String> {
    if let Some(name) = ext
        .cycle_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(name.to_string());
    }
    ext.cycle_number.map(|n| format!("Cycle {n}"))
}

/// Active layout mode for the Kanban workspace pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KanbanViewMode {
    #[default]
    Board,
    List,
}

/// Local presentation choices, independent of task and provider data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KanbanViewDefaults {
    pub view_mode: KanbanViewMode,
    pub group_by: KanbanGroupBy,
    pub sort_by: KanbanSortBy,
    pub sort_desc: bool,
    pub compact: bool,
}

/// Grouping dimension for Kanban List and grouped Board views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KanbanGroupBy {
    #[default]
    Status,
    Assignee,
    Priority,
    Project,
    Team,
}

impl KanbanGroupBy {
    pub const ALL: [Self; 5] = [
        Self::Status,
        Self::Assignee,
        Self::Priority,
        Self::Project,
        Self::Team,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Assignee => "Assignee",
            Self::Priority => "Priority",
            Self::Project => "Project",
            Self::Team => "Team",
        }
    }
}

/// Sort key for Kanban tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KanbanSortBy {
    #[default]
    Manual,
    Priority,
    Updated,
    DueDate,
    Assignee,
    Key,
}

impl KanbanSortBy {
    pub const ALL: [Self; 6] = [
        Self::Manual,
        Self::Priority,
        Self::Updated,
        Self::DueDate,
        Self::Assignee,
        Self::Key,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Priority => "Priority",
            Self::Updated => "Updated",
            Self::DueDate => "Due Date",
            Self::Assignee => "Assignee",
            Self::Key => "Key",
        }
    }
}

/// Issue origin filter option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KanbanSourceFilter {
    Local,
    Linear,
    Jira,
}

impl KanbanSourceFilter {
    pub const ALL: [Self; 3] = [Self::Local, Self::Linear, Self::Jira];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Linear => "Linear",
            Self::Jira => "Jira",
        }
    }
}

/// Composable multi-facet filter query for Kanban tasks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KanbanFilterQuery {
    pub search: String,
    pub only_mine: bool,
    pub only_unassigned: bool,
    pub only_with_agent: bool,
    pub only_overdue: bool,
    pub assignees: Vec<String>,
    pub priorities: Vec<TaskPriority>,
    pub columns: Vec<TaskColumn>,
    pub sources: Vec<KanbanSourceFilter>,
    pub labels: Vec<String>,
    pub projects: Vec<String>,
    pub teams: Vec<String>,
    pub cycles: Vec<String>,
}

impl KanbanFilterQuery {
    pub fn active_count(&self) -> usize {
        usize::from(self.only_mine)
            + usize::from(self.only_unassigned)
            + usize::from(self.only_with_agent)
            + usize::from(self.only_overdue)
            + self.assignees.len()
            + self.priorities.len()
            + self.columns.len()
            + self.sources.len()
            + self.labels.len()
            + self.projects.len()
            + self.teams.len()
            + self.cycles.len()
    }

    pub fn is_active(&self) -> bool {
        !self.search.trim().is_empty() || self.active_count() > 0
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Single value bucket inside `KanbanFacets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KanbanFacetItem {
    pub value: String,
    pub count: usize,
    pub color: Option<String>,
}

/// Aggregated facet counts extracted from a Space's tasks for filter menus and quick chips.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KanbanFacets {
    pub assignees: Vec<KanbanFacetItem>,
    pub unassigned_count: usize,
    pub mine_count: usize,
    pub labels: Vec<KanbanFacetItem>,
    pub projects: Vec<KanbanFacetItem>,
    pub teams: Vec<KanbanFacetItem>,
    pub cycles: Vec<KanbanFacetItem>,
    pub local_count: usize,
    pub linear_count: usize,
    pub jira_count: usize,
    pub agent_linked_count: usize,
    pub overdue_count: usize,
}

/// Returns today's UTC date formatted as `YYYY-MM-DD` using only `std::time`.
pub fn today_utc_ymd() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    unix_secs_to_ymd(secs)
}

fn unix_secs_to_ymd(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

fn bump_facet(
    map: &mut HashMap<String, KanbanFacetItem>,
    raw_value: &str,
    color: Option<&str>,
) {
    let trimmed = raw_value.trim();
    if trimmed.is_empty() {
        return;
    }
    let key = trimmed.to_ascii_lowercase();
    let clean_color = color
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string);
    match map.get_mut(&key) {
        Some(item) => {
            item.count += 1;
            if item.color.is_none() && clean_color.is_some() {
                item.color = clean_color;
            }
        }
        None => {
            map.insert(
                key,
                KanbanFacetItem {
                    value: trimmed.to_string(),
                    count: 1,
                    color: clean_color,
                },
            );
        }
    }
}

fn finalize_facets(map: HashMap<String, KanbanFacetItem>) -> Vec<KanbanFacetItem> {
    let mut items: Vec<KanbanFacetItem> = map.into_values().collect();
    items.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.value.to_ascii_lowercase().cmp(&b.value.to_ascii_lowercase()))
    });
    items
}

/// Extracts dynamic facet counts (assignees, labels, projects, teams, cycles, sources, overdue)
/// across all `tasks`.
pub fn extract_kanban_facets(
    tasks: &[KanbanTask],
    viewer: Option<&SyncViewerIdentity>,
    today_ymd: &str,
) -> KanbanFacets {
    let mut assignees = HashMap::new();
    let mut labels = HashMap::new();
    let mut projects = HashMap::new();
    let mut teams = HashMap::new();
    let mut cycles = HashMap::new();

    let mut unassigned_count = 0;
    let mut mine_count = 0;
    let mut local_count = 0;
    let mut linear_count = 0;
    let mut jira_count = 0;
    let mut agent_linked_count = 0;
    let mut overdue_count = 0;

    for task in tasks {
        if let Some(assignee) = task.effective_assignee() {
            bump_facet(&mut assignees, assignee, None);
        } else {
            unassigned_count += 1;
        }

        if viewer.is_some_and(|v| task.matches_viewer(v)) {
            mine_count += 1;
        }

        if task.linked_pane_id.is_some() {
            agent_linked_count += 1;
        }

        if task.is_overdue(today_ymd) {
            overdue_count += 1;
        }

        for lbl in task.all_labels() {
            let color = task.label_color(&lbl);
            bump_facet(&mut labels, &lbl, color);
        }

        match &task.external {
            None => local_count += 1,
            Some(ext) => {
                match ext.provider {
                    IssueSyncProvider::Linear => linear_count += 1,
                    IssueSyncProvider::Jira => jira_count += 1,
                }
                if let Some(project) = ext.project_name.as_deref() {
                    bump_facet(&mut projects, project, ext.project_color.as_deref());
                }
                if let Some(team) = ext
                    .team_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        ext.team_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                {
                    bump_facet(&mut teams, team, None);
                }
                if let Some(cycle) = effective_cycle_label(ext) {
                    bump_facet(&mut cycles, &cycle, None);
                }
            }
        }
    }

    KanbanFacets {
        assignees: finalize_facets(assignees),
        unassigned_count,
        mine_count,
        labels: finalize_facets(labels),
        projects: finalize_facets(projects),
        teams: finalize_facets(teams),
        cycles: finalize_facets(cycles),
        local_count,
        linear_count,
        jira_count,
        agent_linked_count,
        overdue_count,
    }
}

fn task_source(task: &KanbanTask) -> KanbanSourceFilter {
    match &task.external {
        None => KanbanSourceFilter::Local,
        Some(ext) => match ext.provider {
            IssueSyncProvider::Linear => KanbanSourceFilter::Linear,
            IssueSyncProvider::Jira => KanbanSourceFilter::Jira,
        },
    }
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    haystack.to_ascii_lowercase().contains(needle_lower)
}

fn task_matches_token(task: &KanbanTask, token_lower: &str) -> bool {
    if contains_ci(&task.title, token_lower) || contains_ci(&task.description, token_lower) {
        return true;
    }
    if task
        .effective_assignee()
        .is_some_and(|a| contains_ci(a, token_lower))
    {
        return true;
    }
    if task
        .all_labels()
        .iter()
        .any(|lbl| contains_ci(lbl, token_lower))
    {
        return true;
    }
    if task
        .subtasks
        .iter()
        .any(|sub| contains_ci(&sub.title, token_lower))
    {
        return true;
    }
    if let Some(ext) = &task.external {
        if contains_ci(&ext.key, token_lower) || contains_ci(&ext.remote_status, token_lower) {
            return true;
        }
        let opt_fields = [
            ext.project_name.as_deref(),
            ext.team_key.as_deref(),
            ext.team_name.as_deref(),
            ext.cycle_name.as_deref(),
            ext.creator.as_deref(),
            ext.branch_name.as_deref(),
            ext.parent_key.as_deref(),
        ];
        if opt_fields
            .into_iter()
            .flatten()
            .any(|v| contains_ci(v, token_lower))
        {
            return true;
        }
        if let Some(cycle) = effective_cycle_label(ext)
            && contains_ci(&cycle, token_lower)
        {
            return true;
        }
    }
    false
}

/// Evaluates whether a `KanbanTask` satisfies every active predicate in `query`.
pub fn task_matches_filter(
    task: &KanbanTask,
    query: &KanbanFilterQuery,
    viewer: Option<&SyncViewerIdentity>,
    today_ymd: &str,
) -> bool {
    if query.only_mine && !viewer.is_some_and(|v| task.matches_viewer(v)) {
        return false;
    }
    if query.only_unassigned && task.effective_assignee().is_some() {
        return false;
    }
    if query.only_with_agent && task.linked_pane_id.is_none() {
        return false;
    }
    if query.only_overdue && !task.is_overdue(today_ymd) {
        return false;
    }
    if !query.priorities.is_empty() && !query.priorities.contains(&task.priority) {
        return false;
    }
    if !query.columns.is_empty() && !query.columns.contains(&task.column) {
        return false;
    }
    if !query.sources.is_empty() && !query.sources.contains(&task_source(task)) {
        return false;
    }
    if !query.assignees.is_empty() {
        let Some(assignee) = task.effective_assignee() else {
            return false;
        };
        if !query
            .assignees
            .iter()
            .any(|a| a.trim().eq_ignore_ascii_case(assignee))
        {
            return false;
        }
    }
    if !query.labels.is_empty() {
        let task_labels = task.all_labels();
        let matched = query.labels.iter().any(|wanted| {
            let w = wanted.trim();
            task_labels.iter().any(|l| l.eq_ignore_ascii_case(w))
        });
        if !matched {
            return false;
        }
    }
    if !query.projects.is_empty() {
        let proj = task
            .external
            .as_ref()
            .and_then(|e| e.project_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(proj) = proj else {
            return false;
        };
        if !query
            .projects
            .iter()
            .any(|p| p.trim().eq_ignore_ascii_case(proj))
        {
            return false;
        }
    }
    if !query.teams.is_empty() {
        let team_key = task
            .external
            .as_ref()
            .and_then(|e| e.team_key.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let team_name = task
            .external
            .as_ref()
            .and_then(|e| e.team_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let matched = query.teams.iter().any(|wanted| {
            let w = wanted.trim();
            team_key.is_some_and(|tk| tk.eq_ignore_ascii_case(w))
                || team_name.is_some_and(|tn| tn.eq_ignore_ascii_case(w))
        });
        if !matched {
            return false;
        }
    }
    if !query.cycles.is_empty() {
        let cycle = task.external.as_ref().and_then(effective_cycle_label);
        let Some(cycle) = cycle else {
            return false;
        };
        if !query
            .cycles
            .iter()
            .any(|c| c.trim().eq_ignore_ascii_case(&cycle))
        {
            return false;
        }
    }
    let trimmed_search = query.search.trim();
    if !trimmed_search.is_empty() {
        for token in trimmed_search.split_whitespace() {
            let token_lower = token.to_ascii_lowercase();
            if !task_matches_token(task, &token_lower) {
                return false;
            }
        }
    }
    true
}

fn split_issue_key(key: &str) -> (String, Option<u64>) {
    let trimmed = key.trim();
    if let Some((prefix, num_part)) = trimmed.rsplit_once('-')
        && let Ok(num) = num_part.parse::<u64>()
    {
        return (prefix.to_ascii_lowercase(), Some(num));
    }
    (trimmed.to_ascii_lowercase(), None)
}

fn compare_optional_with_missing_last<T>(
    a: Option<T>,
    b: Option<T>,
    sort_desc: bool,
    cmp_some: impl FnOnce(T, T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(va), Some(vb)) => {
            let ord = cmp_some(va, vb);
            if sort_desc { ord.reverse() } else { ord }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Filters `tasks` with `query` and sorts the resulting slice according to `sort_by` and `sort_desc`.
pub fn filter_and_sort_tasks<'a>(
    tasks: &'a [KanbanTask],
    query: &KanbanFilterQuery,
    viewer: Option<&SyncViewerIdentity>,
    sort_by: KanbanSortBy,
    sort_desc: bool,
    today_ymd: &str,
) -> Vec<&'a KanbanTask> {
    let mut out: Vec<&'a KanbanTask> = tasks
        .iter()
        .filter(|task| task_matches_filter(task, query, viewer, today_ymd))
        .collect();

    match sort_by {
        KanbanSortBy::Manual => {}
        KanbanSortBy::Priority => {
            out.sort_by(|a, b| {
                let ord = a.priority.rank().cmp(&b.priority.rank());
                let primary = if sort_desc { ord.reverse() } else { ord };
                primary.then_with(|| b.effective_updated_ms().cmp(&a.effective_updated_ms()))
            });
        }
        KanbanSortBy::Updated => {
            out.sort_by(|a, b| {
                let ord = a.effective_updated_ms().cmp(&b.effective_updated_ms());
                if sort_desc { ord.reverse() } else { ord }
            });
        }
        KanbanSortBy::DueDate => {
            out.sort_by(|a, b| {
                compare_optional_with_missing_last(
                    a.effective_due_date(),
                    b.effective_due_date(),
                    sort_desc,
                    |da, db| da.cmp(db),
                )
            });
        }
        KanbanSortBy::Assignee => {
            out.sort_by(|a, b| {
                compare_optional_with_missing_last(
                    a.effective_assignee(),
                    b.effective_assignee(),
                    sort_desc,
                    |aa, ab| aa.to_ascii_lowercase().cmp(&ab.to_ascii_lowercase()),
                )
            });
        }
        KanbanSortBy::Key => {
            out.sort_by(|a, b| {
                let ka = a
                    .external
                    .as_ref()
                    .map(|e| e.key.as_str())
                    .filter(|s| !s.trim().is_empty());
                let kb = b
                    .external
                    .as_ref()
                    .map(|e| e.key.as_str())
                    .filter(|s| !s.trim().is_empty());
                compare_optional_with_missing_last(ka, kb, sort_desc, |ea, eb| {
                    let (pa, na) = split_issue_key(ea);
                    let (pb, nb) = split_issue_key(eb);
                    pa.cmp(&pb).then_with(|| na.cmp(&nb)).then_with(|| ea.cmp(eb))
                })
                .then_with(|| {
                    let ord = a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase());
                    if sort_desc { ord.reverse() } else { ord }
                })
            });
        }
    }

    out
}

/// Visual group of tasks produced by `group_tasks`.
#[derive(Debug, Clone)]
pub struct KanbanGroup<'a> {
    pub key: String,
    pub label: String,
    pub accent_color: Option<String>,
    pub column: Option<TaskColumn>,
    pub tasks: Vec<&'a KanbanTask>,
}

/// Groups a slice of tasks according to `group_by`.
pub fn group_tasks<'a>(
    tasks: Vec<&'a KanbanTask>,
    group_by: KanbanGroupBy,
) -> Vec<KanbanGroup<'a>> {
    match group_by {
        KanbanGroupBy::Status => {
            let mut groups: Vec<KanbanGroup<'a>> = TaskColumn::ALL
                .iter()
                .copied()
                .map(|col| KanbanGroup {
                    key: match col {
                        TaskColumn::Todo => "todo".to_string(),
                        TaskColumn::InProgress => "in_progress".to_string(),
                        TaskColumn::Review => "review".to_string(),
                        TaskColumn::Done => "done".to_string(),
                    },
                    label: col.label().to_string(),
                    accent_color: None,
                    column: Some(col),
                    tasks: Vec::new(),
                })
                .collect();

            for task in tasks {
                let idx = match task.column {
                    TaskColumn::Todo => 0,
                    TaskColumn::InProgress => 1,
                    TaskColumn::Review => 2,
                    TaskColumn::Done => 3,
                };
                if let Some(group) = groups.get_mut(idx) {
                    group.tasks.push(task);
                }
            }
            groups
        }
        KanbanGroupBy::Priority => {
            let mut buckets: [Vec<&'a KanbanTask>; 5] = Default::default();
            for task in tasks {
                let idx = match task.priority {
                    TaskPriority::Urgent => 0,
                    TaskPriority::High => 1,
                    TaskPriority::Medium => 2,
                    TaskPriority::Low => 3,
                    TaskPriority::None => 4,
                };
                buckets[idx].push(task);
            }
            TaskPriority::ALL
                .into_iter()
                .zip(buckets)
                .filter(|(_, items)| !items.is_empty())
                .map(|(prio, items)| KanbanGroup {
                    key: prio.label().to_ascii_lowercase(),
                    label: prio.label().to_string(),
                    accent_color: None,
                    column: None,
                    tasks: items,
                })
                .collect()
        }
        KanbanGroupBy::Assignee => {
            let mut named: HashMap<String, KanbanGroup<'a>> = HashMap::new();
            let mut unassigned: Vec<&'a KanbanTask> = Vec::new();
            for task in tasks {
                if let Some(assignee) = task.effective_assignee() {
                    let key = assignee.to_ascii_lowercase();
                    named
                        .entry(key.clone())
                        .or_insert_with(|| KanbanGroup {
                            key,
                            label: assignee.to_string(),
                            accent_color: None,
                            column: None,
                            tasks: Vec::new(),
                        })
                        .tasks
                        .push(task);
                } else {
                    unassigned.push(task);
                }
            }
            let mut groups: Vec<KanbanGroup<'a>> = named.into_values().collect();
            groups.sort_by(|a, b| a.key.cmp(&b.key));
            if !unassigned.is_empty() {
                groups.push(KanbanGroup {
                    key: "unassigned".to_string(),
                    label: "Unassigned".to_string(),
                    accent_color: None,
                    column: None,
                    tasks: unassigned,
                });
            }
            groups
        }
        KanbanGroupBy::Project => {
            let mut named: HashMap<String, KanbanGroup<'a>> = HashMap::new();
            let mut none_bucket: Vec<&'a KanbanTask> = Vec::new();
            for task in tasks {
                let project = task
                    .external
                    .as_ref()
                    .and_then(|e| e.project_name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(proj) = project {
                    let color = task
                        .external
                        .as_ref()
                        .and_then(|e| e.project_color.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let key = proj.to_ascii_lowercase();
                    let entry = named.entry(key.clone()).or_insert_with(|| KanbanGroup {
                        key,
                        label: proj.to_string(),
                        accent_color: color.clone(),
                        column: None,
                        tasks: Vec::new(),
                    });
                    if entry.accent_color.is_none() && color.is_some() {
                        entry.accent_color = color;
                    }
                    entry.tasks.push(task);
                } else {
                    none_bucket.push(task);
                }
            }
            let mut groups: Vec<KanbanGroup<'a>> = named.into_values().collect();
            groups.sort_by(|a, b| a.key.cmp(&b.key));
            if !none_bucket.is_empty() {
                groups.push(KanbanGroup {
                    key: "no_project".to_string(),
                    label: "No Project".to_string(),
                    accent_color: None,
                    column: None,
                    tasks: none_bucket,
                });
            }
            groups
        }
        KanbanGroupBy::Team => {
            let mut named: HashMap<String, KanbanGroup<'a>> = HashMap::new();
            let mut none_bucket: Vec<&'a KanbanTask> = Vec::new();
            for task in tasks {
                let team_key = task
                    .external
                    .as_ref()
                    .and_then(|e| e.team_key.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let team_name = task
                    .external
                    .as_ref()
                    .and_then(|e| e.team_name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let label_and_key = match (team_key, team_name) {
                    (Some(k), Some(n)) if !n.eq_ignore_ascii_case(k) => {
                        Some((k.to_ascii_lowercase(), format!("{k} · {n}")))
                    }
                    (Some(k), _) => Some((k.to_ascii_lowercase(), k.to_string())),
                    (None, Some(n)) => Some((n.to_ascii_lowercase(), n.to_string())),
                    (None, None) => None,
                };
                if let Some((key, label)) = label_and_key {
                    named
                        .entry(key.clone())
                        .or_insert_with(|| KanbanGroup {
                            key,
                            label,
                            accent_color: None,
                            column: None,
                            tasks: Vec::new(),
                        })
                        .tasks
                        .push(task);
                } else {
                    none_bucket.push(task);
                }
            }
            let mut groups: Vec<KanbanGroup<'a>> = named.into_values().collect();
            groups.sort_by(|a, b| a.key.cmp(&b.key));
            if !none_bucket.is_empty() {
                groups.push(KanbanGroup {
                    key: "no_team".to_string(),
                    label: "Local / No Team".to_string(),
                    accent_color: None,
                    column: None,
                    tasks: none_bucket,
                });
            }
            groups
        }
    }
}

/// Moves and/or reorders `task_id` into `target_column` at `placement`.
///
/// Returns `Some((old_column, target_column))` when the task's column or visual order
/// within its column actually changed, or `None` if the drop was a no-op.
pub fn reorder_kanban_task(
    tasks: &mut Vec<KanbanTask>,
    task_id: TaskId,
    target_column: TaskColumn,
    placement: DropPlacement,
) -> Option<(TaskColumn, TaskColumn)> {
    let from_idx = tasks.iter().position(|t| t.id == task_id)?;
    let old_column = tasks[from_idx].column;

    // Dropping a card onto itself in the same column is a no-op.
    match placement {
        DropPlacement::Before(anchor) | DropPlacement::After(anchor)
            if anchor == task_id && old_column == target_column =>
        {
            return None;
        }
        _ => {}
    }

    let before_col_order: Vec<TaskId> = tasks
        .iter()
        .filter(|t| t.column == target_column)
        .map(|t| t.id)
        .collect();

    let mut task = tasks.remove(from_idx);
    task.column = target_column;

    let insert_idx = match placement {
        DropPlacement::Before(anchor_id) => tasks
            .iter()
            .position(|t| t.id == anchor_id && t.column == target_column)
            .unwrap_or(tasks.len()),
        DropPlacement::After(anchor_id) => tasks
            .iter()
            .position(|t| t.id == anchor_id && t.column == target_column)
            .map(|idx| idx + 1)
            .unwrap_or(tasks.len()),
        DropPlacement::End => tasks
            .iter()
            .rposition(|t| t.column == target_column)
            .map(|idx| idx + 1)
            .unwrap_or(tasks.len()),
    };

    tasks.insert(insert_idx, task);

    let after_col_order: Vec<TaskId> = tasks
        .iter()
        .filter(|t| t.column == target_column)
        .map(|t| t.id)
        .collect();

    if old_column == target_column && before_col_order == after_col_order {
        return None;
    }

    if let Some(updated) = tasks.iter_mut().find(|t| t.id == task_id) {
        updated.touch();
    }
    Some((old_column, target_column))
}

/// Shifts a task up (`delta < 0`) or down (`delta > 0`) by one position among cards
/// in its own column (e.g. for `Shift+Up` / `Shift+Down` keyboard reordering).
pub fn shift_task_in_column(tasks: &mut Vec<KanbanTask>, task_id: TaskId, delta: isize) -> bool {
    if delta == 0 {
        return false;
    }
    let Some(col) = tasks.iter().find(|t| t.id == task_id).map(|t| t.column) else {
        return false;
    };
    let col_ids: Vec<TaskId> = tasks
        .iter()
        .filter(|t| t.column == col)
        .map(|t| t.id)
        .collect();
    let Some(pos) = col_ids.iter().position(|&id| id == task_id) else {
        return false;
    };
    if delta < 0 {
        if pos == 0 {
            return false;
        }
        let target_id = col_ids[pos - 1];
        reorder_kanban_task(tasks, task_id, col, DropPlacement::Before(target_id)).is_some()
    } else {
        if pos + 1 >= col_ids.len() {
            return false;
        }
        let target_id = col_ids[pos + 1];
        reorder_kanban_task(tasks, task_id, col, DropPlacement::After(target_id)).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_task(title: &str, col: TaskColumn) -> KanbanTask {
        let mut t = KanbanTask::new(title, "");
        t.column = col;
        t
    }

    #[test]
    fn task_priority_five_tier_cycle_ranks_and_serde_roundtrip() {
        assert_eq!(TaskPriority::default(), TaskPriority::Medium);
        assert_eq!(TaskPriority::ALL.len(), 5);
        assert_eq!(TaskPriority::Urgent.next(), TaskPriority::High);
        assert_eq!(TaskPriority::High.next(), TaskPriority::Medium);
        assert_eq!(TaskPriority::Medium.next(), TaskPriority::Low);
        assert_eq!(TaskPriority::Low.next(), TaskPriority::None);
        assert_eq!(TaskPriority::None.next(), TaskPriority::Urgent);

        assert_eq!(TaskPriority::Urgent.rank(), 4);
        assert_eq!(TaskPriority::High.rank(), 3);
        assert_eq!(TaskPriority::Medium.rank(), 2);
        assert_eq!(TaskPriority::Low.rank(), 1);
        assert_eq!(TaskPriority::None.rank(), 0);

        assert_eq!(TaskPriority::Urgent.linear_value(), 1);
        assert_eq!(TaskPriority::High.linear_value(), 2);
        assert_eq!(TaskPriority::Medium.linear_value(), 3);
        assert_eq!(TaskPriority::Low.linear_value(), 4);
        assert_eq!(TaskPriority::None.linear_value(), 0);

        assert_eq!(TaskPriority::Medium.label(), "Medium");
        assert_eq!(TaskPriority::Medium.short_label(), "Med");

        // Legacy + new snake_case serde compatibility
        for (json_str, expected) in [
            ("\"urgent\"", TaskPriority::Urgent),
            ("\"high\"", TaskPriority::High),
            ("\"medium\"", TaskPriority::Medium),
            ("\"low\"", TaskPriority::Low),
            ("\"none\"", TaskPriority::None),
        ] {
            let parsed: TaskPriority = serde_json::from_str(json_str).expect("deserialize");
            assert_eq!(parsed, expected);
            let encoded = serde_json::to_string(&expected).expect("serialize");
            assert_eq!(encoded, json_str);
        }
    }

    #[test]
    fn legacy_kanban_task_and_external_ref_json_deserialize_cleanly() {
        let legacy_json = r#"{
            "id": "11111111-2222-3333-4444-555555555555",
            "title": "Legacy Card",
            "description": "Old format without new fields",
            "column": "in_progress",
            "priority": "high",
            "labels": ["core"],
            "subtasks": [],
            "external": {
                "provider": "linear",
                "external_id": "lin-1",
                "key": "ENG-1",
                "url": "https://linear.app/acme/issue/ENG-1",
                "remote_status": "In Progress",
                "assignee": "Justin",
                "labels": ["ux"]
            },
            "created_ms": 1700000000000,
            "updated_ms": 1700000005000
        }"#;
        let task: KanbanTask =
            serde_json::from_str(legacy_json).expect("legacy JSON should deserialize");
        assert_eq!(task.title, "Legacy Card");
        assert_eq!(task.priority, TaskPriority::High);
        assert_eq!(task.effective_assignee(), Some("Justin"));
        assert_eq!(task.effective_due_date(), None);
        assert_eq!(task.effective_estimate(), None);
        assert_eq!(task.effective_updated_ms(), 1_700_000_005_000);
        let ext = task.external.as_ref().expect("external ref");
        assert_eq!(ext.sub_issue_count, 0);
        assert!(ext.label_colors.is_empty());
        assert_eq!(ext.remote_updated_ms, None);
    }

    #[test]
    fn sync_config_never_serializes_secrets_and_normalizes_jira_base_url() {
        let mut cfg = KanbanSyncConfig::default();
        cfg.linear.api_key = "lin_api_super_secret".to_string();
        cfg.linear.team_key = "ENG".to_string();
        cfg.jira.base_url = "acme.atlassian.net/".to_string();
        cfg.jira.email = "dev@acme.com".to_string();
        cfg.jira.api_token = "jira_secret_token_999".to_string();
        cfg.jira.project_key = "CORE".to_string();

        let serialized = serde_json::to_string(&cfg).expect("serialize sync config");
        assert!(!serialized.contains("lin_api_super_secret"));
        assert!(!serialized.contains("jira_secret_token_999"));
        assert!(serialized.contains("ENG"));
        assert!(serialized.contains("CORE"));

        assert_eq!(
            cfg.jira.resolved_base_url().as_deref(),
            Some("https://acme.atlassian.net")
        );

        cfg.jira.base_url = "http://jira.internal:8080/".to_string();
        assert_eq!(
            cfg.jira.resolved_base_url().as_deref(),
            Some("http://jira.internal:8080")
        );

        cfg.jira.base_url = "https://already-https.atlassian.net".to_string();
        assert_eq!(
            cfg.jira.resolved_base_url().as_deref(),
            Some("https://already-https.atlassian.net")
        );
    }

    #[test]
    fn reorder_kanban_task_moves_within_column_and_across_columns() {
        let mut tasks = vec![
            make_task("A", TaskColumn::Todo),
            make_task("B", TaskColumn::Todo),
            make_task("C", TaskColumn::Todo),
            make_task("D", TaskColumn::InProgress),
        ];
        let (a, b, c, d) = (tasks[0].id, tasks[1].id, tasks[2].id, tasks[3].id);

        let res = reorder_kanban_task(&mut tasks, c, TaskColumn::Todo, DropPlacement::Before(a));
        assert_eq!(res, Some((TaskColumn::Todo, TaskColumn::Todo)));
        let todo_ids: Vec<TaskId> = tasks
            .iter()
            .filter(|t| t.column == TaskColumn::Todo)
            .map(|t| t.id)
            .collect();
        assert_eq!(todo_ids, vec![c, a, b]);

        assert_eq!(
            reorder_kanban_task(&mut tasks, a, TaskColumn::Todo, DropPlacement::Before(a)),
            None
        );

        let res = reorder_kanban_task(
            &mut tasks,
            b,
            TaskColumn::InProgress,
            DropPlacement::After(d),
        );
        assert_eq!(res, Some((TaskColumn::Todo, TaskColumn::InProgress)));
        let ip_ids: Vec<TaskId> = tasks
            .iter()
            .filter(|t| t.column == TaskColumn::InProgress)
            .map(|t| t.id)
            .collect();
        assert_eq!(ip_ids, vec![d, b]);

        let res = reorder_kanban_task(&mut tasks, a, TaskColumn::Done, DropPlacement::End);
        assert_eq!(res, Some((TaskColumn::Todo, TaskColumn::Done)));
        assert_eq!(
            tasks.iter().find(|t| t.id == a).map(|t| t.column),
            Some(TaskColumn::Done)
        );
    }

    #[test]
    fn shift_task_in_column_moves_up_and_down_bounded() {
        let mut tasks = vec![
            make_task("T1", TaskColumn::Todo),
            make_task("Other", TaskColumn::Review),
            make_task("T2", TaskColumn::Todo),
            make_task("T3", TaskColumn::Todo),
        ];
        let (t1, t2, t3) = (tasks[0].id, tasks[2].id, tasks[3].id);

        assert!(!shift_task_in_column(&mut tasks, t1, -1));
        assert!(!shift_task_in_column(&mut tasks, t3, 1));
        assert!(shift_task_in_column(&mut tasks, t3, -1));

        let order: Vec<TaskId> = tasks
            .iter()
            .filter(|t| t.column == TaskColumn::Todo)
            .map(|t| t.id)
            .collect();
        assert_eq!(order, vec![t1, t3, t2]);

        assert!(shift_task_in_column(&mut tasks, t1, 1));
        let order2: Vec<TaskId> = tasks
            .iter()
            .filter(|t| t.column == TaskColumn::Todo)
            .map(|t| t.id)
            .collect();
        assert_eq!(order2, vec![t3, t1, t2]);
    }

    #[test]
    fn task_labels_deduplicate_and_agent_prompt_includes_rich_metadata() {
        let mut task = KanbanTask::new("Polish Kanban", "Add drag and drop");
        task.labels = vec!["ux".into(), "  Bug ".into(), "UX".into()];
        task.subtasks = vec![
            KanbanSubtask {
                id: Uuid::new_v4(),
                title: "Drag preview".into(),
                done: true,
            },
            KanbanSubtask::new("Insertion line"),
        ];
        task.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-7".into(),
            key: "ENG-7".into(),
            url: "https://linear.app/acme/issue/ENG-7".into(),
            assignee: Some("Justin".into()),
            project_name: Some("Kanban Redesign".into()),
            cycle_name: Some("Cycle 14".into()),
            due_date: Some("2026-12-20".into()),
            branch_name: Some("justin/eng-7-polish-kanban".into()),
            label_colors: vec![ExternalLabel {
                name: "UX".into(),
                color: Some("#5E6AD2".into()),
            }],
            ..Default::default()
        });
        assert_eq!(task.all_labels(), vec!["ux".to_string(), "Bug".to_string()]);
        assert_eq!(task.label_color("ux"), Some("#5E6AD2"));
        assert_eq!(task.subtask_progress(), (1, 2));
        let prompt = task.agent_prompt();
        assert!(prompt.contains("[Linear ENG-7]"));
        assert!(prompt.contains("- [x] Drag preview"));
        assert!(prompt.contains("- [ ] Insertion line"));
        assert!(prompt.contains("Assignee: Justin"));
        assert!(prompt.contains("Project: Kanban Redesign"));
        assert!(prompt.contains("Cycle: Cycle 14"));
        assert!(prompt.contains("Due: 2026-12-20"));
        assert!(prompt.contains("Git Branch: justin/eng-7-polish-kanban"));
        assert!(prompt.contains("Issue URL: https://linear.app/acme/issue/ENG-7"));
    }

    #[test]
    fn filter_facets_sort_and_grouping_cover_all_dimensions() {
        let viewer = SyncViewerIdentity {
            id: "u-justin".into(),
            name: "Justin Smith".into(),
            display_name: "justin".into(),
            email: Some("justin@acme.com".into()),
        };

        let mut t1 = KanbanTask::new("Fix Linear pagination", "Use cursor paging");
        t1.column = TaskColumn::InProgress;
        t1.priority = TaskPriority::Urgent;
        t1.linked_pane_id = Some(PaneId::new());
        t1.updated_ms = 200;
        t1.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-10".into(),
            key: "ENG-10".into(),
            assignee: Some("Justin Smith".into()),
            assignee_id: Some("u-justin".into()),
            assignee_email: Some("justin@acme.com".into()),
            team_key: Some("ENG".into()),
            team_name: Some("Engineering".into()),
            project_name: Some("Sync Engine".into()),
            project_color: Some("#3B82F6".into()),
            cycle_name: Some("Sprint 4".into()),
            due_date: Some("2026-12-01".into()),
            labels: vec!["bug".into(), "linear".into()],
            label_colors: vec![ExternalLabel {
                name: "bug".into(),
                color: Some("#EF4444".into()),
            }],
            remote_updated_ms: Some(300),
            ..Default::default()
        });

        let mut t2 = KanbanTask::new("Ship dark theme polish", "Align spacing");
        t2.column = TaskColumn::Todo;
        t2.priority = TaskPriority::High;
        t2.updated_ms = 500;
        t2.external = Some(ExternalIssueRef {
            provider: IssueSyncProvider::Linear,
            external_id: "lin-2".into(),
            key: "ENG-2".into(),
            assignee: Some("Alex".into()),
            team_key: Some("DES".into()),
            team_name: Some("Design".into()),
            project_name: Some("UI Polish".into()),
            due_date: Some("2026-12-15".into()),
            labels: vec!["ux".into()],
            ..Default::default()
        });

        let mut t3 = KanbanTask::new("Write release notes", "Local scratch");
        t3.column = TaskColumn::Done;
        t3.priority = TaskPriority::Low;
        t3.due_date = Some("2026-11-01".into()); // Done tasks are NOT overdue
        t3.updated_ms = 100;

        let tasks = vec![t1, t2, t3];
        let today = "2026-12-08";

        // Viewer matching & overdue detection
        assert!(tasks[0].matches_viewer(&viewer));
        assert!(!tasks[1].matches_viewer(&viewer));
        assert!(tasks[0].is_overdue(today));
        assert!(!tasks[1].is_overdue(today));
        assert!(!tasks[2].is_overdue(today));

        // Facet extraction
        let facets = extract_kanban_facets(&tasks, Some(&viewer), today);
        assert_eq!(facets.mine_count, 1);
        assert_eq!(facets.unassigned_count, 1);
        assert_eq!(facets.linear_count, 2);
        assert_eq!(facets.local_count, 1);
        assert_eq!(facets.jira_count, 0);
        assert_eq!(facets.agent_linked_count, 1);
        assert_eq!(facets.overdue_count, 1);
        assert_eq!(facets.assignees.len(), 2);
        let bug_facet = facets
            .labels
            .iter()
            .find(|l| l.value == "bug")
            .expect("bug label facet");
        assert_eq!(bug_facet.color.as_deref(), Some("#EF4444"));
        let sync_proj = facets
            .projects
            .iter()
            .find(|p| p.value == "Sync Engine")
            .expect("project facet");
        assert_eq!(sync_proj.color.as_deref(), Some("#3B82F6"));

        // Filter: only_mine
        let mut q = KanbanFilterQuery {
            only_mine: true,
            ..Default::default()
        };
        assert!(q.is_active());
        assert_eq!(q.active_count(), 1);
        let mine = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Manual, false, today);
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].title, "Fix Linear pagination");

        // Filter: only_unassigned
        q.clear();
        assert!(!q.is_active());
        q.only_unassigned = true;
        let unassigned = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Manual, false, today);
        assert_eq!(unassigned.len(), 1);
        assert_eq!(unassigned[0].title, "Write release notes");

        // Filter: only_overdue
        q.clear();
        q.only_overdue = true;
        let overdue = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Manual, false, today);
        assert_eq!(overdue.len(), 1);
        assert_eq!(overdue[0].title, "Fix Linear pagination");

        // Filter: multi-token search across key + label
        q.clear();
        q.search = "eng-10 bug".to_string();
        let searched = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Manual, false, today);
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].title, "Fix Linear pagination");

        // Sorting: Key natural order (ENG-2 before ENG-10, local last)
        q.clear();
        let by_key = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Key, false, today);
        assert_eq!(
            by_key.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            vec!["Ship dark theme polish", "Fix Linear pagination", "Write release notes"]
        );

        // Sorting: Priority descending (Urgent -> High -> Low)
        let by_prio = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Priority, true, today);
        assert_eq!(
            by_prio.iter().map(|t| t.priority).collect::<Vec<_>>(),
            vec![TaskPriority::Urgent, TaskPriority::High, TaskPriority::Low]
        );

        // Sorting: Updated descending (500 -> 300 -> 100)
        let by_upd = filter_and_sort_tasks(&tasks, &q, Some(&viewer), KanbanSortBy::Updated, true, today);
        assert_eq!(
            by_upd.iter().map(|t| t.effective_updated_ms()).collect::<Vec<_>>(),
            vec![500, 300, 100]
        );

        // Grouping across all 5 dimensions
        let all_refs: Vec<&KanbanTask> = tasks.iter().collect();
        let by_status = group_tasks(all_refs.clone(), KanbanGroupBy::Status);
        assert_eq!(by_status.len(), 4);
        assert_eq!(by_status[0].tasks.len(), 1); // Todo
        assert_eq!(by_status[1].tasks.len(), 1); // InProgress
        assert_eq!(by_status[2].tasks.len(), 0); // Review
        assert_eq!(by_status[3].tasks.len(), 1); // Done

        let by_assignee = group_tasks(all_refs.clone(), KanbanGroupBy::Assignee);
        assert_eq!(
            by_assignee.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            vec!["Alex", "Justin Smith", "Unassigned"]
        );

        let by_priority_group = group_tasks(all_refs.clone(), KanbanGroupBy::Priority);
        assert_eq!(
            by_priority_group.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            vec!["Urgent", "High", "Low"]
        );

        let by_project = group_tasks(all_refs.clone(), KanbanGroupBy::Project);
        assert_eq!(
            by_project.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            vec!["Sync Engine", "UI Polish", "No Project"]
        );

        let by_team = group_tasks(all_refs, KanbanGroupBy::Team);
        assert_eq!(
            by_team.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            vec!["DES · Design", "ENG · Engineering", "Local / No Team"]
        );
    }

    #[test]
    fn unix_secs_to_ymd_formats_epoch_and_leap_years() {
        assert_eq!(unix_secs_to_ymd(0), "1970-01-01");
        assert_eq!(unix_secs_to_ymd(1_709_164_800), "2024-02-29");
        assert_eq!(today_utc_ymd().len(), 10);
    }
}
