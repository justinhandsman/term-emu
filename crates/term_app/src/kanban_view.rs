use crate::components::{MarkdownView, SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, px};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{ControlSize, Sizing as _, Theme as BezelTheme, content_shadows, frame_shadows};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::menu::Item;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{ButtonStyle, Buttons as _, Status as _, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, BoxShadow, ClipboardItem, Context, CursorStyle, DragMoveEvent,
    Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseUpEvent, ParentElement, Render, Rgba,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, point, relative,
};
use std::collections::{HashSet, VecDeque};
use std::process::Command;
use std::time::Duration;
use term_core::kanban::KanbanViewDefaults;
use term_core::keychain::keychain_delete_secret;
use term_core::{
    AgentBackend, DetectedAgent, DropPlacement, ExternalIssueRef, IssueSyncProvider, KanbanFacets,
    KanbanFilterQuery, KanbanGroup, KanbanGroupBy, KanbanSortBy, KanbanSourceFilter, KanbanSubtask,
    KanbanSyncConfig, KanbanTask, KanbanViewMode, LinearSyncBundle, PaneId, SpaceId,
    SyncViewerIdentity, TaskColumn, TaskId, TaskPriority, detect_available_backends,
    extract_kanban_facets, fetch_jira_issues, fetch_linear_sync_bundle, filter_and_sort_tasks,
    group_tasks, keychain_get_secret, keychain_set_secret, merge_synced_tasks, now_unix_ms,
    push_jira_issue_column, push_linear_issue_column, push_linear_issue_update,
    reorder_kanban_task, today_utc_ymd,
};

const QUICK_LABEL_SUGGESTIONS: &[&str] = &["bug", "ux", "backend"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BannerTone {
    Info,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone)]
pub enum KanbanViewEvent {
    Focused(PaneId),
    TasksChanged(Vec<KanbanTask>),
    SyncConfigChanged(Box<KanbanSyncConfig>),
    SaveViewDefaults(Option<KanbanViewDefaults>),
    DispatchTaskToAgent {
        task_id: TaskId,
        backend: AgentBackend,
        prompt: String,
    },
    SolveTicketInWorktree {
        task_id: TaskId,
        branch_slug: String,
        backend: AgentBackend,
        prompt: String,
    },
    FocusLinkedPane(PaneId),
    OpenDiff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CardDensity {
    #[default]
    Comfortable,
    Compact,
}

fn saved_view(settings: &term_core::AppSettings, space_id: SpaceId) -> Option<KanbanViewDefaults> {
    settings.kanban_views.get(&space_id).copied()
}

impl CardDensity {
    fn from_compact(compact: bool) -> Self {
        if compact {
            Self::Compact
        } else {
            Self::Comfortable
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Comfortable => "Comfortable",
            Self::Compact => "Compact",
        }
    }

    fn toggle(self) -> Self {
        match self {
            Self::Comfortable => Self::Compact,
            Self::Compact => Self::Comfortable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DescriptionTab {
    #[default]
    Edit,
    Preview,
}

#[derive(Clone, Debug)]
struct DraggedKanbanCard {
    source_pane_id: PaneId,
    task_id: TaskId,
    source_column: TaskColumn,
    title: String,
    priority: TaskPriority,
    issue_key: Option<String>,
    assignee: Option<String>,
}

struct DraggedKanbanGhost {
    title: String,
    priority: TaskPriority,
    issue_key: Option<String>,
    assignee: Option<String>,
}

impl DraggedKanbanGhost {
    fn from_drag(drag: &DraggedKanbanCard) -> Self {
        Self {
            title: drag.title.clone(),
            priority: drag.priority,
            issue_key: drag.issue_key.clone(),
            assignee: drag.assignee.clone(),
        }
    }
}

impl Render for DraggedKanbanGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = BezelTheme::of(cx);
        let title_preview = truncate_chars(self.title.trim(), 56);
        let accent_bar = priority_accent_color(self.priority, bt);

        div()
            .w(px(248.0))
            .rounded(px(BezelTheme::button_radius()))
            .bg(bt.surface_overlay)
            .border_1()
            .border_color(bt.accent)
            .shadow(frame_shadows())
            .font_family(bt.font_sans.clone())
            .overflow_hidden()
            .flex()
            .flex_row()
            .when_some(accent_bar, |el, color| {
                el.child(div().w(px(2.5)).flex_none().bg(color))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(10.0))
                    .py(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(render_priority_icon(self.priority, bt))
                                    .when_some(self.issue_key.clone(), |row, key| {
                                        row.child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_muted)
                                                .child(key),
                                        )
                                    }),
                            )
                            .when_some(self.assignee.clone(), |row, name| {
                                row.child(render_avatar(&name, 18.0, bt))
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .truncate()
                            .child(title_preview),
                    ),
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum KanbanDropTarget {
    StatusColumn {
        column: TaskColumn,
        placement: DropPlacement,
    },
    DynamicGroup {
        group_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskDetailState {
    task_id: TaskId,
    confirming_delete: bool,
    desc_tab: DescriptionTab,
    assignee_picker_open: bool,
    pending_remote_text_push: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum ActiveDrawer {
    #[default]
    None,
    TaskDetail(TaskDetailState),
    SyncSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InlineAddState {
    col: TaskColumn,
    at_bottom: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NewTaskDraft {
    open: bool,
    priority: TaskPriority,
    column: TaskColumn,
}

impl Default for NewTaskDraft {
    fn default() -> Self {
        Self {
            open: false,
            priority: TaskPriority::Medium,
            column: TaskColumn::Todo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SyncOp {
    Pull {
        provider: IssueSyncProvider,
    },
    PushColumn {
        task_id: TaskId,
        provider: IssueSyncProvider,
        external_id: String,
        issue_key: String,
        target_col: TaskColumn,
    },
    PushIssueUpdate {
        task_id: TaskId,
        external_id: String,
        issue_key: String,
        title: Option<String>,
        description: Option<String>,
        priority: Option<TaskPriority>,
        assignee_id: Option<Option<String>>,
    },
}

impl SyncOp {
    fn provider(&self) -> IssueSyncProvider {
        match self {
            Self::Pull { provider } | Self::PushColumn { provider, .. } => *provider,
            Self::PushIssueUpdate { .. } => IssueSyncProvider::Linear,
        }
    }
}

#[derive(Debug, Default)]
struct SyncQueue {
    pending: VecDeque<SyncOp>,
    active: Option<SyncOp>,
}

impl SyncQueue {
    fn enqueue_pull(&mut self, provider: IssueSyncProvider) -> bool {
        let already_active = matches!(
            self.active,
            Some(SyncOp::Pull { provider: active }) if active == provider
        );
        let already_pending = self
            .pending
            .iter()
            .any(|op| matches!(op, SyncOp::Pull { provider: p } if *p == provider));
        if already_active || already_pending {
            return false;
        }
        self.pending.push_back(SyncOp::Pull { provider });
        true
    }

    fn enqueue_push_column(
        &mut self,
        task_id: TaskId,
        provider: IssueSyncProvider,
        external_id: String,
        issue_key: String,
        target_col: TaskColumn,
    ) {
        if let Some(existing) = self.pending.iter_mut().find_map(|op| match op {
            SyncOp::PushColumn {
                task_id: existing_id,
                target_col: existing_col,
                ..
            } if *existing_id == task_id => Some(existing_col),
            _ => None,
        }) {
            *existing = target_col;
            return;
        }
        self.pending.push_back(SyncOp::PushColumn {
            task_id,
            provider,
            external_id,
            issue_key,
            target_col,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_linear_update(
        &mut self,
        task_id: TaskId,
        external_id: String,
        issue_key: String,
        title: Option<String>,
        description: Option<String>,
        priority: Option<TaskPriority>,
        assignee_id: Option<Option<String>>,
    ) {
        if title.is_none()
            && description.is_none()
            && priority.is_none()
            && assignee_id.is_none()
        {
            return;
        }
        if let Some(SyncOp::PushIssueUpdate {
            title: cur_title,
            description: cur_desc,
            priority: cur_prio,
            assignee_id: cur_aid,
            ..
        }) = self.pending.iter_mut().find(|op| {
            matches!(
                op,
                SyncOp::PushIssueUpdate {
                    task_id: existing_id,
                    ..
                } if *existing_id == task_id
            )
        }) {
            if title.is_some() {
                *cur_title = title;
            }
            if description.is_some() {
                *cur_desc = description;
            }
            if priority.is_some() {
                *cur_prio = priority;
            }
            if assignee_id.is_some() {
                *cur_aid = assignee_id;
            }
            return;
        }
        self.pending.push_back(SyncOp::PushIssueUpdate {
            task_id,
            external_id,
            issue_key,
            title,
            description,
            priority,
            assignee_id,
        });
    }

    fn pop_next(&mut self) -> Option<SyncOp> {
        if self.active.is_some() {
            return None;
        }
        let next = self.pending.pop_front()?;
        self.active = Some(next.clone());
        Some(next)
    }

    fn finish_active(&mut self) -> Option<SyncOp> {
        self.active.take()
    }

    fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    fn active_pull_provider(&self) -> Option<IssueSyncProvider> {
        match self.active {
            Some(SyncOp::Pull { provider }) => Some(provider),
            _ => None,
        }
    }

    fn pending_count(&self) -> usize {
        self.pending.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeychainWriteOutcome {
    Saved,
    Deleted,
    Skipped,
    SaveFailed(String),
    DeleteFailed(String),
}

#[derive(Debug, Clone, Copy)]
enum CardMenuAction {
    OpenDetails,
    MoveTo(TaskColumn),
    SetPriority(TaskPriority),
    FocusAgentPane(PaneId),
    DispatchAgent,
    SolveInWorktree,
    OpenExternalUrl,
    CopyKeyOrTitle,
    DeleteTask,
}

#[derive(Debug, Clone)]
enum CardMenuRow {
    Action(CardMenuAction),
    Submenu(Vec<CardMenuAction>),
    Separator,
}

#[derive(Debug, Clone)]
enum ActiveFilterChip {
    Search(String),
    OnlyMine,
    OnlyUnassigned,
    OnlyWithAgent,
    OnlyOverdue,
    Assignee(String),
    Priority(TaskPriority),
    Source(KanbanSourceFilter),
    Project(String),
    Team(String),
    Cycle(String),
    Label(String),
}

impl ActiveFilterChip {
    fn label(&self) -> String {
        match self {
            Self::Search(s) => format!("Search: \"{}\"", truncate_chars(s, 18)),
            Self::OnlyMine => "My Issues".to_string(),
            Self::OnlyUnassigned => "Unassigned".to_string(),
            Self::OnlyWithAgent => "With Agent".to_string(),
            Self::OnlyOverdue => "Overdue".to_string(),
            Self::Assignee(a) => format!("Assignee: {}", truncate_chars(a, 18)),
            Self::Priority(p) => format!("Priority: {}", p.label()),
            Self::Source(s) => format!("Source: {}", s.label()),
            Self::Project(p) => format!("Project: {}", truncate_chars(p, 18)),
            Self::Team(t) => format!("Team: {}", truncate_chars(t, 16)),
            Self::Cycle(c) => format!("Cycle: {}", truncate_chars(c, 16)),
            Self::Label(l) => format!("Label: {}", truncate_chars(l, 18)),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure formatting, color, avatar, sorting & navigation helpers
// ---------------------------------------------------------------------------

fn column_index(col: TaskColumn) -> usize {
    match col {
        TaskColumn::Todo => 0,
        TaskColumn::InProgress => 1,
        TaskColumn::Review => 2,
        TaskColumn::Done => 3,
    }
}

fn nearest_expanded_column(
    collapsed: &HashSet<TaskColumn>,
    from_col: TaskColumn,
) -> Option<TaskColumn> {
    let from_idx = column_index(from_col);
    TaskColumn::ALL
        .iter()
        .copied()
        .filter(|col| !collapsed.contains(col))
        .min_by_key(|col| {
            let idx = column_index(*col);
            (idx.abs_diff(from_idx), idx)
        })
}

fn column_rail_label(col: TaskColumn) -> &'static str {
    match col {
        TaskColumn::Todo => "TODO",
        TaskColumn::InProgress => "PROG",
        TaskColumn::Review => "REV",
        TaskColumn::Done => "DONE",
    }
}

fn column_dot_color(col: TaskColumn, bt: &BezelTheme) -> Hsla {
    match col {
        TaskColumn::Todo => bt.text_faint,
        TaskColumn::InProgress => bt.accent,
        TaskColumn::Review => bt.warning,
        TaskColumn::Done => bt.success,
    }
}

fn priority_accent_color(priority: TaskPriority, bt: &BezelTheme) -> Option<Hsla> {
    match priority {
        TaskPriority::Urgent => Some(bt.danger),
        TaskPriority::High => Some(bt.warning),
        TaskPriority::Medium | TaskPriority::Low | TaskPriority::None => None,
    }
}

fn card_surface_bg(bt: &BezelTheme) -> Hsla {
    if bt.appearance.is_dark() {
        bt.surface_raised
    } else {
        bt.surface_card
    }
}

fn default_sort_desc(sort_by: KanbanSortBy) -> bool {
    match sort_by {
        KanbanSortBy::Manual | KanbanSortBy::Priority | KanbanSortBy::Updated => true,
        KanbanSortBy::DueDate | KanbanSortBy::Assignee | KanbanSortBy::Key => false,
    }
}

fn parse_hex_color(raw: &str) -> Option<Hsla> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    let (r, g, b, a) = match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            (r * 17, g * 17, b * 17, 255u8)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            (r, g, b, 255u8)
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            (r, g, b, a)
        }
        _ => return None,
    };
    Some(
        Rgba {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: f32::from(a) / 255.0,
        }
        .into(),
    )
}

fn hash_name_ci(text: &str) -> usize {
    text.trim()
        .to_ascii_lowercase()
        .bytes()
        .fold(5381usize, |acc, b| {
            acc.wrapping_mul(33).wrapping_add(b as usize)
        })
}

fn assignee_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        [] => "?".to_string(),
        [single] => {
            let mut chars = single.chars();
            let mut out = String::new();
            if let Some(c1) = chars.next() {
                out.extend(c1.to_uppercase());
            }
            if let Some(c2) = chars.next() {
                out.extend(c2.to_uppercase());
            }
            out
        }
        [first, .., last] => {
            let mut out = String::new();
            if let Some(c1) = first.chars().next() {
                out.extend(c1.to_uppercase());
            }
            if let Some(c2) = last.chars().next() {
                out.extend(c2.to_uppercase());
            }
            out
        }
    }
}

fn assignee_short_name(name: &str) -> String {
    let trimmed = name.trim();
    let first = trimmed.split_whitespace().next().unwrap_or(trimmed);
    truncate_chars(first, 12)
}

fn assignee_avatar_color(name: &str, bt: &BezelTheme) -> Hsla {
    bt.categorical(hash_name_ci(name))
}

fn label_dot_color(label: &str, bt: &BezelTheme) -> Hsla {
    let lower = label.trim().to_ascii_lowercase();
    if lower.contains("bug")
        || lower.contains("err")
        || lower.contains("crash")
        || lower.contains("urgent")
        || lower.contains("p0")
        || lower.contains("sec")
    {
        return bt.danger;
    }
    if lower.contains("ux")
        || lower.contains("ui")
        || lower.contains("design")
        || lower.contains("feat")
        || lower.contains("polish")
    {
        return bt.accent;
    }
    if lower.contains("done") || lower.contains("ship") || lower.contains("qa") {
        return bt.success;
    }
    if lower.contains("wip") || lower.contains("block") || lower.contains("review") {
        return bt.warning;
    }
    bt.categorical(hash_name_ci(&lower))
}

fn label_pill_color(task: &KanbanTask, label: &str, bt: &BezelTheme) -> Hsla {
    task.label_color(label)
        .and_then(parse_hex_color)
        .unwrap_or_else(|| label_dot_color(label, bt))
}

fn format_relative_age(ts_ms: u64, now_ms: u64) -> String {
    if ts_ms == 0 {
        return String::new();
    }
    let elapsed_secs = now_ms.saturating_sub(ts_ms) / 1000;
    if elapsed_secs < 60 {
        "now".to_string()
    } else if elapsed_secs < 3600 {
        format!("{}m", elapsed_secs / 60)
    } else if elapsed_secs < 86_400 {
        format!("{}h", elapsed_secs / 3600)
    } else if elapsed_secs < 86_400 * 30 {
        format!("{}d", elapsed_secs / 86_400)
    } else {
        format!("{}mo", elapsed_secs / (86_400 * 30))
    }
}

fn format_estimate(est: f32) -> String {
    if (est - est.round()).abs() < 0.05 {
        format!("{}pt", est.round() as i64)
    } else {
        format!("{est:.1}pt")
    }
}

fn format_comment_count(count: u32) -> String {
    if count >= 50 {
        "50+".to_string()
    } else {
        count.to_string()
    }
}

fn scoped_group_key(group_by: KanbanGroupBy, key: &str) -> String {
    format!("{group_by:?}:{key}")
}

fn format_due_short(raw: &str) -> String {
    let trimmed = raw.trim();
    let ymd = trimmed.get(..10).unwrap_or(trimmed);
    let mut parts = ymd.split('-');
    let (_y, m_str, d_str) = match (parts.next(), parts.next(), parts.next()) {
        (Some(y), Some(m), Some(d)) => (y, m, d),
        _ => return truncate_chars(trimmed, 10),
    };
    let (Ok(m), Ok(d)) = (m_str.parse::<u32>(), d_str.parse::<u32>()) else {
        return truncate_chars(trimmed, 10);
    };
    let month = match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => return truncate_chars(trimmed, 10),
    };
    format!("{month} {d}")
}

fn format_cycle_short(ext: &ExternalIssueRef) -> Option<String> {
    if let Some(num) = ext.cycle_number {
        return Some(format!("C{num}"));
    }
    ext.cycle_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|name| truncate_chars(name, 14))
}

fn remote_status_differs(task: &KanbanTask) -> Option<(&str, Option<&str>)> {
    let ext = task.external.as_ref()?;
    let remote = ext.remote_status.trim();
    if remote.is_empty() {
        return None;
    }
    let col_label = task.column.label();
    if remote.eq_ignore_ascii_case(col_label) {
        return None;
    }
    // Also treat "To Do" as identical to "Todo"
    if task.column == TaskColumn::Todo && remote.eq_ignore_ascii_case("to do") {
        return None;
    }
    Some((remote, ext.remote_state_color.as_deref()))
}

fn active_viewer(sync: &KanbanSyncConfig) -> Option<&SyncViewerIdentity> {
    sync.linear_viewer.as_ref().or(sync.jira_viewer.as_ref())
}

fn viewer_display_label(viewer: &SyncViewerIdentity) -> String {
    let name = viewer.display_name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    let full = viewer.name.trim();
    if !full.is_empty() {
        return full.to_string();
    }
    viewer.email.clone().unwrap_or_else(|| "Me".to_string())
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", prefix.trim_end())
    } else {
        prefix
    }
}

fn description_preview(desc: &str, max_chars: usize) -> String {
    let collapsed = desc.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max_chars)
}

#[derive(Default)]
struct DeleteHistory {
    entries: VecDeque<(usize, KanbanTask)>,
    banner_hidden: bool,
}

impl DeleteHistory {
    const LIMIT: usize = 20;

    fn delete(&mut self, tasks: &mut Vec<KanbanTask>, id: TaskId) -> Option<TaskColumn> {
        // Synced issues are owned by the provider and can reappear on the next pull.
        let index = tasks
            .iter()
            .position(|t| t.id == id && t.external.is_none())?;
        let task = tasks.remove(index);
        let column = task.column;
        if self.entries.len() == Self::LIMIT {
            self.entries.pop_front();
        }
        self.entries.push_back((index, task));
        self.banner_hidden = false;
        Some(column)
    }

    fn reconcile(&mut self, tasks: &[KanbanTask]) {
        // A sibling pane may already have restored or updated an issue.
        self.entries
            .retain(|(_, deleted)| !tasks.iter().any(|t| t.id == deleted.id));
    }

    fn restore(&mut self, tasks: &mut Vec<KanbanTask>) -> Option<(TaskId, TaskColumn)> {
        let (index, task) = self.entries.pop_back()?;
        if tasks.iter().any(|t| t.id == task.id) {
            return None;
        }
        let focus = (task.id, task.column);
        tasks.insert(index.min(tasks.len()), task);
        Some(focus)
    }

    fn banner(&self) -> Option<String> {
        if self.banner_hidden {
            return None;
        }
        let (_, task) = self.entries.back()?;
        let title = description_preview(&task.title, 48);
        let title = if title.is_empty() { "Untitled" } else { &title };
        Some(match self.entries.len() {
            1 => format!("Deleted \"{title}\""),
            count => format!("{count} deleted · Last: \"{title}\""),
        })
    }
}

fn scoped_task_key(pane_key: u64, task_key: u64) -> u64 {
    pane_key.rotate_left(17) ^ task_key
}

fn sanitize_persisted_sync_config(config: &KanbanSyncConfig) -> KanbanSyncConfig {
    let mut cfg = config.clone();
    cfg.linear.api_key = String::new();
    cfg.jira.api_token = String::new();
    cfg
}

pub fn keychain_account_key(space_name: &str, provider: IssueSyncProvider) -> String {
    let slug: String = space_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(32)
        .collect();
    let suffix = if slug.is_empty() {
        "default"
    } else {
        slug.as_str()
    };
    match provider {
        IssueSyncProvider::Linear => format!("kanban-linear-api-key-{suffix}"),
        IssueSyncProvider::Jira => format!("kanban-jira-api-token-{suffix}"),
    }
}

pub fn keychain_account_key_for_space(space_id: SpaceId, provider: IssueSyncProvider) -> String {
    let suffix = format!("space-{}", space_id.0);
    match provider {
        IssueSyncProvider::Linear => format!("kanban-linear-api-key-{suffix}"),
        IssueSyncProvider::Jira => format!("kanban-jira-api-token-{suffix}"),
    }
}

fn validate_external_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("External URL is empty.");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("External URL contains invalid whitespace or control characters.");
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return Err("Only http:// and https:// URLs are allowed.");
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') || host.starts_with('-') {
        return Err("External URL is missing a valid host.");
    }
    Ok(trimmed.to_string())
}

fn format_short_pane_id(pane_id: PaneId) -> String {
    let raw = pane_id.0.to_string();
    let short: String = raw.chars().take(8).collect();
    format!("pane-{short}")
}

fn toggle_ci_string(vec: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(pos) = vec.iter().position(|v| v.eq_ignore_ascii_case(trimmed)) {
        vec.remove(pos);
    } else {
        vec.push(trimmed.to_string());
    }
}

fn contains_ci_string(slice: &[String], value: &str) -> bool {
    let trimmed = value.trim();
    slice.iter().any(|v| v.eq_ignore_ascii_case(trimmed))
}

fn compute_card_drop_placement(
    cursor_y: f32,
    bounds_top: f32,
    bounds_height: f32,
    target_task_id: TaskId,
) -> DropPlacement {
    let midpoint = bounds_top + bounds_height * 0.5;
    if cursor_y < midpoint {
        DropPlacement::Before(target_task_id)
    } else {
        DropPlacement::After(target_task_id)
    }
}

fn resolve_column_drop_placement(
    drop_target: Option<&KanbanDropTarget>,
    col: TaskColumn,
) -> DropPlacement {
    match drop_target {
        Some(KanbanDropTarget::StatusColumn { column, placement }) if *column == col => *placement,
        _ => DropPlacement::End,
    }
}

fn materialize_sort_order(
    tasks: &mut Vec<KanbanTask>,
    sort_by: KanbanSortBy,
    sort_desc: bool,
    today_ymd: &str,
) {
    if sort_by == KanbanSortBy::Manual {
        return;
    }
    let ordered_ids: Vec<TaskId> = filter_and_sort_tasks(
        tasks,
        &KanbanFilterQuery::default(),
        None,
        sort_by,
        sort_desc,
        today_ymd,
    )
    .into_iter()
    .map(|t| t.id)
    .collect();
    let mut by_id: std::collections::HashMap<TaskId, KanbanTask> =
        tasks.drain(..).map(|t| (t.id, t)).collect();
    for id in ordered_ids {
        if let Some(t) = by_id.remove(&id) {
            tasks.push(t);
        }
    }
    for (_, rem) in by_id {
        tasks.push(rem);
    }
}

/// Applies a card drop to `tasks`, auto-switching `sort_by` to `KanbanSortBy::Manual`
/// when dragging within the same column while a non-manual sort is active.
fn apply_card_drop(
    tasks: &mut Vec<KanbanTask>,
    task_id: TaskId,
    target_col: TaskColumn,
    placement: DropPlacement,
    sort_by: &mut KanbanSortBy,
    sort_desc: bool,
    today_ymd: &str,
) -> Option<(TaskColumn, TaskColumn, bool)> {
    let old_col_before = tasks.iter().find(|t| t.id == task_id)?.column;
    if matches!(
        placement,
        DropPlacement::Before(anchor) | DropPlacement::After(anchor)
            if anchor == task_id && old_col_before == target_col
    ) {
        return None;
    }

    let switching_to_manual = old_col_before == target_col && *sort_by != KanbanSortBy::Manual;
    if switching_to_manual {
        materialize_sort_order(tasks, *sort_by, sort_desc, today_ymd);
    }

    let effective_placement = if old_col_before != target_col && *sort_by != KanbanSortBy::Manual {
        DropPlacement::End
    } else {
        placement
    };

    let moved = reorder_kanban_task(tasks, task_id, target_col, effective_placement);
    match moved {
        Some((old_col, new_col)) => {
            if switching_to_manual {
                *sort_by = KanbanSortBy::Manual;
            }
            Some((old_col, new_col, switching_to_manual))
        }
        None => {
            if switching_to_manual {
                *sort_by = KanbanSortBy::Manual;
                Some((old_col_before, target_col, true))
            } else {
                None
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn shift_task_among_visible(
    tasks: &mut Vec<KanbanTask>,
    visible_col_ids: &[TaskId],
    task_id: TaskId,
    col: TaskColumn,
    delta: isize,
    sort_by: &mut KanbanSortBy,
    sort_desc: bool,
    today_ymd: &str,
) -> Option<bool> {
    if delta == 0 {
        return None;
    }
    let pos = visible_col_ids.iter().position(|&id| id == task_id)?;
    let placement = if delta < 0 {
        if pos == 0 {
            return None;
        }
        DropPlacement::Before(visible_col_ids[pos - 1])
    } else {
        if pos + 1 >= visible_col_ids.len() {
            return None;
        }
        DropPlacement::After(visible_col_ids[pos + 1])
    };

    let switched_to_manual = *sort_by != KanbanSortBy::Manual;
    if switched_to_manual {
        materialize_sort_order(tasks, *sort_by, sort_desc, today_ymd);
        *sort_by = KanbanSortBy::Manual;
    }

    let moved = reorder_kanban_task(tasks, task_id, col, placement).is_some();
    if moved || switched_to_manual {
        Some(switched_to_manual)
    } else {
        None
    }
}

fn navigate_vertical(
    ids: &[TaskId],
    current: Option<TaskId>,
    delta: isize,
) -> Option<TaskId> {
    if ids.is_empty() {
        return None;
    }
    match current.and_then(|id| ids.iter().position(|&x| x == id)) {
        Some(idx) => {
            let max_idx = (ids.len() - 1) as isize;
            let next_idx = (idx as isize + delta).clamp(0, max_idx) as usize;
            Some(ids[next_idx])
        }
        None => {
            if delta < 0 {
                ids.last().copied()
            } else {
                ids.first().copied()
            }
        }
    }
}

fn navigate_horizontal(
    columns_with_tasks: &[(TaskColumn, Vec<TaskId>)],
    collapsed: &HashSet<TaskColumn>,
    current_col: TaskColumn,
    current_task: Option<TaskId>,
    delta: isize,
) -> Option<(TaskColumn, Option<TaskId>)> {
    let visible: Vec<&(TaskColumn, Vec<TaskId>)> = columns_with_tasks
        .iter()
        .filter(|(col, _)| !collapsed.contains(col))
        .collect();
    if visible.is_empty() {
        return None;
    }
    let cur_vis_idx = visible.iter().position(|(col, _)| *col == current_col);
    let current_row = cur_vis_idx
        .and_then(|ci| {
            current_task.and_then(|tid| visible[ci].1.iter().position(|&id| id == tid))
        })
        .unwrap_or(0);

    let next_vis_idx = match cur_vis_idx {
        Some(ci) => {
            let max_idx = (visible.len() - 1) as isize;
            (ci as isize + delta).clamp(0, max_idx) as usize
        }
        None => {
            if delta < 0 {
                visible.len() - 1
            } else {
                0
            }
        }
    };

    let (target_col, target_ids) = visible[next_vis_idx];
    let next_task = if target_ids.is_empty() {
        None
    } else {
        Some(target_ids[current_row.min(target_ids.len() - 1)])
    };
    Some((*target_col, next_task))
}

fn parse_priority_from_group_key(key: &str) -> Option<TaskPriority> {
    match key.trim().to_ascii_lowercase().as_str() {
        "urgent" => Some(TaskPriority::Urgent),
        "high" => Some(TaskPriority::High),
        "medium" => Some(TaskPriority::Medium),
        "low" => Some(TaskPriority::Low),
        "none" => Some(TaskPriority::None),
        _ => None,
    }
}

fn build_active_filter_chips(query: &KanbanFilterQuery) -> Vec<ActiveFilterChip> {
    let mut chips = Vec::new();
    let trimmed = query.search.trim();
    if !trimmed.is_empty() {
        chips.push(ActiveFilterChip::Search(trimmed.to_string()));
    }
    if query.only_mine {
        chips.push(ActiveFilterChip::OnlyMine);
    }
    if query.only_unassigned {
        chips.push(ActiveFilterChip::OnlyUnassigned);
    }
    if query.only_with_agent {
        chips.push(ActiveFilterChip::OnlyWithAgent);
    }
    if query.only_overdue {
        chips.push(ActiveFilterChip::OnlyOverdue);
    }
    for a in &query.assignees {
        chips.push(ActiveFilterChip::Assignee(a.clone()));
    }
    for &p in &query.priorities {
        chips.push(ActiveFilterChip::Priority(p));
    }
    for &s in &query.sources {
        chips.push(ActiveFilterChip::Source(s));
    }
    for p in &query.projects {
        chips.push(ActiveFilterChip::Project(p.clone()));
    }
    for t in &query.teams {
        chips.push(ActiveFilterChip::Team(t.clone()));
    }
    for c in &query.cycles {
        chips.push(ActiveFilterChip::Cycle(c.clone()));
    }
    for l in &query.labels {
        chips.push(ActiveFilterChip::Label(l.clone()));
    }
    chips
}

// ---------------------------------------------------------------------------
// Visual micro-components (Priority Icons, Avatars, Drop Indicator, Icon Btn)
// ---------------------------------------------------------------------------

fn render_priority_icon(priority: TaskPriority, bt: &BezelTheme) -> AnyElement {
    match priority {
        TaskPriority::Urgent => div()
            .size(px(14.0))
            .rounded(px(3.5))
            .bg(bt.danger)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.0))
            .font_weight(FontWeight::BOLD)
            .text_color(bt.on_accent)
            .child("!")
            .into_any_element(),
        TaskPriority::High => {
            let color = bt.warning;
            div()
                .w(px(14.0))
                .h(px(13.0))
                .flex_none()
                .flex()
                .items_end()
                .justify_center()
                .gap(px(1.5))
                .pb(px(1.0))
                .child(div().w(px(2.5)).h(px(4.5)).rounded(px(1.0)).bg(color))
                .child(div().w(px(2.5)).h(px(7.5)).rounded(px(1.0)).bg(color))
                .child(div().w(px(2.5)).h(px(10.5)).rounded(px(1.0)).bg(color))
                .into_any_element()
        }
        TaskPriority::Medium => {
            let color = bt.warning;
            let dim = bt.border_strong;
            div()
                .w(px(14.0))
                .h(px(13.0))
                .flex_none()
                .flex()
                .items_end()
                .justify_center()
                .gap(px(1.5))
                .pb(px(1.0))
                .child(div().w(px(2.5)).h(px(4.5)).rounded(px(1.0)).bg(color))
                .child(div().w(px(2.5)).h(px(7.5)).rounded(px(1.0)).bg(color))
                .child(div().w(px(2.5)).h(px(10.5)).rounded(px(1.0)).bg(dim))
                .into_any_element()
        }
        TaskPriority::Low => {
            let color = bt.text_muted;
            let dim = bt.border_strong;
            div()
                .w(px(14.0))
                .h(px(13.0))
                .flex_none()
                .flex()
                .items_end()
                .justify_center()
                .gap(px(1.5))
                .pb(px(1.0))
                .child(div().w(px(2.5)).h(px(4.5)).rounded(px(1.0)).bg(color))
                .child(div().w(px(2.5)).h(px(7.5)).rounded(px(1.0)).bg(dim))
                .child(div().w(px(2.5)).h(px(10.5)).rounded(px(1.0)).bg(dim))
                .into_any_element()
        }
        TaskPriority::None => div()
            .w(px(14.0))
            .h(px(13.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(1.5))
            .child(div().w(px(2.5)).h(px(1.5)).rounded(px(1.0)).bg(bt.text_faint))
            .child(div().w(px(2.5)).h(px(1.5)).rounded(px(1.0)).bg(bt.text_faint))
            .child(div().w(px(2.5)).h(px(1.5)).rounded(px(1.0)).bg(bt.text_faint))
            .into_any_element(),
    }
}

fn render_avatar(name: &str, size: f32, bt: &BezelTheme) -> AnyElement {
    let bg = assignee_avatar_color(name, bt);
    let initials = assignee_initials(name);
    let font_size = (size * 0.48).clamp(8.5, 11.5);
    div()
        .size(px(size))
        .rounded_full()
        .flex_none()
        .bg(bg.opacity(0.22))
        .border_1()
        .border_color(bg.opacity(0.55))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(font_size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(bg)
        .child(initials)
        .into_any_element()
}

fn render_unassigned_avatar(size: f32, bt: &BezelTheme) -> AnyElement {
    div()
        .size(px(size))
        .rounded_full()
        .flex_none()
        .border_1()
        .border_color(bt.border_strong)
        .bg(bt.ink(0.03))
        .flex()
        .items_center()
        .justify_center()
        .child(
            bicons::icon(glyph::Circle)
                .size(px(size * 0.45))
                .text_color(bt.text_faint),
        )
        .into_any_element()
}

fn render_drop_indicator(bt: &BezelTheme) -> AnyElement {
    let glow = vec![BoxShadow {
        color: bt.accent.opacity(0.65),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(6.0),
        spread_radius: px(0.5),
        inset: false,
    }];
    div()
        .w_full()
        .h(px(6.0))
        .my(px(-1.0))
        .flex()
        .items_center()
        .flex_none()
        .child(
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(bt.accent)
                .shadow(glow.clone())
                .flex_none(),
        )
        .child(
            div()
                .flex_1()
                .h(px(2.0))
                .rounded_full()
                .bg(bt.accent)
                .shadow(glow),
        )
        .into_any_element()
}

fn kb_icon_btn(
    id: impl Into<gpui::ElementId>,
    icon_bytes: &'static [u8],
    active: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    div()
        .id(id)
        .size(px(22.0))
        .rounded(px(BezelTheme::control_radius()))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .child(
            bicons::icon(icon_bytes)
                .size(px(12.5))
                .text_color(if active { bt.text } else { bt.text_muted }),
        )
}

// ---------------------------------------------------------------------------
// KanbanView
// ---------------------------------------------------------------------------

pub struct KanbanView {
    pub pane_id: PaneId,
    pub space_id: SpaceId,
    pub space_name: String,
    tasks: Vec<KanbanTask>,
    sync_config: KanbanSyncConfig,
    runtime_linear_key: String,
    runtime_jira_token: String,
    keychain_loaded: bool,
    keychain_linear_ready: bool,
    keychain_jira_ready: bool,
    linear_env_ready: bool,
    jira_env_ready: bool,
    running_panes: HashSet<PaneId>,
    available_backends: Vec<DetectedAgent>,
    selected_backend: AgentBackend,
    backend_user_selected: bool,

    // Linear-grade View, Grouping, Sorting & Faceted Filter State
    view_mode: KanbanViewMode,
    group_by: KanbanGroupBy,
    sort_by: KanbanSortBy,
    sort_desc: bool,
    density: CardDensity,
    filter_query: KanbanFilterQuery,
    search_input: Entity<TextInput>,
    collapsed_columns: HashSet<TaskColumn>,
    collapsed_groups: HashSet<String>,

    // Popovers & Context Menu
    group_popup: Popup<()>,
    sort_popup: Popup<()>,
    assignee_popup: Popup<()>,
    filter_popup: Popup<()>,
    backend_popup: Popup<()>,
    // None anchors the space's view menu rather than an individual task.
    context_menu: ContextMenu<Self, Option<TaskId>>,

    // Keyboard navigation & undo
    focused_task_id: Option<TaskId>,
    focused_column: TaskColumn,
    delete_history: DeleteHistory,

    // Native drag & drop + scroll handles
    active_drag_task: Option<TaskId>,
    drop_target: Option<KanbanDropTarget>,
    board_scroll_handle: ScrollHandle,
    col_scroll_handles: [ScrollHandle; 4],
    list_scroll_handle: ScrollHandle,

    // Quick-create bar & inline per-column quick-add
    new_task_draft: NewTaskDraft,
    new_task_input: Entity<TextInput>,
    inline_add: Option<InlineAddState>,
    inline_add_input: Entity<TextInput>,

    // Always-overlay slide-over drawer (Inspector or Sync Settings)
    active_drawer: ActiveDrawer,
    detail_title_input: Entity<TextInput>,
    detail_desc_input: Entity<TextArea>,
    detail_label_input: Entity<TextInput>,
    detail_subtask_input: Entity<TextInput>,
    detail_assignee_input: Entity<TextInput>,
    suppress_detail_autosave: bool,
    _detail_remote_push_task: Option<Task<()>>,

    // Sync settings inputs (API keys masked)
    linear_key_input: Entity<TextInput>,
    linear_team_input: Entity<TextInput>,
    jira_url_input: Entity<TextInput>,
    jira_email_input: Entity<TextInput>,
    jira_token_input: Entity<TextInput>,
    jira_project_input: Entity<TextInput>,

    // Queued sync worker & banner
    sync_queue: SyncQueue,
    sync_banner: Option<(BannerTone, String)>,
    last_failed_pull: Option<IssueSyncProvider>,
    _sync_worker: Option<Task<()>>,
    _init_task: Option<Task<()>>,
    _keychain_save_task: Option<Task<()>>,
    _keychain_reload_task: Option<Task<()>>,

    pub focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<KanbanViewEvent> for KanbanView {}

impl Focusable for KanbanView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl KanbanView {
    pub fn new(
        pane_id: PaneId,
        space_id: SpaceId,
        space_name: String,
        initial_tasks: Vec<KanbanTask>,
        initial_sync: KanbanSyncConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();

        let search_input = cx.new(|cx| {
            TextInput::new("Search issues…", cx).with_font_size(px(12.0))
        });

        let new_task_input = cx.new(|cx| {
            TextInput::new("Issue title… (Enter to create, Esc to close)", cx)
                .with_font_size(px(12.5))
        });

        let inline_add_input = cx.new(|cx| {
            TextInput::new("New issue title… (Enter to add)", cx).with_font_size(px(12.0))
        });

        let detail_title_input =
            cx.new(|cx| TextInput::new("Issue title…", cx).with_font_size(px(14.0)));
        let detail_desc_input = cx.new(|cx| {
            TextArea::new("Add description, context, or acceptance criteria (Markdown supported)…", cx)
                .with_font_size(px(12.0))
                .submit_mode(SubmitMode::CmdEnter)
                .min_height(px(120.0))
                .max_height(px(260.0))
        });
        let detail_label_input =
            cx.new(|cx| TextInput::new("+ Add label…", cx).with_font_size(px(11.5)));
        let detail_subtask_input =
            cx.new(|cx| TextInput::new("+ Add subtask…", cx).with_font_size(px(11.5)));
        let detail_assignee_input = cx.new(|cx| {
            TextInput::new("Type custom assignee name & Enter…", cx).with_font_size(px(11.5))
        });

        let mut initial_sync = initial_sync;
        let linear_key_init = std::mem::take(&mut initial_sync.linear.api_key);
        let linear_team_init = initial_sync.linear.team_key.clone();
        let jira_url_init = initial_sync.jira.base_url.clone();
        let jira_email_init = initial_sync.jira.email.clone();
        let jira_token_init = std::mem::take(&mut initial_sync.jira.api_token);
        let jira_project_init = initial_sync.jira.project_key.clone();

        let linear_key_input = cx.new(|cx| {
            let mut input = TextInput::new("lin_api_… (stored in Keychain)", cx)
                .with_font_size(px(11.5))
                .masked(true);
            input.set_value(linear_key_init.clone(), cx);
            input
        });
        let linear_team_input = cx.new(|cx| {
            let mut input =
                TextInput::new("Team key (optional, e.g. ENG)", cx).with_font_size(px(11.5));
            input.set_value(linear_team_init, cx);
            input
        });
        let jira_url_input = cx.new(|cx| {
            let mut input = TextInput::new("https://company.atlassian.net", cx)
                .with_font_size(px(11.5));
            input.set_value(jira_url_init, cx);
            input
        });
        let jira_email_input = cx.new(|cx| {
            let mut input = TextInput::new("you@company.com", cx).with_font_size(px(11.5));
            input.set_value(jira_email_init, cx);
            input
        });
        let jira_token_input = cx.new(|cx| {
            let mut input = TextInput::new("Jira API token (stored in Keychain)", cx)
                .with_font_size(px(11.5))
                .masked(true);
            input.set_value(jira_token_init.clone(), cx);
            input
        });
        let jira_project_input = cx.new(|cx| {
            let mut input =
                TextInput::new("Project key (optional, e.g. CORE)", cx).with_font_size(px(11.5));
            input.set_value(jira_project_init, cx);
            input
        });

        let linear_env_ready = std::env::var("LINEAR_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        let jira_env_ready = std::env::var("JIRA_API_TOKEN")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());

        let default_backends: Vec<DetectedAgent> = AgentBackend::ENABLED
            .iter()
            .copied()
            .map(|backend| DetectedAgent {
                backend,
                binary_path: None,
            })
            .collect();

        // Keychain keyed by space_id with automatic read fallback from legacy space_name key
        let linear_account_primary =
            keychain_account_key_for_space(space_id, IssueSyncProvider::Linear);
        let linear_account_legacy = keychain_account_key(&space_name, IssueSyncProvider::Linear);
        let jira_account_primary =
            keychain_account_key_for_space(space_id, IssueSyncProvider::Jira);
        let jira_account_legacy = keychain_account_key(&space_name, IssueSyncProvider::Jira);
        let need_linear_kc = linear_key_init.trim().is_empty();
        let need_jira_kc = jira_token_init.trim().is_empty();

        let init_task = cx.spawn(async move |this, cx| {
            let (detected, kc_linear, kc_jira) = cx
                .background_executor()
                .spawn(async move {
                    let detected = detect_available_backends();
                    let kc_linear = if need_linear_kc {
                        keychain_get_secret(&linear_account_primary)
                            .or_else(|| keychain_get_secret(&linear_account_legacy))
                    } else {
                        None
                    };
                    let kc_jira = if need_jira_kc {
                        keychain_get_secret(&jira_account_primary)
                            .or_else(|| keychain_get_secret(&jira_account_legacy))
                    } else {
                        None
                    };
                    (detected, kc_linear, kc_jira)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if !view.backend_user_selected
                    && let Some(first_installed) = detected.iter().find(|d| d.is_installed())
                {
                    view.selected_backend = first_installed.backend;
                }
                view.available_backends = detected;

                if let Some(secret) = kc_linear
                    && view.linear_key_input.read(cx).value().trim().is_empty()
                {
                    view.runtime_linear_key = secret.clone();
                    view.keychain_linear_ready = true;
                    view.linear_key_input
                        .update(cx, |input, cx| input.set_value(secret, cx));
                }
                if let Some(secret) = kc_jira
                    && view.jira_token_input.read(cx).value().trim().is_empty()
                {
                    view.runtime_jira_token = secret.clone();
                    view.keychain_jira_ready = true;
                    view.jira_token_input
                        .update(cx, |input, cx| input.set_value(secret, cx));
                }
                view.keychain_loaded = true;
                cx.notify();
            });
        });

        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(KanbanViewEvent::Focused(this.pane_id));
        });

        let search_sub = cx.subscribe_in(&search_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Changed => {
                    this.filter_query.search = this.search_input.read(cx).value().to_string();
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if !this.search_input.read(cx).value().is_empty() {
                        this.search_input.update(cx, |input, cx| input.clear(cx));
                        this.filter_query.search.clear();
                    } else {
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            }
        });

        let new_task_sub =
            cx.subscribe_in(&new_task_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.create_task_from_draft(window, cx),
                    TextInputEvent::Cancel => {
                        this.new_task_draft.open = false;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            });

        let inline_add_sub =
            cx.subscribe_in(&inline_add_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.submit_inline_add(window, cx),
                    TextInputEvent::Cancel => {
                        this.inline_add = None;
                        this.inline_add_input.update(cx, |input, cx| input.clear(cx));
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            });

        // Auto-save Title on every change + flush remote push on submit/blur
        let detail_title_sub =
            cx.subscribe_in(&detail_title_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Changed => this.autosave_detail_text(cx),
                    TextInputEvent::Submit => {
                        this.autosave_detail_text(cx);
                        this.flush_detail_remote_text_push(cx);
                    }
                    TextInputEvent::Cancel => this.close_drawer(window, cx),
                    _ => {}
                }
            });

        let detail_title_focus = detail_title_input.read(cx).focus_handle(cx);
        let detail_title_blur_sub = cx.on_blur(&detail_title_focus, window, |this, _, cx| {
            this.flush_detail_remote_text_push(cx);
        });

        // Auto-save Description on every change + flush remote push on submit/blur
        let detail_desc_sub =
            cx.subscribe_in(&detail_desc_input, window, |this, _, event, window, cx| {
                match event {
                    TextAreaEvent::Changed => this.autosave_detail_text(cx),
                    TextAreaEvent::Submit => {
                        this.autosave_detail_text(cx);
                        this.flush_detail_remote_text_push(cx);
                    }
                    TextAreaEvent::Cancel => this.close_drawer(window, cx),
                    _ => {}
                }
            });

        let detail_desc_focus = detail_desc_input.read(cx).focus_handle(cx);
        let detail_desc_blur_sub = cx.on_blur(&detail_desc_focus, window, |this, _, cx| {
            this.flush_detail_remote_text_push(cx);
        });

        let detail_label_sub =
            cx.subscribe_in(&detail_label_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.add_label_from_input(cx),
                    TextInputEvent::Cancel => this.close_drawer(window, cx),
                    _ => {}
                }
            });

        let detail_subtask_sub =
            cx.subscribe_in(&detail_subtask_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.add_subtask_from_input(cx),
                    TextInputEvent::Cancel => this.close_drawer(window, cx),
                    _ => {}
                }
            });

        let detail_assignee_sub = cx.subscribe_in(
            &detail_assignee_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => {
                    let custom = this.detail_assignee_input.read(cx).value().trim().to_string();
                    this.detail_assignee_input
                        .update(cx, |input, cx| input.clear(cx));
                    if let ActiveDrawer::TaskDetail(detail) = &self_detail_snapshot(&this.active_drawer)
                    {
                        let tid = detail.task_id;
                        if custom.is_empty() {
                            this.set_task_assignee(tid, None, None, None, cx);
                        } else {
                            let (aid, email) = this.find_member_id_by_name(&custom);
                            this.set_task_assignee(tid, Some(custom), aid, email, cx);
                        }
                    }
                    if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer {
                        state.assignee_picker_open = false;
                    }
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer {
                        state.assignee_picker_open = false;
                        cx.notify();
                    } else {
                        this.close_drawer(window, cx);
                    }
                }
                _ => {}
            },
        );

        let mut subscriptions = vec![
            focus_in_sub,
            search_sub,
            new_task_sub,
            inline_add_sub,
            detail_title_sub,
            detail_title_blur_sub,
            detail_desc_sub,
            detail_desc_blur_sub,
            detail_label_sub,
            detail_subtask_sub,
            detail_assignee_sub,
        ];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        // Pressing Enter in Linear inputs saves & pulls Linear; Jira inputs saves & pulls Jira
        for (sync_input, provider) in [
            (&linear_key_input, IssueSyncProvider::Linear),
            (&linear_team_input, IssueSyncProvider::Linear),
            (&jira_url_input, IssueSyncProvider::Jira),
            (&jira_email_input, IssueSyncProvider::Jira),
            (&jira_token_input, IssueSyncProvider::Jira),
            (&jira_project_input, IssueSyncProvider::Jira),
        ] {
            let sub = cx.subscribe_in(sync_input, window, move |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.pull_from_provider(provider, cx),
                    TextInputEvent::Cancel => this.close_drawer(window, cx),
                    _ => {}
                }
            });
            subscriptions.push(sub);
        }

        let defaults =
            saved_view(&cx.global::<AppThemeState>().settings, space_id).unwrap_or_default();
        let initial_focused = initial_tasks
            .iter()
            .find(|t| t.column == TaskColumn::Todo)
            .or_else(|| initial_tasks.first())
            .map(|t| (t.column, t.id));

        Self {
            pane_id,
            space_id,
            space_name,
            tasks: initial_tasks,
            sync_config: initial_sync,
            runtime_linear_key: linear_key_init,
            runtime_jira_token: jira_token_init,
            keychain_loaded: false,
            keychain_linear_ready: false,
            keychain_jira_ready: false,
            linear_env_ready,
            jira_env_ready,
            running_panes: HashSet::new(),
            available_backends: default_backends,
            selected_backend: AgentBackend::Emu,
            backend_user_selected: false,
            view_mode: defaults.view_mode,
            group_by: defaults.group_by,
            sort_by: defaults.sort_by,
            sort_desc: defaults.sort_desc,
            density: CardDensity::from_compact(defaults.compact),
            filter_query: KanbanFilterQuery::default(),
            search_input,
            collapsed_columns: HashSet::new(),
            collapsed_groups: HashSet::new(),
            group_popup: Popup::default(),
            sort_popup: Popup::default(),
            assignee_popup: Popup::default(),
            filter_popup: Popup::default(),
            backend_popup: Popup::default(),
            context_menu: ContextMenu::default(),
            focused_task_id: initial_focused.map(|(_, id)| id),
            focused_column: initial_focused
                .map(|(col, _)| col)
                .unwrap_or(TaskColumn::Todo),
            delete_history: DeleteHistory::default(),
            active_drag_task: None,
            drop_target: None,
            board_scroll_handle: ScrollHandle::new(),
            col_scroll_handles: [
                ScrollHandle::new(),
                ScrollHandle::new(),
                ScrollHandle::new(),
                ScrollHandle::new(),
            ],
            list_scroll_handle: ScrollHandle::new(),
            new_task_draft: NewTaskDraft::default(),
            new_task_input,
            inline_add: None,
            inline_add_input,
            active_drawer: ActiveDrawer::None,
            detail_title_input,
            detail_desc_input,
            detail_label_input,
            detail_subtask_input,
            detail_assignee_input,
            suppress_detail_autosave: false,
            _detail_remote_push_task: None,
            linear_key_input,
            linear_team_input,
            jira_url_input,
            jira_email_input,
            jira_token_input,
            jira_project_input,
            sync_queue: SyncQueue::default(),
            sync_banner: None,
            last_failed_pull: None,
            _sync_worker: None,
            _init_task: Some(init_task),
            _keychain_save_task: None,
            _keychain_reload_task: None,
            focus_handle,
            _subscriptions: subscriptions,
        }
    }

    pub fn display_title(&self) -> SharedString {
        SharedString::from(format!("tasks · {}", self.space_name))
    }

    /// Opens the quick-create input if closed and focuses it so keyboard/palette entry works reliably.
    pub fn focus_new_task_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_task_draft.open {
            self.new_task_input
                .update(cx, |input, cx| input.focus(window, cx));
        } else if self.inline_add.is_some() {
            self.inline_add_input
                .update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.open_new_task_bar(window, cx);
        }
        cx.notify();
    }

    pub fn set_running_panes(&mut self, running: HashSet<PaneId>, cx: &mut Context<Self>) {
        if self.running_panes != running {
            self.running_panes = running;
            cx.notify();
        }
    }

    pub fn set_pane_running(&mut self, pane_id: PaneId, running: bool, cx: &mut Context<Self>) {
        let changed = if running {
            self.running_panes.insert(pane_id)
        } else {
            self.running_panes.remove(&pane_id)
        };
        if changed {
            cx.notify();
        }
    }

    /// Triggers a remote column push for an externally-advanced task (e.g., InProgress -> Review
    /// when a linked Coding Agent finishes).
    pub fn push_task_column_remote(
        &mut self,
        task_id: TaskId,
        target_col: TaskColumn,
        cx: &mut Context<Self>,
    ) {
        if let Some(snapshot) = self.tasks.iter().find(|t| t.id == task_id).cloned() {
            self.enqueue_remote_column_push(&snapshot, target_col, cx);
        }
    }

    /// Displays a visible warning notice banner on this Kanban board.
    pub fn show_warning_banner(&mut self, message: String, cx: &mut Context<Self>) {
        self.sync_banner = Some((BannerTone::Warning, message));
        cx.notify();
    }

    fn reload_keychain_secrets(&mut self, cx: &mut Context<Self>) {
        let linear_primary =
            keychain_account_key_for_space(self.space_id, IssueSyncProvider::Linear);
        let linear_legacy = keychain_account_key(&self.space_name, IssueSyncProvider::Linear);
        let jira_primary = keychain_account_key_for_space(self.space_id, IssueSyncProvider::Jira);
        let jira_legacy = keychain_account_key(&self.space_name, IssueSyncProvider::Jira);

        self._keychain_reload_task = Some(cx.spawn(async move |this, cx| {
            let (kc_linear, kc_jira) = cx
                .background_executor()
                .spawn(async move {
                    let kc_linear = keychain_get_secret(&linear_primary)
                        .or_else(|| keychain_get_secret(&linear_legacy));
                    let kc_jira = keychain_get_secret(&jira_primary)
                        .or_else(|| keychain_get_secret(&jira_legacy));
                    (kc_linear, kc_jira)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match kc_linear {
                    Some(secret) => {
                        let changed = view.runtime_linear_key != secret;
                        view.runtime_linear_key = secret.clone();
                        view.keychain_linear_ready = true;
                        if changed {
                            view.linear_key_input
                                .update(cx, |input, cx| input.set_value(secret, cx));
                        }
                    }
                    None if view.keychain_linear_ready => {
                        view.runtime_linear_key.clear();
                        view.keychain_linear_ready = false;
                        view.linear_key_input
                            .update(cx, |input, cx| input.clear(cx));
                    }
                    None => {}
                }
                match kc_jira {
                    Some(secret) => {
                        let changed = view.runtime_jira_token != secret;
                        view.runtime_jira_token = secret.clone();
                        view.keychain_jira_ready = true;
                        if changed {
                            view.jira_token_input
                                .update(cx, |input, cx| input.set_value(secret, cx));
                        }
                    }
                    None if view.keychain_jira_ready => {
                        view.runtime_jira_token.clear();
                        view.keychain_jira_ready = false;
                        view.jira_token_input
                            .update(cx, |input, cx| input.clear(cx));
                    }
                    None => {}
                }
                view.keychain_loaded = true;
                cx.notify();
            });
        }));
    }

    /// Syncs persisted `KanbanSyncConfig` updates from sibling Kanban views in the same Space
    /// and refreshes Keychain secrets asynchronously so newly saved API keys are picked up.
    pub fn sync_config(&mut self, config: KanbanSyncConfig, cx: &mut Context<Self>) {
        let sanitized = sanitize_persisted_sync_config(&config);
        self.reload_keychain_secrets(cx);
        if self.sync_config == sanitized {
            return;
        }
        let team_changed = self.sync_config.linear.team_key != sanitized.linear.team_key;
        let jira_url_changed = self.sync_config.jira.base_url != sanitized.jira.base_url;
        let jira_email_changed = self.sync_config.jira.email != sanitized.jira.email;
        let jira_proj_changed = self.sync_config.jira.project_key != sanitized.jira.project_key;
        self.sync_config = sanitized.clone();

        if team_changed {
            self.linear_team_input
                .update(cx, |i, cx| i.set_value(sanitized.linear.team_key.clone(), cx));
        }
        if jira_url_changed {
            self.jira_url_input
                .update(cx, |i, cx| i.set_value(sanitized.jira.base_url.clone(), cx));
        }
        if jira_email_changed {
            self.jira_email_input
                .update(cx, |i, cx| i.set_value(sanitized.jira.email.clone(), cx));
        }
        if jira_proj_changed {
            self.jira_project_input
                .update(cx, |i, cx| i.set_value(sanitized.jira.project_key.clone(), cx));
        }
        cx.notify();
    }

    pub fn sync_tasks(&mut self, tasks: Vec<KanbanTask>, cx: &mut Context<Self>) {
        self.delete_history.reconcile(&tasks);
        self.tasks = tasks;
        let mut updated_text: Option<(String, String)> = None;
        if let ActiveDrawer::TaskDetail(detail) = &self.active_drawer {
            if let Some(task) = self.tasks.iter().find(|t| t.id == detail.task_id) {
                if !detail.pending_remote_text_push {
                    updated_text = Some((task.title.clone(), task.description.clone()));
                }
            } else {
                self.active_drawer = ActiveDrawer::None;
            }
        }
        if let Some(fid) = self.focused_task_id
            && !self.tasks.iter().any(|t| t.id == fid)
        {
            self.focused_task_id = None;
        }
        if let Some((title, description)) = updated_text {
            self.suppress_detail_autosave = true;
            if self.detail_title_input.read(cx).value().trim() != title.trim() {
                self.detail_title_input
                    .update(cx, |input, cx| input.set_value(title, cx));
            }
            if self.detail_desc_input.read(cx).value().trim_end() != description.trim_end() {
                self.detail_desc_input
                    .update(cx, |area, cx| area.set_value_clean(description, cx));
            }
            self.suppress_detail_autosave = false;
        }
        cx.notify();
    }

    fn emit_tasks_changed(&self, cx: &mut Context<Self>) {
        cx.emit(KanbanViewEvent::TasksChanged(self.tasks.clone()));
    }

    fn close_all_popovers(&mut self, cx: &mut Context<Self>) {
        if self.group_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.group_popup);
        }
        if self.sort_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.sort_popup);
        }
        if self.assignee_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.assignee_popup);
        }
        if self.filter_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.filter_popup);
        }
        if self.backend_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.backend_popup);
        }
        ContextMenu::close(self, |v| &mut v.context_menu, cx);
    }

    fn any_popover_open(&self) -> bool {
        self.context_menu.is_open()
            || self.group_popup.is_open()
            || self.sort_popup.is_open()
            || self.assignee_popup.is_open()
            || self.filter_popup.is_open()
            || self.backend_popup.is_open()
    }

    fn any_input_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        if self.search_input.read(cx).focus_handle(cx).is_focused(window) {
            return true;
        }
        if self.new_task_draft.open
            && self
                .new_task_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return true;
        }
        if self.inline_add.is_some()
            && self
                .inline_add_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return true;
        }
        match self.active_drawer {
            ActiveDrawer::TaskDetail(_) => {
                self.detail_title_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    || self
                        .detail_desc_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .detail_label_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .detail_subtask_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .detail_assignee_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
            }
            ActiveDrawer::SyncSettings => {
                self.linear_key_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                    || self
                        .linear_team_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .jira_url_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .jira_email_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .jira_token_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                    || self
                        .jira_project_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
            }
            ActiveDrawer::None => false,
        }
    }

    fn open_new_task_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inline_add = None;
        self.new_task_draft.open = true;
        self.new_task_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn open_inline_add(
        &mut self,
        col: TaskColumn,
        at_bottom: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.collapsed_columns.remove(&col);
        self.focused_column = col;
        self.new_task_draft.open = false;
        self.inline_add = Some(InlineAddState { col, at_bottom });
        self.inline_add_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn submit_inline_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(InlineAddState { col, at_bottom }) = self.inline_add else {
            return;
        };
        let title = self.inline_add_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let mut task = KanbanTask::new(title, "");
        task.column = col;
        task.priority = TaskPriority::Medium;
        task.touch();
        let new_id = task.id;
        if at_bottom {
            self.tasks.push(task);
        } else {
            self.tasks.insert(0, task);
        }
        self.focused_column = col;
        self.focused_task_id = Some(new_id);
        self.inline_add_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        self.emit_tasks_changed(cx);
        cx.notify();
    }

    fn create_task_from_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.new_task_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        self.new_task_input.update(cx, |input, cx| input.clear(cx));
        let mut task = KanbanTask::new(title, "");
        task.priority = self.new_task_draft.priority;
        task.column = self.new_task_draft.column;
        task.touch();
        let new_id = task.id;
        let col = task.column;
        self.collapsed_columns.remove(&col);
        self.tasks.insert(0, task);
        self.focused_column = col;
        self.focused_task_id = Some(new_id);
        self.new_task_draft.open = false;
        window.focus(&self.focus_handle, cx);
        self.emit_tasks_changed(cx);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Drag & Drop
    // -----------------------------------------------------------------------

    fn clear_drag_state(&mut self, cx: &mut Context<Self>) {
        let had = self.active_drag_task.take().is_some() || self.drop_target.take().is_some();
        if had {
            cx.notify();
        }
    }

    fn handle_mouse_up_cleanup(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_drag_state(cx);
    }

    fn update_drag_target(
        &mut self,
        drag_task_id: TaskId,
        target: Option<KanbanDropTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.active_drag_task != Some(drag_task_id) || self.drop_target != target {
            self.active_drag_task = Some(drag_task_id);
            self.drop_target = target;
            cx.notify();
        }
    }

    fn finish_status_card_drop(
        &mut self,
        task_id: TaskId,
        target_col: TaskColumn,
        placement: DropPlacement,
        cx: &mut Context<Self>,
    ) {
        self.active_drag_task = None;
        self.drop_target = None;
        let today = today_utc_ymd();

        let result = apply_card_drop(
            &mut self.tasks,
            task_id,
            target_col,
            placement,
            &mut self.sort_by,
            self.sort_desc,
            &today,
        );

        let Some((old_col, new_col, switched_to_manual)) = result else {
            cx.notify();
            return;
        };

        if !self.collapsed_columns.contains(&new_col) {
            self.focused_task_id = Some(task_id);
            self.focused_column = new_col;
        }
        if switched_to_manual {
            self.sync_banner = Some((
                BannerTone::Info,
                "Switched sort order to Manual to preserve your custom card order.".to_string(),
            ));
        }

        self.emit_tasks_changed(cx);

        if old_col != new_col
            && let Some(snapshot) = self.tasks.iter().find(|t| t.id == task_id).cloned()
        {
            self.enqueue_remote_column_push(&snapshot, new_col, cx);
        }
        cx.notify();
    }

    fn finish_dynamic_group_drop(
        &mut self,
        task_id: TaskId,
        group_key: &str,
        group_label: &str,
        cx: &mut Context<Self>,
    ) {
        self.active_drag_task = None;
        self.drop_target = None;
        match self.group_by {
            KanbanGroupBy::Assignee => {
                if group_key == "unassigned" {
                    self.set_task_assignee(task_id, None, None, None, cx);
                } else {
                    let (aid, email) = self.find_member_id_by_name(group_label);
                    self.set_task_assignee(task_id, Some(group_label.to_string()), aid, email, cx);
                }
            }
            KanbanGroupBy::Priority => {
                if let Some(prio) = parse_priority_from_group_key(group_key) {
                    self.set_task_priority(task_id, prio, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn find_member_id_by_name(&self, name: &str) -> (Option<String>, Option<String>) {
        let needle = name.trim();
        if needle.is_empty() {
            return (None, None);
        }
        if let Some(v) = active_viewer(&self.sync_config)
            && (v.name.trim().eq_ignore_ascii_case(needle)
                || v.display_name.trim().eq_ignore_ascii_case(needle))
        {
            let id = (!v.id.trim().is_empty()).then(|| v.id.clone());
            if id.is_some() || v.email.is_some() {
                return (id, v.email.clone());
            }
        }
        if let Some(m) = self.sync_config.known_members.iter().find(|m| {
            m.name.trim().eq_ignore_ascii_case(needle)
                || m.display_name.trim().eq_ignore_ascii_case(needle)
        }) {
            let id = (!m.id.trim().is_empty()).then(|| m.id.clone());
            return (id, m.email.clone());
        }
        for task in &self.tasks {
            if let Some(ext) = &task.external
                && ext
                    .assignee
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|a| a.eq_ignore_ascii_case(needle))
            {
                let id = ext
                    .assignee_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if id.is_some() {
                    return (id, ext.assignee_email.clone());
                }
            }
        }
        (None, None)
    }

    // -----------------------------------------------------------------------
    // Drawer & Auto-Save Inspector Logic
    // -----------------------------------------------------------------------

    fn open_sync_settings_drawer(&mut self, cx: &mut Context<Self>) {
        self.flush_detail_remote_text_push(cx);
        self.active_drawer = ActiveDrawer::SyncSettings;
        cx.notify();
    }

    fn close_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_drawer != ActiveDrawer::None {
            self.flush_detail_remote_text_push(cx);
            self.active_drawer = ActiveDrawer::None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn dismiss_active_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.has_active_drag() || self.active_drag_task.is_some() || self.drop_target.is_some() {
            cx.stop_active_drag(window);
            self.active_drag_task = None;
            self.drop_target = None;
            cx.notify();
            return;
        }
        if self.any_popover_open() {
            self.close_all_popovers(cx);
            window.focus(&self.focus_handle, cx);
            return;
        }
        if let ActiveDrawer::TaskDetail(state) = &mut self.active_drawer
            && state.assignee_picker_open
        {
            state.assignee_picker_open = false;
            cx.notify();
            return;
        }
        if self.active_drawer != ActiveDrawer::None {
            self.close_drawer(window, cx);
            return;
        }
        if self.inline_add.is_some() {
            self.inline_add = None;
            self.inline_add_input.update(cx, |input, cx| input.clear(cx));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if self.new_task_draft.open {
            self.new_task_draft.open = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if !self.filter_query.search.is_empty() {
            self.search_input.update(cx, |i, cx| i.clear(cx));
            self.filter_query.search.clear();
            cx.notify();
        }
    }

    pub(crate) fn open_task_detail(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        // Flush any pending edits on the previous card before switching
        self.flush_detail_remote_text_push(cx);

        let Some(task) = self.tasks.iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        self.focused_task_id = Some(task_id);
        self.focused_column = task.column;
        self.suppress_detail_autosave = true;
        self.detail_title_input
            .update(cx, |input, cx| input.set_value(task.title.clone(), cx));
        self.detail_desc_input
            .update(cx, |area, cx| area.set_value_clean(task.description.clone(), cx));
        self.detail_label_input.update(cx, |input, cx| input.clear(cx));
        self.detail_subtask_input.update(cx, |input, cx| input.clear(cx));
        self.detail_assignee_input.update(cx, |input, cx| input.clear(cx));
        self.suppress_detail_autosave = false;

        let default_tab = if task.external.is_some() && !task.description.trim().is_empty() {
            DescriptionTab::Preview
        } else {
            DescriptionTab::Edit
        };

        self.active_drawer = ActiveDrawer::TaskDetail(TaskDetailState {
            task_id,
            confirming_delete: false,
            desc_tab: default_tab,
            assignee_picker_open: false,
            pending_remote_text_push: false,
        });
        cx.notify();
    }

    /// Immediately commits Title & Description edits to the local task (zero data loss!)
    /// and schedules a debounced Linear `issueUpdate` push if the card is synced with Linear.
    fn autosave_detail_text(&mut self, cx: &mut Context<Self>) {
        if self.suppress_detail_autosave {
            return;
        }
        let target_id = match &self.active_drawer {
            ActiveDrawer::TaskDetail(detail) => detail.task_id,
            _ => return,
        };
        let raw_title = self.detail_title_input.read(cx).value().trim().to_string();
        let raw_desc = self.detail_desc_input.read(cx).value().trim_end().to_string();

        let mut changed = false;
        let mut is_linear = false;
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == target_id) {
            if !raw_title.is_empty() && task.title != raw_title {
                task.title = raw_title;
                changed = true;
            }
            if task.description != raw_desc {
                task.description = raw_desc;
                changed = true;
            }
            if changed {
                task.touch();
                is_linear = task
                    .external
                    .as_ref()
                    .is_some_and(|e| e.provider == IssueSyncProvider::Linear);
            }
        }

        if changed {
            self.emit_tasks_changed(cx);
            if is_linear {
                if let ActiveDrawer::TaskDetail(detail) = &mut self.active_drawer {
                    detail.pending_remote_text_push = true;
                }
                self._detail_remote_push_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(750))
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        view.flush_detail_remote_text_push(cx);
                    });
                }));
            }
            cx.notify();
        }
    }

    fn flush_detail_remote_text_push(&mut self, cx: &mut Context<Self>) {
        self._detail_remote_push_task = None;
        let target_id = match &mut self.active_drawer {
            ActiveDrawer::TaskDetail(detail) if detail.pending_remote_text_push => {
                detail.pending_remote_text_push = false;
                detail.task_id
            }
            _ => return,
        };
        let Some(task) = self.tasks.iter().find(|t| t.id == target_id).cloned() else {
            return;
        };
        if let Some(ext) = &task.external
            && ext.provider == IssueSyncProvider::Linear
        {
            self.sync_queue.enqueue_linear_update(
                task.id,
                ext.external_id.clone(),
                ext.key.clone(),
                Some(task.title.clone()),
                Some(task.description.clone()),
                None,
                None,
            );
            self.pump_sync_queue(cx);
        }
    }

    fn set_task_assignee(
        &mut self,
        task_id: TaskId,
        assignee_name: Option<String>,
        assignee_id: Option<String>,
        assignee_email: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut linear_push: Option<(String, String, Option<String>)> = None;
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) {
            let clean_name = assignee_name
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(ext) = &mut task.external {
                task.assignee = None;
                ext.assignee = clean_name.clone();
                ext.assignee_id = assignee_id.clone();
                ext.assignee_email = assignee_email;
                if ext.provider == IssueSyncProvider::Linear {
                    // Push either explicit Linear user ID or null when unassigning
                    if clean_name.is_none() || assignee_id.is_some() {
                        linear_push = Some((
                            ext.external_id.clone(),
                            ext.key.clone(),
                            if clean_name.is_none() {
                                None
                            } else {
                                assignee_id
                            },
                        ));
                    }
                }
            } else {
                task.assignee = clean_name;
            }
            task.touch();
            self.emit_tasks_changed(cx);
        }
        if let Some((ext_id, key, aid)) = linear_push {
            self.sync_queue.enqueue_linear_update(
                task_id,
                ext_id,
                key,
                None,
                None,
                None,
                Some(aid),
            );
            self.pump_sync_queue(cx);
        }
        cx.notify();
    }

    fn add_label_to_task(&mut self, task_id: TaskId, raw_label: &str, cx: &mut Context<Self>) {
        let trimmed = raw_label.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) else {
            return;
        };
        let exists = task
            .all_labels()
            .iter()
            .any(|l| l.eq_ignore_ascii_case(trimmed));
        if exists {
            return;
        }
        task.labels.push(trimmed.to_string());
        task.touch();
        self.emit_tasks_changed(cx);
        cx.notify();
    }

    fn add_label_from_input(&mut self, cx: &mut Context<Self>) {
        let ActiveDrawer::TaskDetail(detail) = &self.active_drawer else {
            return;
        };
        let task_id = detail.task_id;
        let raw = self.detail_label_input.read(cx).value().to_string();
        self.detail_label_input.update(cx, |input, cx| input.clear(cx));
        self.add_label_to_task(task_id, &raw, cx);
    }

    fn remove_local_label(&mut self, task_id: TaskId, label: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) else {
            return;
        };
        let prev = task.labels.len();
        task.labels.retain(|l| !l.eq_ignore_ascii_case(label));
        if task.labels.len() != prev {
            task.touch();
            self.emit_tasks_changed(cx);
            cx.notify();
        }
    }

    fn add_subtask_from_input(&mut self, cx: &mut Context<Self>) {
        let ActiveDrawer::TaskDetail(detail) = &self.active_drawer else {
            return;
        };
        let task_id = detail.task_id;
        let title = self.detail_subtask_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        self.detail_subtask_input
            .update(cx, |input, cx| input.clear(cx));
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) {
            task.subtasks.push(KanbanSubtask::new(title));
            task.touch();
            self.emit_tasks_changed(cx);
            cx.notify();
        }
    }

    fn toggle_subtask(&mut self, task_id: TaskId, subtask_id: TaskId, cx: &mut Context<Self>) {
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id)
            && let Some(sub) = task.subtasks.iter_mut().find(|s| s.id == subtask_id)
        {
            sub.done = !sub.done;
            task.touch();
            self.emit_tasks_changed(cx);
            cx.notify();
        }
    }

    fn remove_subtask(&mut self, task_id: TaskId, subtask_id: TaskId, cx: &mut Context<Self>) {
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) {
            let prev = task.subtasks.len();
            task.subtasks.retain(|s| s.id != subtask_id);
            if task.subtasks.len() != prev {
                task.touch();
                self.emit_tasks_changed(cx);
                cx.notify();
            }
        }
    }

    fn copy_text_with_banner(&mut self, text: String, banner: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.sync_banner = Some((BannerTone::Success, banner));
        cx.notify();
    }

    fn copy_task_prompt(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|t| t.id == task_id) else {
            return;
        };
        let prompt = task.agent_prompt();
        self.copy_text_with_banner(
            prompt,
            "Copied formatted agent prompt to clipboard.".to_string(),
            cx,
        );
    }

    fn copy_task_key_or_title(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|t| t.id == task_id) else {
            return;
        };
        let (copied, banner) = if let Some(ext) = &task.external
            && !ext.key.trim().is_empty()
        {
            (
                format!("{}: {}", ext.key.trim(), task.title.trim()),
                format!("Copied {} to clipboard.", ext.key.trim()),
            )
        } else {
            (
                task.title.trim().to_string(),
                "Copied issue title to clipboard.".to_string(),
            )
        };
        self.copy_text_with_banner(copied, banner, cx);
    }

    // -----------------------------------------------------------------------
    // Sync Config, Keychain & Bidirectional Worker
    // -----------------------------------------------------------------------

    fn effective_sync_config(&self) -> KanbanSyncConfig {
        let mut cfg = self.sync_config.clone();
        cfg.linear.api_key = self.runtime_linear_key.clone();
        cfg.jira.api_token = self.runtime_jira_token.clone();
        cfg
    }

    fn persisted_sync_config(&self) -> KanbanSyncConfig {
        sanitize_persisted_sync_config(&self.sync_config)
    }

    fn is_linear_configured(&self) -> bool {
        !self.runtime_linear_key.trim().is_empty() || self.linear_env_ready
    }

    fn is_jira_configured(&self) -> bool {
        self.effective_sync_config().jira.is_configured()
    }

    fn trigger_one_click_sync(&mut self, cx: &mut Context<Self>) {
        let lin = self.is_linear_configured();
        let jira = self.is_jira_configured();
        if !lin && !jira {
            self.open_sync_settings_drawer(cx);
            return;
        }
        if lin {
            self.pull_from_provider(IssueSyncProvider::Linear, cx);
        }
        if jira {
            self.pull_from_provider(IssueSyncProvider::Jira, cx);
        }
    }

    fn save_sync_config_from_inputs(
        &mut self,
        show_banner: bool,
        cx: &mut Context<Self>,
    ) -> KanbanSyncConfig {
        let linear_key = self.linear_key_input.read(cx).value().trim().to_string();
        let linear_team = self.linear_team_input.read(cx).value().trim().to_string();
        let jira_url = self.jira_url_input.read(cx).value().trim().to_string();
        let jira_email = self.jira_email_input.read(cx).value().trim().to_string();
        let jira_token = self.jira_token_input.read(cx).value().trim().to_string();
        let jira_project = self.jira_project_input.read(cx).value().trim().to_string();

        self.runtime_linear_key = linear_key.clone();
        self.runtime_jira_token = jira_token.clone();
        self.sync_config.linear.team_key = linear_team;
        self.sync_config.jira.base_url = jira_url;
        self.sync_config.jira.email = jira_email;
        self.sync_config.jira.project_key = jira_project;

        if linear_key.is_empty() {
            self.keychain_linear_ready = false;
        }
        if jira_token.is_empty() {
            self.keychain_jira_ready = false;
        }

        let effective = self.effective_sync_config();
        let can_delete_keychain = self.keychain_loaded;
        let linear_primary =
            keychain_account_key_for_space(self.space_id, IssueSyncProvider::Linear);
        let linear_legacy = keychain_account_key(&self.space_name, IssueSyncProvider::Linear);
        let jira_primary = keychain_account_key_for_space(self.space_id, IssueSyncProvider::Jira);
        let jira_legacy = keychain_account_key(&self.space_name, IssueSyncProvider::Jira);

        self._keychain_save_task = Some(cx.spawn(async move |this, cx| {
            let (linear_outcome, jira_outcome) = cx
                .background_executor()
                .spawn(async move {
                    let linear_outcome = if !linear_key.is_empty() {
                        match keychain_set_secret(&linear_primary, &linear_key) {
                            Ok(()) => KeychainWriteOutcome::Saved,
                            Err(err) => KeychainWriteOutcome::SaveFailed(err.to_string()),
                        }
                    } else if can_delete_keychain {
                        let _ = keychain_delete_secret(&linear_legacy);
                        match keychain_delete_secret(&linear_primary) {
                            Ok(()) => KeychainWriteOutcome::Deleted,
                            Err(err) => KeychainWriteOutcome::DeleteFailed(err.to_string()),
                        }
                    } else {
                        KeychainWriteOutcome::Skipped
                    };

                    let jira_outcome = if !jira_token.is_empty() {
                        match keychain_set_secret(&jira_primary, &jira_token) {
                            Ok(()) => KeychainWriteOutcome::Saved,
                            Err(err) => KeychainWriteOutcome::SaveFailed(err.to_string()),
                        }
                    } else if can_delete_keychain {
                        let _ = keychain_delete_secret(&jira_legacy);
                        match keychain_delete_secret(&jira_primary) {
                            Ok(()) => KeychainWriteOutcome::Deleted,
                            Err(err) => KeychainWriteOutcome::DeleteFailed(err.to_string()),
                        }
                    } else {
                        KeychainWriteOutcome::Skipped
                    };

                    (linear_outcome, jira_outcome)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match &linear_outcome {
                    KeychainWriteOutcome::Saved if !view.runtime_linear_key.is_empty() => {
                        view.keychain_linear_ready = true;
                    }
                    KeychainWriteOutcome::Deleted | KeychainWriteOutcome::SaveFailed(_) => {
                        view.keychain_linear_ready = false;
                    }
                    _ => {}
                }
                match &jira_outcome {
                    KeychainWriteOutcome::Saved if !view.runtime_jira_token.is_empty() => {
                        view.keychain_jira_ready = true;
                    }
                    KeychainWriteOutcome::Deleted | KeychainWriteOutcome::SaveFailed(_) => {
                        view.keychain_jira_ready = false;
                    }
                    _ => {}
                }

                let persisted = view.persisted_sync_config();
                view.sync_config = persisted.clone();
                cx.emit(KanbanViewEvent::SyncConfigChanged(Box::new(persisted)));

                let mut save_errors = Vec::new();
                let mut delete_errors = Vec::new();
                for outcome in [&linear_outcome, &jira_outcome] {
                    match outcome {
                        KeychainWriteOutcome::SaveFailed(err) => save_errors.push(err.as_str()),
                        KeychainWriteOutcome::DeleteFailed(err) => {
                            delete_errors.push(err.as_str())
                        }
                        _ => {}
                    }
                }

                if !save_errors.is_empty() {
                    if show_banner || !matches!(view.sync_banner, Some((BannerTone::Danger, _))) {
                        view.sync_banner = Some((
                            BannerTone::Warning,
                            format!(
                                "Saved config in-memory only: Keychain unavailable ({})",
                                save_errors.join("; ")
                            ),
                        ));
                    }
                } else if !delete_errors.is_empty() {
                    if show_banner || !matches!(view.sync_banner, Some((BannerTone::Danger, _))) {
                        view.sync_banner = Some((
                            BannerTone::Warning,
                            format!(
                                "Saved config, but could not revoke Keychain secret ({})",
                                delete_errors.join("; ")
                            ),
                        ));
                    }
                } else if show_banner {
                    let any_saved = matches!(linear_outcome, KeychainWriteOutcome::Saved)
                        || matches!(jira_outcome, KeychainWriteOutcome::Saved);
                    let any_deleted = matches!(linear_outcome, KeychainWriteOutcome::Deleted)
                        || matches!(jira_outcome, KeychainWriteOutcome::Deleted);
                    let storage_note = match (any_saved, any_deleted) {
                        (true, true) => "Updated secrets in macOS Keychain.",
                        (true, false) => "Secrets stored in macOS Keychain.",
                        (false, true) => "Cleared removed secrets from macOS Keychain.",
                        (false, false) => "Configuration saved for this Space.",
                    };
                    view.sync_banner = Some((
                        BannerTone::Success,
                        format!("Saved Linear & Jira sync settings. {storage_note}"),
                    ));
                }
                cx.notify();
            });
        }));

        effective
    }

    fn pull_from_provider(&mut self, provider: IssueSyncProvider, cx: &mut Context<Self>) {
        let cfg = self.save_sync_config_from_inputs(false, cx);
        let configured = match provider {
            IssueSyncProvider::Linear => cfg.linear.is_configured(),
            IssueSyncProvider::Jira => cfg.jira.is_configured(),
        };
        if !configured {
            self.open_sync_settings_drawer(cx);
            self.sync_banner = Some((
                BannerTone::Warning,
                match provider {
                    IssueSyncProvider::Linear => {
                        "Configure your Linear API key in Sync Settings (or export LINEAR_API_KEY)."
                            .to_string()
                    }
                    IssueSyncProvider::Jira => {
                        "Configure Jira URL, email, and API token in Sync Settings (or JIRA_* env vars)."
                            .to_string()
                    }
                },
            ));
            cx.notify();
            return;
        }

        self.last_failed_pull = None;
        if self.sync_queue.enqueue_pull(provider) {
            self.sync_banner = Some((
                BannerTone::Info,
                format!("Syncing issues from {}…", provider.label()),
            ));
            self.pump_sync_queue(cx);
        }
        cx.notify();
    }

    fn enqueue_remote_column_push(
        &mut self,
        task: &KanbanTask,
        target_col: TaskColumn,
        cx: &mut Context<Self>,
    ) {
        let Some(ext) = task.external.clone() else {
            return;
        };
        self.sync_queue.enqueue_push_column(
            task.id,
            ext.provider,
            ext.external_id,
            ext.key,
            target_col,
        );
        self.pump_sync_queue(cx);
    }

    fn pump_sync_queue(&mut self, cx: &mut Context<Self>) {
        let Some(op) = self.sync_queue.pop_next() else {
            return;
        };
        let cfg = self.effective_sync_config();
        let provider = op.provider();

        if matches!(op, SyncOp::Pull { .. }) {
            self.sync_banner = Some((
                BannerTone::Info,
                format!("Syncing issues from {}…", provider.label()),
            ));
            cx.notify();
        }

        self._sync_worker = Some(cx.spawn(async move |this, cx| match op {
            SyncOp::Pull {
                provider: IssueSyncProvider::Linear,
            } => {
                let result = cx
                    .background_executor()
                    .spawn(async move { fetch_linear_sync_bundle(&cfg.linear) })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    view.sync_queue.finish_active();
                    match result {
                        Ok(LinearSyncBundle {
                            tasks: remote_tasks,
                            viewer,
                            members,
                        }) => {
                            view.last_failed_pull = None;
                            let (merged, stats) = merge_synced_tasks(&view.tasks, remote_tasks);
                            view.sync_tasks(merged, cx);
                            if viewer.is_some() {
                                view.sync_config.linear_viewer = viewer;
                            }
                            if !members.is_empty() {
                                view.sync_config.known_members = members;
                            }
                            let summary = format!(
                                "Linear: {} added, {} updated ({} synced)",
                                stats.added, stats.updated, stats.total_remote
                            );
                            view.sync_config.last_sync_ms = Some(now_unix_ms());
                            view.sync_config.last_sync_summary = Some(summary.clone());
                            view.sync_banner = Some((BannerTone::Success, summary));
                            view.emit_tasks_changed(cx);
                            cx.emit(KanbanViewEvent::SyncConfigChanged(Box::new(
                                view.persisted_sync_config(),
                            )));
                        }
                        Err(err) => {
                            view.last_failed_pull = Some(IssueSyncProvider::Linear);
                            view.sync_banner = Some((
                                BannerTone::Danger,
                                format!("Linear sync failed: {err}"),
                            ));
                        }
                    }
                    view.pump_sync_queue(cx);
                    cx.notify();
                });
            }
            SyncOp::Pull {
                provider: IssueSyncProvider::Jira,
            } => {
                let result = cx
                    .background_executor()
                    .spawn(async move { fetch_jira_issues(&cfg.jira) })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    view.sync_queue.finish_active();
                    match result {
                        Ok(remote_tasks) => {
                            view.last_failed_pull = None;
                            let (merged, stats) = merge_synced_tasks(&view.tasks, remote_tasks);
                            view.sync_tasks(merged, cx);
                            let summary = format!(
                                "Jira: {} added, {} updated ({} synced)",
                                stats.added, stats.updated, stats.total_remote
                            );
                            view.sync_config.last_sync_ms = Some(now_unix_ms());
                            view.sync_config.last_sync_summary = Some(summary.clone());
                            view.sync_banner = Some((BannerTone::Success, summary));
                            view.emit_tasks_changed(cx);
                            cx.emit(KanbanViewEvent::SyncConfigChanged(Box::new(
                                view.persisted_sync_config(),
                            )));
                        }
                        Err(err) => {
                            view.last_failed_pull = Some(IssueSyncProvider::Jira);
                            view.sync_banner = Some((
                                BannerTone::Danger,
                                format!("Jira sync failed: {err}"),
                            ));
                        }
                    }
                    view.pump_sync_queue(cx);
                    cx.notify();
                });
            }
            SyncOp::PushColumn {
                task_id,
                provider,
                external_id,
                issue_key,
                target_col,
            } => {
                let key_for_bg = issue_key.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        match provider {
                            IssueSyncProvider::Linear => {
                                push_linear_issue_column(&cfg.linear, &external_id, target_col)
                            }
                            IssueSyncProvider::Jira => {
                                push_jira_issue_column(&cfg.jira, &key_for_bg, target_col)
                            }
                        }
                    })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    view.sync_queue.finish_active();
                    match result {
                        Ok(remote_state_name) => {
                            if let Some(t) = view.tasks.iter_mut().find(|t| t.id == task_id)
                                && let Some(e) = &mut t.external
                            {
                                e.remote_status = remote_state_name.clone();
                            }
                            view.sync_banner = Some((
                                BannerTone::Success,
                                format!(
                                    "Pushed {} → {} on {}",
                                    issue_key,
                                    remote_state_name,
                                    provider.label()
                                ),
                            ));
                            view.emit_tasks_changed(cx);
                        }
                        Err(err) => {
                            view.sync_banner = Some((
                                BannerTone::Warning,
                                format!(
                                    "Moved {} locally; {} push failed: {err}",
                                    issue_key,
                                    provider.label()
                                ),
                            ));
                        }
                    }
                    view.pump_sync_queue(cx);
                    cx.notify();
                });
            }
            SyncOp::PushIssueUpdate {
                external_id,
                issue_key,
                title,
                description,
                priority,
                assignee_id,
                ..
            } => {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let aid_ref = assignee_id.as_ref().map(|opt| opt.as_deref());
                        push_linear_issue_update(
                            &cfg.linear,
                            &external_id,
                            title.as_deref(),
                            description.as_deref(),
                            priority,
                            aid_ref,
                        )
                    })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    view.sync_queue.finish_active();
                    if let Err(err) = result {
                        view.sync_banner = Some((
                            BannerTone::Warning,
                            format!("Saved {issue_key} locally; Linear update failed: {err}"),
                        ));
                    }
                    view.pump_sync_queue(cx);
                    cx.notify();
                });
            }
        }));
    }

    // -----------------------------------------------------------------------
    // Task Mutations & Agent Actions
    // -----------------------------------------------------------------------

    fn collapse_column(&mut self, col: TaskColumn, window: &mut Window, cx: &mut Context<Self>) {
        self.collapsed_columns.insert(col);
        if self.inline_add.is_some_and(|s| s.col == col) {
            self.inline_add = None;
            self.inline_add_input.update(cx, |input, cx| input.clear(cx));
            window.focus(&self.focus_handle, cx);
        }
        if self.focused_column == col {
            if let Some(next_col) = nearest_expanded_column(&self.collapsed_columns, col) {
                let cols = self.visible_columns_with_task_ids();
                let next_task = cols
                    .iter()
                    .find(|(c, _)| *c == next_col)
                    .and_then(|(_, ids)| ids.first().copied());
                self.focused_column = next_col;
                self.focused_task_id = next_task;
            } else {
                self.focused_task_id = None;
            }
        }
        cx.notify();
    }

    fn move_task(&mut self, task_id: TaskId, column: TaskColumn, cx: &mut Context<Self>) {
        let mut updated_snapshot = None;
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) {
            if task.column == column {
                return;
            }
            task.column = column;
            task.touch();
            updated_snapshot = Some(task.clone());
            self.collapsed_columns.remove(&column);
            self.focused_task_id = Some(task_id);
            self.focused_column = column;
            self.emit_tasks_changed(cx);
            cx.notify();
        }
        if let Some(task) = updated_snapshot {
            self.enqueue_remote_column_push(&task, column, cx);
        }
    }

    fn shift_focused_task(&mut self, task_id: TaskId, delta: isize, cx: &mut Context<Self>) {
        let cols = self.visible_columns_with_task_ids();
        let Some((col, visible_ids)) = cols
            .iter()
            .find(|(col, ids)| !self.collapsed_columns.contains(col) && ids.contains(&task_id))
        else {
            return;
        };
        let col = *col;
        let today = today_utc_ymd();
        if let Some(switched_to_manual) = shift_task_among_visible(
            &mut self.tasks,
            visible_ids,
            task_id,
            col,
            delta,
            &mut self.sort_by,
            self.sort_desc,
            &today,
        ) {
            if switched_to_manual {
                self.sync_banner = Some((
                    BannerTone::Info,
                    "Switched sort order to Manual to reorder cards.".to_string(),
                ));
            }
            self.emit_tasks_changed(cx);
            cx.notify();
        }
    }

    fn cycle_priority(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        if let Some(next_prio) = self
            .tasks
            .iter()
            .find(|t| t.id == task_id)
            .map(|t| t.priority.next())
        {
            self.set_task_priority(task_id, next_prio, cx);
        }
    }

    fn set_task_priority(
        &mut self,
        task_id: TaskId,
        priority: TaskPriority,
        cx: &mut Context<Self>,
    ) {
        let mut linear_push: Option<(String, String)> = None;
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) {
            if task.priority == priority {
                return;
            }
            task.priority = priority;
            task.touch();
            if let Some(ext) = &task.external
                && ext.provider == IssueSyncProvider::Linear
            {
                linear_push = Some((ext.external_id.clone(), ext.key.clone()));
            }
            self.emit_tasks_changed(cx);
            cx.notify();
        }
        if let Some((ext_id, key)) = linear_push {
            self.sync_queue.enqueue_linear_update(
                task_id,
                ext_id,
                key,
                None,
                None,
                Some(priority),
                None,
            );
            self.pump_sync_queue(cx);
        }
    }

    fn delete_task(&mut self, task_id: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(removed_col) = self.delete_history.delete(&mut self.tasks, task_id) else {
            return;
        };

        if let ActiveDrawer::TaskDetail(detail) = &self.active_drawer
            && detail.task_id == task_id
        {
            self._detail_remote_push_task = None;
            self.active_drawer = ActiveDrawer::None;
            window.focus(&self.focus_handle, cx);
        }
        if self.focused_task_id == Some(task_id) {
            self.focused_task_id = self
                .tasks
                .iter()
                .find(|t| t.column == removed_col)
                .map(|t| t.id);
        }
        self.emit_tasks_changed(cx);
        cx.notify();
    }

    fn undo_last_delete(&mut self, cx: &mut Context<Self>) {
        let Some((restored_id, restored_col)) = self.delete_history.restore(&mut self.tasks) else {
            return;
        };
        self.focused_task_id = Some(restored_id);
        self.focused_column = restored_col;
        self.emit_tasks_changed(cx);
        cx.notify();
    }

    fn dispatch_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        let backend = self.selected_backend;
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) else {
            return;
        };
        let prompt = task.agent_prompt();
        let col_changed = task.column != TaskColumn::InProgress;
        task.column = TaskColumn::InProgress;
        task.linked_backend = Some(backend);
        task.touch();
        let snapshot = task.clone();
        self.focused_task_id = Some(task_id);
        self.focused_column = TaskColumn::InProgress;
        self.emit_tasks_changed(cx);
        cx.emit(KanbanViewEvent::DispatchTaskToAgent {
            task_id,
            backend,
            prompt,
        });
        if col_changed {
            self.enqueue_remote_column_push(&snapshot, TaskColumn::InProgress, cx);
        }
        cx.notify();
    }

    fn solve_ticket_in_worktree(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        let backend = self.selected_backend;
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == task_id) else {
            return;
        };
        let prompt = task.agent_prompt();
        // Prefer Linear's real git branch name when available!
        let branch_slug = if let Some(real_branch) = task.effective_branch_name() {
            real_branch.to_string()
        } else {
            let raw_slug = task
                .external
                .as_ref()
                .map(|e| e.key.clone())
                .unwrap_or_else(|| task.title.clone());
            let slug: String = raw_slug
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
                .trim_matches('-')
                .chars()
                .take(28)
                .collect();
            if slug.is_empty() {
                "ticket-fix".to_string()
            } else {
                format!("ticket/{slug}")
            }
        };
        let col_changed = task.column != TaskColumn::InProgress;
        task.column = TaskColumn::InProgress;
        task.linked_backend = Some(backend);
        task.touch();
        let snapshot = task.clone();
        self.focused_task_id = Some(task_id);
        self.focused_column = TaskColumn::InProgress;
        self.emit_tasks_changed(cx);
        cx.emit(KanbanViewEvent::SolveTicketInWorktree {
            task_id,
            branch_slug,
            backend,
            prompt,
        });
        if col_changed {
            self.enqueue_remote_column_push(&snapshot, TaskColumn::InProgress, cx);
        }
        cx.notify();
    }

    fn open_issue_url(&mut self, url: &str, cx: &mut Context<Self>) {
        match validate_external_url(url) {
            Ok(safe_url) => {
                let opener = if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                if let Err(err) = Command::new(opener).arg("--").arg(&safe_url).spawn() {
                    self.sync_banner =
                        Some((BannerTone::Danger, format!("Failed to open URL: {err}")));
                    cx.notify();
                }
            }
            Err(reason) => {
                self.sync_banner =
                    Some((BannerTone::Warning, format!("Blocked unsafe URL: {reason}")));
                cx.notify();
            }
        }
    }

    fn is_backend_installed(&self, backend: AgentBackend) -> bool {
        self.available_backends
            .iter()
            .find(|d| d.backend == backend)
            .is_some_and(DetectedAgent::is_installed)
    }

    fn open_view_menu(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_all_popovers(cx);
        let has_saved = saved_view(&cx.global::<AppThemeState>().settings, self.space_id).is_some();
        self.context_menu.open(
            None,
            Place::At(position),
            vec![
                Item::action("Save view as default").with_icon(glyph::Bookmark),
                Item::action("Reapply saved view").disabled(!has_saved),
                Item::Separator,
                Item::action("Reset saved view").disabled(!has_saved),
            ],
            |view, path, _, cx| {
                let defaults = match path {
                    [0] => {
                        cx.emit(KanbanViewEvent::SaveViewDefaults(Some(KanbanViewDefaults {
                            view_mode: view.view_mode,
                            group_by: view.group_by,
                            sort_by: view.sort_by,
                            sort_desc: view.sort_desc,
                            compact: view.density == CardDensity::Compact,
                        })));
                        return;
                    }
                    [1] => {
                        let settings = &cx.global::<AppThemeState>().settings;
                        let Some(saved) = saved_view(settings, view.space_id) else {
                            return;
                        };
                        saved
                    }
                    [3] => {
                        cx.emit(KanbanViewEvent::SaveViewDefaults(None));
                        KanbanViewDefaults::default()
                    }
                    _ => return,
                };
                view.view_mode = defaults.view_mode;
                view.group_by = defaults.group_by;
                view.sort_by = defaults.sort_by;
                view.sort_desc = defaults.sort_desc;
                view.density = CardDensity::from_compact(defaults.compact);
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn open_task_context_menu(
        &mut self,
        task_id: TaskId,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.tasks.iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        self.close_all_popovers(cx);
        self.focused_task_id = Some(task_id);
        self.focused_column = task.column;

        let mut items = Vec::new();
        let mut rows = Vec::new();

        items.push(Item::action("Open Inspector").with_icon(glyph::PanelRight));
        rows.push(CardMenuRow::Action(CardMenuAction::OpenDetails));

        let move_items: Vec<Item> = TaskColumn::ALL
            .iter()
            .copied()
            .map(|col| Item::action(col.label()).checked(col == task.column))
            .collect();
        let move_actions: Vec<CardMenuAction> = TaskColumn::ALL
            .iter()
            .copied()
            .map(CardMenuAction::MoveTo)
            .collect();
        items.push(Item::submenu("Move to", move_items).with_icon(glyph::ArrowRight));
        rows.push(CardMenuRow::Submenu(move_actions));

        let prio_items: Vec<Item> = TaskPriority::ALL
            .iter()
            .copied()
            .map(|prio| Item::action(prio.label()).checked(prio == task.priority))
            .collect();
        let prio_actions: Vec<CardMenuAction> = TaskPriority::ALL
            .iter()
            .copied()
            .map(CardMenuAction::SetPriority)
            .collect();
        items.push(Item::submenu("Set Priority", prio_items).with_icon(glyph::Flag));
        rows.push(CardMenuRow::Submenu(prio_actions));

        items.push(Item::Separator);
        rows.push(CardMenuRow::Separator);

        if let Some(pid) = task.linked_pane_id {
            items.push(Item::action("Focus Agent Pane").with_icon(glyph::Terminal));
            rows.push(CardMenuRow::Action(CardMenuAction::FocusAgentPane(pid)));

            items.push(
                Item::action(format!(
                    "Re-dispatch ({})",
                    self.selected_backend.short_label()
                ))
                .with_icon(glyph::RotateCw),
            );
            rows.push(CardMenuRow::Action(CardMenuAction::DispatchAgent));
        } else {
            items.push(
                Item::action(format!(
                    "Launch Agent ({})",
                    self.selected_backend.short_label()
                ))
                .with_icon(glyph::Sparkles),
            );
            rows.push(CardMenuRow::Action(CardMenuAction::DispatchAgent));
        }

        items.push(Item::action("Solve in Worktree").with_icon(glyph::GitBranch));
        rows.push(CardMenuRow::Action(CardMenuAction::SolveInWorktree));

        let ext_url = task
            .external
            .as_ref()
            .map(|e| e.url.clone())
            .filter(|u| !u.trim().is_empty());
        if ext_url.is_some() {
            let provider = task
                .external
                .as_ref()
                .map(|e| e.provider.label())
                .unwrap_or("External");
            items.push(Item::action(format!("Open in {provider}")).with_icon(glyph::ExternalLink));
            rows.push(CardMenuRow::Action(CardMenuAction::OpenExternalUrl));
        }

        let copy_label = if task
            .external
            .as_ref()
            .is_some_and(|e| !e.key.trim().is_empty())
        {
            "Copy Key & Title"
        } else {
            "Copy Title"
        };
        items.push(Item::action(copy_label).with_icon(glyph::Copy));
        rows.push(CardMenuRow::Action(CardMenuAction::CopyKeyOrTitle));

        if task.external.is_none() {
            items.push(Item::Separator);
            rows.push(CardMenuRow::Separator);
            items.push(Item::action("Delete Issue").with_icon(glyph::Trash));
            rows.push(CardMenuRow::Action(CardMenuAction::DeleteTask));
        }

        self.context_menu.open(
            Some(task_id),
            Place::At(position),
            items,
            move |view: &mut KanbanView, path: &[usize], window, cx| {
                let action = match path {
                    [i] => match rows.get(*i) {
                        Some(CardMenuRow::Action(act)) => Some(*act),
                        _ => None,
                    },
                    [i, j] => match rows.get(*i) {
                        Some(CardMenuRow::Submenu(sub)) => sub.get(*j).copied(),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(action) = action else {
                    return;
                };
                match action {
                    CardMenuAction::OpenDetails => view.open_task_detail(task_id, cx),
                    CardMenuAction::MoveTo(col) => view.move_task(task_id, col, cx),
                    CardMenuAction::SetPriority(prio) => view.set_task_priority(task_id, prio, cx),
                    CardMenuAction::FocusAgentPane(pid) => {
                        cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                    }
                    CardMenuAction::DispatchAgent => view.dispatch_task(task_id, cx),
                    CardMenuAction::SolveInWorktree => view.solve_ticket_in_worktree(task_id, cx),
                    CardMenuAction::OpenExternalUrl => {
                        if let Some(url) = &ext_url {
                            view.open_issue_url(url, cx);
                        }
                    }
                    CardMenuAction::CopyKeyOrTitle => view.copy_task_key_or_title(task_id, cx),
                    CardMenuAction::DeleteTask => view.delete_task(task_id, window, cx),
                }
            },
            window,
            cx,
        );
    }

    // -----------------------------------------------------------------------
    // Filtering & Navigation Queries
    // -----------------------------------------------------------------------

    fn filtered_tasks<'a>(&'a self, today_ymd: &str) -> Vec<&'a KanbanTask> {
        let viewer = active_viewer(&self.sync_config);
        filter_and_sort_tasks(
            &self.tasks,
            &self.filter_query,
            viewer,
            self.sort_by,
            self.sort_desc,
            today_ymd,
        )
    }

    fn visible_columns_with_task_ids(&self) -> Vec<(TaskColumn, Vec<TaskId>)> {
        let today = today_utc_ymd();
        let filtered = self.filtered_tasks(&today);
        TaskColumn::ALL
            .iter()
            .copied()
            .map(|col| {
                let ids = filtered
                    .iter()
                    .filter(|t| t.column == col)
                    .map(|t| t.id)
                    .collect();
                (col, ids)
            })
            .collect()
    }

    /// Returns `(flat_task_ids, task_id -> child_index_in_list_viewport)` for List View scrolling.
    fn visible_list_items(&self) -> (Vec<TaskId>, Vec<(TaskId, usize)>) {
        let today = today_utc_ymd();
        let filtered = self.filtered_tasks(&today);
        let groups = group_tasks(filtered, self.group_by);
        let mut ids = Vec::new();
        let mut child_indices = Vec::new();
        let mut child_idx = 0usize;
        for group in groups {
            // Group header is 1 child
            child_idx += 1;
            let collapsed_key = scoped_group_key(self.group_by, &group.key);
            if !self.collapsed_groups.contains(&collapsed_key) {
                for task in group.tasks {
                    ids.push(task.id);
                    child_indices.push((task.id, child_idx));
                    child_idx += 1;
                }
            }
        }
        (ids, child_indices)
    }

    fn scroll_focused_into_view(&self) {
        let Some(fid) = self.focused_task_id else {
            return;
        };
        match self.view_mode {
            KanbanViewMode::List => {
                let (_, indices) = self.visible_list_items();
                if let Some((_, child_idx)) = indices.into_iter().find(|(id, _)| *id == fid) {
                    self.list_scroll_handle.scroll_to_item(child_idx);
                }
            }
            KanbanViewMode::Board if self.group_by == KanbanGroupBy::Status => {
                let cols = self.visible_columns_with_task_ids();
                if let Some((col, ids)) = cols.iter().find(|(_, ids)| ids.contains(&fid))
                    && let Some(pos) = ids.iter().position(|&id| id == fid)
                {
                    let top_composer_offset = usize::from(
                        self.inline_add == Some(InlineAddState {
                            col: *col,
                            at_bottom: false,
                        }),
                    );
                    self.col_scroll_handles[column_index(*col)]
                        .scroll_to_item(pos + top_composer_offset);
                }
            }
            KanbanViewMode::Board => {}
        }
    }

    fn visible_focused_task(&self) -> Option<(TaskId, TaskColumn)> {
        let tid = self.focused_task_id?;
        let today = today_utc_ymd();
        let filtered = self.filtered_tasks(&today);
        let task = filtered.into_iter().find(|t| t.id == tid)?;
        if self.view_mode == KanbanViewMode::Board
            && self.group_by == KanbanGroupBy::Status
            && self.collapsed_columns.contains(&task.column)
        {
            return None;
        }
        Some((tid, task.column))
    }

    fn clear_all_filters(&mut self, cx: &mut Context<Self>) {
        self.filter_query.clear();
        self.search_input.update(cx, |input, cx| input.clear(cx));
        if self.filter_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.filter_popup);
        }
        if self.assignee_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.assignee_popup);
        }
        cx.notify();
    }

    fn remove_filter_chip(&mut self, chip: ActiveFilterChip, cx: &mut Context<Self>) {
        match chip {
            ActiveFilterChip::Search(_) => {
                self.filter_query.search.clear();
                self.search_input.update(cx, |input, cx| input.clear(cx));
            }
            ActiveFilterChip::OnlyMine => self.filter_query.only_mine = false,
            ActiveFilterChip::OnlyUnassigned => self.filter_query.only_unassigned = false,
            ActiveFilterChip::OnlyWithAgent => self.filter_query.only_with_agent = false,
            ActiveFilterChip::OnlyOverdue => self.filter_query.only_overdue = false,
            ActiveFilterChip::Assignee(a) => {
                self.filter_query
                    .assignees
                    .retain(|x| !x.eq_ignore_ascii_case(&a));
            }
            ActiveFilterChip::Priority(p) => {
                self.filter_query.priorities.retain(|&x| x != p);
            }
            ActiveFilterChip::Source(s) => {
                self.filter_query.sources.retain(|&x| x != s);
            }
            ActiveFilterChip::Project(p) => {
                self.filter_query
                    .projects
                    .retain(|x| !x.eq_ignore_ascii_case(&p));
            }
            ActiveFilterChip::Team(t) => {
                self.filter_query
                    .teams
                    .retain(|x| !x.eq_ignore_ascii_case(&t));
            }
            ActiveFilterChip::Cycle(c) => {
                self.filter_query
                    .cycles
                    .retain(|x| !x.eq_ignore_ascii_case(&c));
            }
            ActiveFilterChip::Label(l) => {
                self.filter_query
                    .labels
                    .retain(|x| !x.eq_ignore_ascii_case(&l));
            }
        }
        cx.notify();
    }

    fn toggle_only_mine(&mut self, cx: &mut Context<Self>) {
        if self.filter_query.only_mine {
            self.filter_query.only_mine = false;
            cx.notify();
            return;
        }
        if active_viewer(&self.sync_config).is_none() {
            self.sync_banner = Some((
                BannerTone::Info,
                "Sync Linear to identify your issues for My Issues.".to_string(),
            ));
            cx.notify();
            return;
        }
        self.filter_query.only_mine = true;
        self.filter_query.only_unassigned = false;
        self.filter_query.assignees.clear();
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;

        if key == "escape" {
            if cx.has_active_drag()
                || self.active_drag_task.is_some()
                || self.drop_target.is_some()
                || self.any_popover_open()
                || self.active_drawer != ActiveDrawer::None
                || self.inline_add.is_some()
                || self.new_task_draft.open
                || !self.filter_query.search.is_empty()
            {
                self.dismiss_active_overlay(window, cx);
                cx.stop_propagation();
            }
            return;
        }

        if self.any_popover_open() {
            cx.stop_propagation();
            return;
        }

        if self.any_input_focused(window, cx) {
            return;
        }

        if self.active_drawer != ActiveDrawer::None {
            if !mods.platform && !mods.control && !mods.alt {
                cx.stop_propagation();
            }
            return;
        }

        // Cmd+Z -> undo last delete
        if mods.platform && !mods.shift && !mods.control && !mods.alt && key == "z" {
            if !self.delete_history.entries.is_empty() {
                self.undo_last_delete(cx);
                cx.stop_propagation();
            }
            return;
        }

        if mods.platform || mods.control || mods.alt {
            return;
        }

        // Shift + Arrow -> move across columns or reorder within column
        if mods.shift {
            match key {
                "left" => {
                    if let Some((tid, col)) = self.visible_focused_task()
                        && let Some(prev) = col.prev()
                    {
                        self.move_task(tid, prev, cx);
                        cx.stop_propagation();
                    }
                }
                "right" => {
                    if let Some((tid, col)) = self.visible_focused_task()
                        && let Some(next) = col.next()
                    {
                        self.move_task(tid, next, cx);
                        cx.stop_propagation();
                    }
                }
                "up" => {
                    if let Some((tid, _)) = self.visible_focused_task() {
                        self.shift_focused_task(tid, -1, cx);
                        cx.stop_propagation();
                    }
                }
                "down" => {
                    if let Some((tid, _)) = self.visible_focused_task() {
                        self.shift_focused_task(tid, 1, cx);
                        cx.stop_propagation();
                    }
                }
                _ => {}
            }
            return;
        }

        match key {
            "j" | "down" => {
                self.navigate_vertical_step(1, cx);
                cx.stop_propagation();
            }
            "k" | "up" => {
                self.navigate_vertical_step(-1, cx);
                cx.stop_propagation();
            }
            "h" | "left" => {
                self.navigate_horizontal_step(-1, cx);
                cx.stop_propagation();
            }
            "l" | "right" => {
                self.navigate_horizontal_step(1, cx);
                cx.stop_propagation();
            }
            "[" => {
                if let Some((tid, col)) = self.visible_focused_task()
                    && let Some(prev) = col.prev()
                {
                    self.move_task(tid, prev, cx);
                    cx.stop_propagation();
                }
            }
            "]" => {
                if let Some((tid, col)) = self.visible_focused_task()
                    && let Some(next) = col.next()
                {
                    self.move_task(tid, next, cx);
                    cx.stop_propagation();
                }
            }
            "enter" | "space" => {
                if let Some((tid, _)) = self.visible_focused_task() {
                    self.open_task_detail(tid, cx);
                    cx.stop_propagation();
                }
            }
            "n" | "c" => {
                if self.view_mode == KanbanViewMode::Board
                    && self.group_by == KanbanGroupBy::Status
                    && !self.tasks.is_empty()
                {
                    let col = self.focused_column;
                    self.open_inline_add(col, false, window, cx);
                } else {
                    self.open_new_task_bar(window, cx);
                }
                cx.stop_propagation();
            }
            "v" => {
                self.view_mode = match self.view_mode {
                    KanbanViewMode::Board => KanbanViewMode::List,
                    KanbanViewMode::List => KanbanViewMode::Board,
                };
                cx.notify();
                cx.stop_propagation();
            }
            "m" => {
                self.toggle_only_mine(cx);
                cx.stop_propagation();
            }
            "r" => {
                self.trigger_one_click_sync(cx);
                cx.stop_propagation();
            }
            "p" => {
                if let Some((tid, _)) = self.visible_focused_task() {
                    self.cycle_priority(tid, cx);
                    cx.stop_propagation();
                }
            }
            "/" => {
                self.search_input
                    .update(cx, |input, cx| input.focus(window, cx));
                cx.stop_propagation();
            }
            "d" => {
                self.density = self.density.toggle();
                cx.notify();
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn navigate_vertical_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        match self.view_mode {
            KanbanViewMode::List => {
                let (ids, _) = self.visible_list_items();
                if let Some(next_id) = navigate_vertical(&ids, self.focused_task_id, delta) {
                    self.focused_task_id = Some(next_id);
                    if let Some(t) = self.tasks.iter().find(|t| t.id == next_id) {
                        self.focused_column = t.column;
                    }
                    self.scroll_focused_into_view();
                    cx.notify();
                }
            }
            KanbanViewMode::Board if self.group_by == KanbanGroupBy::Status => {
                if self.collapsed_columns.contains(&self.focused_column)
                    && let Some(expanded) =
                        nearest_expanded_column(&self.collapsed_columns, self.focused_column)
                {
                    self.focused_column = expanded;
                }
                if !self.collapsed_columns.contains(&self.focused_column) {
                    let cols = self.visible_columns_with_task_ids();
                    if let Some((_, ids)) = cols.iter().find(|(c, _)| *c == self.focused_column) {
                        self.focused_task_id = navigate_vertical(ids, self.focused_task_id, delta);
                        self.scroll_focused_into_view();
                        cx.notify();
                    }
                }
            }
            KanbanViewMode::Board => {
                let today = today_utc_ymd();
                let groups = group_tasks(self.filtered_tasks(&today), self.group_by);
                let target_group = groups
                    .iter()
                    .find(|g| {
                        self.focused_task_id
                            .is_some_and(|fid| g.tasks.iter().any(|t| t.id == fid))
                    })
                    .or_else(|| groups.first());
                if let Some(group) = target_group {
                    let ids: Vec<TaskId> = group.tasks.iter().map(|t| t.id).collect();
                    if let Some(next_id) = navigate_vertical(&ids, self.focused_task_id, delta) {
                        self.focused_task_id = Some(next_id);
                        cx.notify();
                    }
                }
            }
        }
    }

    fn navigate_horizontal_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.view_mode != KanbanViewMode::Board {
            return;
        }
        if self.group_by == KanbanGroupBy::Status {
            let cols = self.visible_columns_with_task_ids();
            if let Some((next_col, next_task)) = navigate_horizontal(
                &cols,
                &self.collapsed_columns,
                self.focused_column,
                self.focused_task_id,
                delta,
            ) {
                self.focused_column = next_col;
                self.focused_task_id = next_task;
                self.scroll_focused_into_view();
                cx.notify();
            }
        } else {
            let today = today_utc_ymd();
            let groups = group_tasks(self.filtered_tasks(&today), self.group_by);
            if groups.is_empty() {
                return;
            }
            let cur_idx = self
                .focused_task_id
                .and_then(|fid| groups.iter().position(|g| g.tasks.iter().any(|t| t.id == fid)));
            let cur_row = cur_idx
                .and_then(|gi| {
                    self.focused_task_id
                        .and_then(|fid| groups[gi].tasks.iter().position(|t| t.id == fid))
                })
                .unwrap_or(0);
            let next_idx = match cur_idx {
                Some(gi) => (gi as isize + delta).clamp(0, (groups.len() - 1) as isize) as usize,
                None => {
                    if delta < 0 {
                        groups.len() - 1
                    } else {
                        0
                    }
                }
            };
            let target = &groups[next_idx];
            self.focused_task_id = if target.tasks.is_empty() {
                None
            } else {
                Some(target.tasks[cur_row.min(target.tasks.len() - 1)].id)
            };
            cx.notify();
        }
    }

    // -----------------------------------------------------------------------
    // Popover Renderers (Group By, Sort, Assignee, Faceted Filters, Backend)
    // -----------------------------------------------------------------------

    fn render_group_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("kb-group-popover-card", pane_key))
                .w(px(192.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(popover::menu_heading(bt, "Group By"))
                .children(KanbanGroupBy::ALL.iter().copied().map(|gb| {
                    let active = self.group_by == gb;
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-gb-opt-{pane_key}-{gb:?}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.group_by = gb;
                            popover::close_popup(this, cx, |v| &mut v.group_popup);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .child(gb.label()),
                        )
                        .when(active, |row| {
                            row.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .text_color(bt.text),
                            )
                        })
                })),
            |v| &mut v.group_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("kb-group-pop-{pane_key}")),
            card.into_any_element(),
            self.group_popup.closing_since(),
        )
        .into_any_element()
    }

    fn render_sort_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("kb-sort-popover-card", pane_key))
                .w(px(208.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(popover::menu_heading(bt, "Sort By"))
                .children(KanbanSortBy::ALL.iter().copied().map(|sb| {
                    let active = self.sort_by == sb;
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-sb-opt-{pane_key}-{sb:?}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.sort_by == sb {
                                if sb != KanbanSortBy::Manual {
                                    this.sort_desc = !this.sort_desc;
                                }
                            } else {
                                this.sort_by = sb;
                                this.sort_desc = default_sort_desc(sb);
                            }
                            popover::close_popup(this, cx, |v| &mut v.sort_popup);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .child(sb.label()),
                        )
                        .when(active, |row| {
                            row.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .text_color(bt.text),
                            )
                        })
                }))
                .when(self.sort_by != KanbanSortBy::Manual, |el| {
                    let desc = self.sort_desc;
                    el.child(popover::divider(bt))
                        .child(popover::menu_heading(bt, "Direction"))
                        .child(
                            popover::menu_row(bt, !desc, None)
                                .id(("kb-sort-dir-asc", pane_key))
                                .justify_between()
                                .when(desc, |r| r.hover(move |s| s.bg(hover_bg)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sort_desc = false;
                                    popover::close_popup(this, cx, |v| &mut v.sort_popup);
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            bicons::icon(glyph::ArrowUp)
                                                .size(px(11.5))
                                                .text_color(bt.text_muted),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(if !desc { bt.text } else { bt.text_muted })
                                                .child("Ascending"),
                                        ),
                                )
                                .when(!desc, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.text),
                                    )
                                }),
                        )
                        .child(
                            popover::menu_row(bt, desc, None)
                                .id(("kb-sort-dir-desc", pane_key))
                                .justify_between()
                                .when(!desc, |r| r.hover(move |s| s.bg(hover_bg)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sort_desc = true;
                                    popover::close_popup(this, cx, |v| &mut v.sort_popup);
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            bicons::icon(glyph::ArrowDown)
                                                .size(px(11.5))
                                                .text_color(bt.text_muted),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(if desc { bt.text } else { bt.text_muted })
                                                .child("Descending"),
                                        ),
                                )
                                .when(desc, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.text),
                                    )
                                }),
                        )
                }),
            |v| &mut v.sort_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("kb-sort-pop-{pane_key}")),
            card.into_any_element(),
            self.sort_popup.closing_since(),
        )
        .into_any_element()
    }

    fn render_assignee_popover(
        &self,
        pane_key: u64,
        facets: &KanbanFacets,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let viewer = active_viewer(&self.sync_config);
        let has_selection = self.filter_query.only_mine
            || self.filter_query.only_unassigned
            || !self.filter_query.assignees.is_empty();

        let inner_list = div()
            .id(("kb-assignee-pop-scroll", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(popover::menu_heading(bt, "Assignee"))
            .when_some(viewer, |el, v| {
                let active = self.filter_query.only_mine;
                let vlabel = viewer_display_label(v);
                el.child(
                    popover::menu_row(bt, active, None)
                        .id(("kb-pop-assignee-mine", pane_key))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_only_mine(cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .child(render_avatar(&vlabel, 18.0, bt))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if active { bt.text } else { bt.text_muted })
                                        .truncate()
                                        .child(format!("Me ({})", assignee_short_name(&vlabel))),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(facets.mine_count.to_string()),
                                )
                                .when(active, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        ),
                )
            })
            .child({
                let active = self.filter_query.only_unassigned;
                popover::menu_row(bt, active, None)
                    .id(("kb-pop-assignee-unassigned", pane_key))
                    .justify_between()
                    .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter_query.only_unassigned = !this.filter_query.only_unassigned;
                        if this.filter_query.only_unassigned {
                            this.filter_query.only_mine = false;
                            this.filter_query.assignees.clear();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(render_unassigned_avatar(18.0, bt))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { bt.text } else { bt.text_muted })
                                    .child("Unassigned"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_none()
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(facets.unassigned_count.to_string()),
                            )
                            .when(active, |r| {
                                r.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                )
                            }),
                    )
            })
            .when(!facets.assignees.is_empty(), |el| {
                el.child(popover::divider(bt)).children(
                    facets.assignees.iter().enumerate().map(|(idx, item)| {
                        let name = item.value.clone();
                        let name_click = name.clone();
                        let active = contains_ci_string(&self.filter_query.assignees, &name);
                        popover::menu_row(bt, active, None)
                            .id(SharedString::from(format!(
                                "kb-pop-assignee-{pane_key}-{idx}"
                            )))
                            .justify_between()
                            .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter_query.only_unassigned = false;
                                this.filter_query.only_mine = false;
                                toggle_ci_string(&mut this.filter_query.assignees, &name_click);
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .child(render_avatar(&name, 18.0, bt))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(if active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if active { bt.text } else { bt.text_muted })
                                            .truncate()
                                            .child(name),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_none()
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_faint)
                                            .child(item.count.to_string()),
                                    )
                                    .when(active, |r| {
                                        r.child(
                                            bicons::icon(glyph::Check)
                                                .size(px(12.0))
                                                .text_color(bt.accent),
                                        )
                                    }),
                            )
                    }),
                )
            })
            .when(has_selection, |el| {
                el.child(popover::divider(bt)).child(
                    popover::menu_row(bt, false, None)
                        .id(("kb-pop-assignee-clear", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.filter_query.only_mine = false;
                            this.filter_query.only_unassigned = false;
                            this.filter_query.assignees.clear();
                            popover::close_popup(this, cx, |v| &mut v.assignee_popup);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .child("Clear assignee filter"),
                        ),
                )
            });

        let list_height = ((facets.assignees.len() + 4) as f32 * 28.0).clamp(112.0, 340.0);

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("kb-assignee-popover-card", pane_key))
                .w(px(248.0))
                .h(px(list_height))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("kb-assignee-pop-vp-{pane_key}")),
                        inner_list,
                        Axis::Vertical,
                    )
                    .fill(),
                ),
            |v| &mut v.assignee_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("kb-assignee-pop-{pane_key}")),
            card.into_any_element(),
            self.assignee_popup.closing_since(),
        )
        .into_any_element()
    }

    fn render_filter_popover(
        &self,
        pane_key: u64,
        facets: &KanbanFacets,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let mut row_count = TaskPriority::ALL.len() + KanbanSourceFilter::ALL.len();
        let mut heading_count = 2usize;
        let mut divider_count = 1usize;

        let mut inner = div()
            .id(("kb-filter-pop-scroll", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(popover::menu_heading(bt, "Priority"))
            .children(TaskPriority::ALL.iter().copied().map(|prio| {
                let active = self.filter_query.priorities.contains(&prio);
                popover::menu_row(bt, active, None)
                    .id(SharedString::from(format!("kb-pop-prio-{pane_key}-{prio:?}")))
                    .justify_between()
                    .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pos) = this
                            .filter_query
                            .priorities
                            .iter()
                            .position(|&p| p == prio)
                        {
                            this.filter_query.priorities.remove(pos);
                        } else {
                            this.filter_query.priorities.push(prio);
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(render_priority_icon(prio, bt))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { bt.text } else { bt.text_muted })
                                    .child(prio.label()),
                            ),
                    )
                    .when(active, |r| {
                        r.child(
                            bicons::icon(glyph::Check)
                                .size(px(12.0))
                                .text_color(bt.accent),
                        )
                    })
            }))
            .child(popover::divider(bt))
            .child(popover::menu_heading(bt, "Source"))
            .children(KanbanSourceFilter::ALL.iter().copied().map(|src| {
                let active = self.filter_query.sources.contains(&src);
                let count = match src {
                    KanbanSourceFilter::Linear => facets.linear_count,
                    KanbanSourceFilter::Jira => facets.jira_count,
                    KanbanSourceFilter::Local => facets.local_count,
                };
                popover::menu_row(bt, active, None)
                    .id(SharedString::from(format!("kb-pop-src-{pane_key}-{src:?}")))
                    .justify_between()
                    .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pos) = this.filter_query.sources.iter().position(|&s| s == src)
                        {
                            this.filter_query.sources.remove(pos);
                        } else {
                            this.filter_query.sources.push(src);
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(src.label()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(count.to_string()),
                            )
                            .when(active, |r| {
                                r.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                )
                            }),
                    )
            }));

        if facets.overdue_count > 0 || self.filter_query.only_overdue {
            divider_count += 1;
            row_count += 1;
            let active = self.filter_query.only_overdue;
            inner = inner.child(popover::divider(bt)).child(
                popover::menu_row(bt, active, None)
                    .id(("kb-pop-overdue", pane_key))
                    .justify_between()
                    .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter_query.only_overdue = !this.filter_query.only_overdue;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                bicons::icon(glyph::Clock)
                                    .size(px(12.0))
                                    .text_color(bt.danger),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if active { bt.text } else { bt.danger_muted })
                                    .child("Overdue only"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.danger)
                                    .child(facets.overdue_count.to_string()),
                            )
                            .when(active, |r| {
                                r.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                )
                            }),
                    ),
            );
        }

        if !facets.projects.is_empty() {
            divider_count += 1;
            heading_count += 1;
            row_count += facets.projects.len();
            inner = inner
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "Project"))
                .children(facets.projects.iter().enumerate().map(|(idx, item)| {
                    let val = item.value.clone();
                    let val_click = val.clone();
                    let active = contains_ci_string(&self.filter_query.projects, &val);
                    let dot = item
                        .color
                        .as_deref()
                        .and_then(parse_hex_color)
                        .unwrap_or(bt.accent);
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-pop-proj-{pane_key}-{idx}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            toggle_ci_string(&mut this.filter_query.projects, &val_click);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .child(status_dot(dot))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(if active { bt.text } else { bt.text_muted })
                                        .truncate()
                                        .child(val),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(item.count.to_string()),
                                )
                                .when(active, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        )
                }));
        }

        if !facets.teams.is_empty() {
            divider_count += 1;
            heading_count += 1;
            row_count += facets.teams.len();
            inner = inner
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "Team"))
                .children(facets.teams.iter().enumerate().map(|(idx, item)| {
                    let val = item.value.clone();
                    let val_click = val.clone();
                    let active = contains_ci_string(&self.filter_query.teams, &val);
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-pop-team-{pane_key}-{idx}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            toggle_ci_string(&mut this.filter_query.teams, &val_click);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .truncate()
                                .child(val),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(item.count.to_string()),
                                )
                                .when(active, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        )
                }));
        }

        if !facets.cycles.is_empty() {
            divider_count += 1;
            heading_count += 1;
            row_count += facets.cycles.len();
            inner = inner
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "Cycle"))
                .children(facets.cycles.iter().enumerate().map(|(idx, item)| {
                    let val = item.value.clone();
                    let val_click = val.clone();
                    let active = contains_ci_string(&self.filter_query.cycles, &val);
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-pop-cyc-{pane_key}-{idx}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            toggle_ci_string(&mut this.filter_query.cycles, &val_click);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .truncate()
                                .child(val),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(item.count.to_string()),
                                )
                                .when(active, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        )
                }));
        }

        if !facets.labels.is_empty() {
            divider_count += 1;
            heading_count += 1;
            row_count += facets.labels.len().min(24);
            inner = inner
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "Labels"))
                .children(facets.labels.iter().take(24).enumerate().map(|(idx, item)| {
                    let val = item.value.clone();
                    let val_click = val.clone();
                    let active = contains_ci_string(&self.filter_query.labels, &val);
                    let dot = item
                        .color
                        .as_deref()
                        .and_then(parse_hex_color)
                        .unwrap_or_else(|| label_dot_color(&val, bt));
                    popover::menu_row(bt, active, None)
                        .id(SharedString::from(format!("kb-pop-lbl-{pane_key}-{idx}")))
                        .justify_between()
                        .when(!active, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            toggle_ci_string(&mut this.filter_query.labels, &val_click);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .child(status_dot(dot))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(if active { bt.text } else { bt.text_muted })
                                        .truncate()
                                        .child(val),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(item.count.to_string()),
                                )
                                .when(active, |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        )
                }));
        }

        if self.filter_query.is_active() {
            divider_count += 1;
            row_count += 1;
            inner = inner.child(popover::divider(bt)).child(
                popover::menu_row(bt, false, None)
                    .id(("kb-pop-filter-clear-all", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_all_filters(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::X)
                            .size(px(12.0))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .child("Clear all filters"),
                    ),
            );
        }

        let computed_h = (16.0
            + row_count as f32 * 28.0
            + heading_count as f32 * 22.0
            + divider_count as f32 * 9.0)
            .clamp(160.0, 390.0);

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("kb-filter-popover-card", pane_key))
                .w(px(264.0))
                .h(px(computed_h))
                .max_h(px(390.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("kb-filter-pop-vp-{pane_key}")),
                        inner,
                        Axis::Vertical,
                    )
                    .fill(),
                ),
            |v| &mut v.filter_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("kb-filter-pop-{pane_key}")),
            card.into_any_element(),
            self.filter_popup.closing_since(),
        )
        .into_any_element()
    }

    fn render_backend_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("kb-backend-popover-card", pane_key))
                .w(px(232.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(popover::menu_heading(bt, "Coding Agent"))
                .children(AgentBackend::ENABLED.iter().enumerate().map(|(idx, &backend)| {
                    let is_selected = self.selected_backend == backend;
                    let installed = self.is_backend_installed(backend);
                    let dot_color = if installed { bt.success } else { bt.text_faint };

                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!(
                            "kb-backend-opt-{pane_key}-{idx}"
                        )))
                        .justify_between()
                        .when(!is_selected, |r| r.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_backend = backend;
                            this.backend_user_selected = true;
                            popover::close_popup(this, cx, |v| &mut v.backend_popup);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_dot(dot_color))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .font_weight(if is_selected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if installed || is_selected {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .child(backend.display_name()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(if installed {
                                            bt.success_muted
                                        } else {
                                            bt.text_faint
                                        })
                                        .child(if installed { "Installed" } else { "Unavailable" }),
                                )
                                .when(is_selected, |el| {
                                    el.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.text),
                                    )
                                }),
                        )
                })),
            |v| &mut v.backend_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            SharedString::from(format!("kb-backend-pop-{pane_key}")),
            card.into_any_element(),
            self.backend_popup.closing_since(),
        )
        .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Quick Create & Inline Composer
    // -----------------------------------------------------------------------

    fn render_quick_create_bar(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = self.new_task_draft;
        let hover_bg = bt.element_hover;

        let mut priority_group = bt.control_group().items_center().self_center();
        for prio in TaskPriority::ALL {
            let active = draft.priority == prio;
            priority_group = priority_group.child(
                div()
                    .id(SharedString::from(format!("kb-new-prio-{pane_key}-{prio:?}")))
                    .h(px(21.0))
                    .px(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.new_task_draft.priority = prio;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(render_priority_icon(prio, bt))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(prio.short_label()),
                    ),
            );
        }

        let mut col_group = bt.control_group().items_center().self_center();
        for col in TaskColumn::ALL.iter().copied() {
            let active = draft.column == col;
            col_group = col_group.child(
                div()
                    .id(SharedString::from(format!("kb-new-col-{pane_key}-{col:?}")))
                    .h(px(21.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.new_task_draft.column = col;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(status_dot(column_dot_color(col, bt)))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(col.label()),
                    ),
            );
        }

        div()
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .flex_none()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.0))
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(BezelTheme::button_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border_strong)
                            .flex()
                            .items_center()
                            .child(self.new_task_input.clone()),
                    )
                    .child(
                        bt.button("Create", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("kb-create-submit", pane_key))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_task_from_draft(window, cx);
                                cx.stop_propagation();
                            })),
                    )
                    .child(
                        kb_icon_btn(("kb-create-close", pane_key), glyph::X, false, bt)
                            .tooltip(|window, cx| Tooltip::text("Close (Esc)", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_task_draft.open = false;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                                cx.stop_propagation();
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.0))
                    .gap_y(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text_faint)
                                    .child(popover::tracked_upper("Priority")),
                            )
                            .child(priority_group),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text_faint)
                                    .child(popover::tracked_upper("Status")),
                            )
                            .child(col_group),
                    ),
            )
            .into_any_element()
    }

    fn render_inline_column_composer(
        &self,
        pane_key: u64,
        col: TaskColumn,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .w_full()
            .p(px(9.0))
            .rounded(px(BezelTheme::button_radius()))
            .bg(card_surface_bg(bt))
            .border_1()
            .border_color(bt.accent)
            .flex()
            .flex_col()
            .gap(px(7.0))
            .flex_none()
            .child(
                div()
                    .w_full()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .child(self.inline_add_input.clone()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child("↵ add · Esc close"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                bt.button("Add", ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "kb-inline-add-go-{pane_key}-{col:?}"
                                    )))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_inline_add(window, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                            .child(
                                kb_icon_btn(
                                    SharedString::from(format!(
                                        "kb-inline-add-close-{pane_key}-{col:?}"
                                    )),
                                    glyph::X,
                                    false,
                                    bt,
                                )
                                .tooltip(|window, cx| Tooltip::text("Cancel (Esc)", window, cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.inline_add = None;
                                    this.inline_add_input.update(cx, |input, cx| input.clear(cx));
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                })),
                            ),
                    ),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Crisp, Scannable 3-Row Linear Card
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_task_card(
        &self,
        pane_key: u64,
        status_col_for_dnd: Option<TaskColumn>,
        task: &KanbanTask,
        today_ymd: &str,
        selected_task_id: Option<TaskId>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_id = self.pane_id;
        let task_id = task.id;
        let task_key = task_id.as_u64_pair().0;
        let scoped_key = scoped_task_key(pane_key, task_key);
        let card_group = SharedString::from(format!("kb-card-grp-{scoped_key}"));

        let is_selected = selected_task_id == Some(task_id);
        let is_focused = self.focused_task_id == Some(task_id);
        let is_being_dragged = self.active_drag_task == Some(task_id);
        let is_compact = self.density == CardDensity::Compact;
        let manual_sort = self.sort_by == KanbanSortBy::Manual;

        let accent_bar = priority_accent_color(task.priority, bt);
        let linked_pane = task.linked_pane_id;
        let linked_running = linked_pane.is_some_and(|pid| self.running_panes.contains(&pid));
        let linked_label = task
            .linked_backend
            .unwrap_or(self.selected_backend)
            .short_label();

        let drag_payload = DraggedKanbanCard {
            source_pane_id: pane_id,
            task_id,
            source_column: task.column,
            title: task.title.clone(),
            priority: task.priority,
            issue_key: task.external.as_ref().map(|e| e.key.clone()),
            assignee: task.effective_assignee().map(str::to_string),
        };

        let hover_bg = bt.element_hover;

        // Row 1 Left: 5-tier Linear priority icon + mono key + subtle provider dot
        let source_dot_color = task.external.as_ref().map(|e| match e.provider {
            IssueSyncProvider::Linear => bt.accent,
            IssueSyncProvider::Jira => bt.warning,
        });
        let issue_key_str = task
            .external
            .as_ref()
            .map(|e| e.key.trim().to_string())
            .filter(|k| !k.is_empty());

        // Row 1 Right: Prominent Assignee Avatar + short name (or subtle unassigned icon)
        let assignee_el: AnyElement = if let Some(assignee) = task.effective_assignee() {
            let full_name = assignee.to_string();
            let short = assignee_short_name(assignee);
            div()
                .id(("kb-card-assignee", scoped_key))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .max_w(px(110.0))
                .tooltip(move |window, cx| Tooltip::text(format!("Assignee: {full_name}"), window, cx))
                .child(render_avatar(assignee, 18.0, bt))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(short),
                )
                .into_any_element()
        } else {
            div()
                .id(("kb-card-unassigned", scoped_key))
                .flex_none()
                .tooltip(|window, cx| Tooltip::text("Unassigned", window, cx))
                .child(render_unassigned_avatar(18.0, bt))
                .into_any_element()
        };

        // Row 2: Title (+ optional 1-line description in Comfortable mode)
        let title_preview = truncate_chars(task.title.trim(), if is_compact { 76 } else { 112 });
        let desc_preview = if is_compact || task.description.trim().is_empty() {
            None
        } else {
            Some(description_preview(&task.description, 96))
        };

        // Row 3: Smart metadata chips (ONLY rendered when at least one chip exists)
        let mut chips: Vec<AnyElement> = Vec::new();

        // Active Agent pill (always visible when linked)
        if let Some(pid) = linked_pane {
            chips.push(
                div()
                    .id(("kb-card-agent-pill", scoped_key))
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(if linked_running {
                        bt.busy.opacity(0.14)
                    } else {
                        bt.accent.opacity(0.12)
                    })
                    .border_1()
                    .border_color(if linked_running {
                        bt.busy.opacity(0.45)
                    } else {
                        bt.accent.opacity(0.32)
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                        cx.stop_propagation();
                    }))
                    .child(if linked_running {
                        mini_gradient_spinner(
                            SharedString::from(format!("kb-card-spin-{scoped_key}")),
                            2.0,
                            Painter::of(cx),
                            cx,
                        )
                        .into_any_element()
                    } else {
                        status_dot(bt.accent).into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if linked_running { bt.busy } else { bt.accent })
                            .child(if linked_running {
                                format!("{linked_label} · live")
                            } else {
                                linked_label.to_string()
                            }),
                    )
                    .into_any_element(),
            );
        }

        // Remote state chip when differing meaningfully from Kanban column
        if let Some((remote_status, remote_color)) = remote_status_differs(task) {
            let tint = remote_color
                .and_then(parse_hex_color)
                .unwrap_or(bt.text_muted);
            chips.push(
                div()
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(tint.opacity(0.14))
                    .border_1()
                    .border_color(tint.opacity(0.32))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().size(px(4.5)).rounded_full().bg(tint))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(truncate_chars(remote_status, 14)),
                    )
                    .into_any_element(),
            );
        }

        // Real colored Label pills (clicking toggles label filter!)
        let all_labels = task.all_labels();
        let max_labels = if is_compact { 2 } else { 3 };
        for (l_idx, lbl) in all_labels.iter().take(max_labels).enumerate() {
            let pill_color = label_pill_color(task, lbl, bt);
            let lbl_filter = lbl.clone();
            let active_in_filter = contains_ci_string(&self.filter_query.labels, lbl);
            chips.push(
                div()
                    .id(SharedString::from(format!(
                        "kb-card-lbl-{scoped_key}-{l_idx}"
                    )))
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(pill_color.opacity(if active_in_filter { 0.24 } else { 0.14 }))
                    .border_1()
                    .border_color(pill_color.opacity(if active_in_filter { 0.7 } else { 0.3 }))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .tooltip(move |window, cx| {
                        Tooltip::text("Click to filter by label", window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle_ci_string(&mut this.filter_query.labels, &lbl_filter);
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(div().size(px(4.5)).rounded_full().bg(pill_color))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(if active_in_filter {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(bt.text)
                            .child(truncate_chars(lbl, 16)),
                    )
                    .into_any_element(),
            );
        }
        let extra_labels = all_labels.len().saturating_sub(max_labels);
        if extra_labels > 0 {
            chips.push(
                div()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.0))
                    .text_color(bt.text_faint)
                    .child(format!("+{extra_labels}"))
                    .into_any_element(),
            );
        }

        // Project pill
        if let Some(ext) = &task.external
            && let Some(proj) = ext
                .project_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let p_color = ext
                .project_color
                .as_deref()
                .and_then(parse_hex_color)
                .unwrap_or(bt.text_muted);
            chips.push(
                div()
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        bicons::icon(glyph::Folder)
                            .size(px(9.5))
                            .text_color(p_color),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(bt.text_muted)
                            .child(truncate_chars(proj, 14)),
                    )
                    .into_any_element(),
            );
        }

        // Cycle pill
        if let Some(ext) = &task.external
            && let Some(cyc) = format_cycle_short(ext)
        {
            chips.push(
                div()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(9.5))
                    .text_color(bt.text_muted)
                    .child(cyc)
                    .into_any_element(),
            );
        }

        // Estimate pill
        if let Some(est) = task.effective_estimate() {
            chips.push(
                div()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(9.5))
                    .text_color(bt.text_muted)
                    .child(format_estimate(est))
                    .into_any_element(),
            );
        }

        // Due Date pill (coral danger if overdue!)
        if let Some(due) = task.effective_due_date() {
            let overdue = task.is_overdue(today_ymd);
            chips.push(
                div()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(if overdue {
                        bt.danger.opacity(0.14)
                    } else {
                        bt.ink(0.05)
                    })
                    .border_1()
                    .border_color(if overdue {
                        bt.danger.opacity(0.45)
                    } else {
                        bt.border_faint
                    })
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        bicons::icon(glyph::Clock)
                            .size(px(9.5))
                            .text_color(if overdue { bt.danger } else { bt.text_faint }),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(9.5))
                            .font_weight(if overdue {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if overdue { bt.danger } else { bt.text_muted })
                            .child(format_due_short(due)),
                    )
                    .into_any_element(),
            );
        }

        // Sub-issue / Subtask progress pill
        let (local_done, local_total) = task.subtask_progress();
        let (sub_done, sub_total) = if local_total > 0 {
            (local_done, local_total)
        } else if let Some(ext) = &task.external
            && ext.sub_issue_count > 0
        {
            (ext.sub_issue_done_count as usize, ext.sub_issue_count as usize)
        } else {
            (0, 0)
        };
        if sub_total > 0 {
            let all_done = sub_done == sub_total;
            chips.push(
                div()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(3.5))
                    .child(
                        bicons::icon(glyph::ListChecks)
                            .size(px(9.5))
                            .text_color(if all_done { bt.success } else { bt.text_faint }),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(9.5))
                            .text_color(if all_done { bt.success } else { bt.text_muted })
                            .child(format!("{sub_done}/{sub_total}")),
                    )
                    .into_any_element(),
            );
        }

        // Comment count pill
        if let Some(ext) = &task.external
            && ext.comment_count > 0
        {
            chips.push(
                div()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        bicons::icon(glyph::MessageSquarePlus)
                            .size(px(9.5))
                            .text_color(bt.text_faint),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(9.5))
                            .text_color(bt.text_muted)
                            .child(format_comment_count(ext.comment_count)),
                    )
                    .into_any_element(),
            );
        }

        // Hover-Only Quiet Action Strip (Launch/Focus Agent, Solve in Worktree, Open External)
        let ext_url = task
            .external
            .as_ref()
            .map(|e| e.url.clone())
            .filter(|u| !u.trim().is_empty());
        let hover_actions = div()
            .absolute()
            .right(px(6.0))
            .bottom(px(6.0))
            .px(px(3.0))
            .py(px(2.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.surface_overlay.opacity(0.96))
            .border_1()
            .border_color(bt.border)
            .shadow(content_shadows())
            .flex()
            .items_center()
            .gap(px(2.0))
            .opacity(0.0)
            .group_hover(card_group.clone(), |s| s.opacity(1.0))
            .child(
                kb_icon_btn(
                    ("kb-hover-agent", scoped_key),
                    if linked_pane.is_some() {
                        glyph::Terminal
                    } else {
                        glyph::Sparkles
                    },
                    false,
                    bt,
                )
                .size(px(20.0))
                .tooltip(move |window, cx| {
                    Tooltip::text(
                        if linked_pane.is_some() {
                            "Focus Linked Agent Pane"
                        } else {
                            "Launch Coding Agent"
                        },
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(pid) = linked_pane {
                        cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                    } else {
                        this.dispatch_task(task_id, cx);
                    }
                    cx.stop_propagation();
                })),
            )
            .child(
                kb_icon_btn(
                    ("kb-hover-wt", scoped_key),
                    glyph::GitBranch,
                    false,
                    bt,
                )
                .size(px(20.0))
                .tooltip(|window, cx| Tooltip::text("Solve in Git Worktree", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.solve_ticket_in_worktree(task_id, cx);
                    cx.stop_propagation();
                })),
            )
            .when_some(ext_url, |strip, url| {
                strip.child(
                    kb_icon_btn(
                        ("kb-hover-ext", scoped_key),
                        glyph::ExternalLink,
                        false,
                        bt,
                    )
                    .size(px(20.0))
                    .tooltip(|window, cx| Tooltip::text("Open in Issue Tracker", window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_issue_url(&url, cx);
                        cx.stop_propagation();
                    })),
                )
            });

        let base_bg = card_surface_bg(bt);
        let card_border = if is_being_dragged {
            bt.border_faint
        } else if is_selected || is_focused {
            bt.accent
        } else if linked_running {
            bt.busy.opacity(0.6)
        } else {
            bt.border
        };
        let card_hover_border = if is_selected || is_focused {
            bt.accent
        } else {
            bt.border_strong
        };
        let lift_shadow = content_shadows();

        let pad_x = px(10.0);
        let pad_y = if is_compact { px(7.0) } else { px(9.0) };
        let body_gap = if is_compact { px(4.0) } else { px(6.0) };

        let can_drag = self.view_mode == KanbanViewMode::Board
            && matches!(
                self.group_by,
                KanbanGroupBy::Status | KanbanGroupBy::Assignee | KanbanGroupBy::Priority
            );

        let mut card = div()
            .id(("kb-card", scoped_key))
            .group(card_group)
            .relative()
            .w_full()
            .flex_none()
            .rounded(px(BezelTheme::button_radius()))
            .bg(base_bg)
            .border_1()
            .border_color(card_border)
            .overflow_hidden()
            .when(is_being_dragged, |el| el.opacity(0.35))
            .cursor(if is_being_dragged {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::PointingHand
            })
            .hover(move |s| s.border_color(card_hover_border).shadow(lift_shadow))
            .when(can_drag, |el| {
                el.on_drag(drag_payload, |drag, _, _, cx| {
                    cx.new(|_| DraggedKanbanGhost::from_drag(drag))
                })
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.open_task_detail(task_id, cx);
            }))
            .on_secondary_press(cx.listener(move |this, position, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.open_task_context_menu(task_id, *position, window, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_row()
            .when_some(accent_bar, |el, color| {
                el.child(div().w(px(2.5)).flex_none().bg(color))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(pad_x)
                    .py(pad_y)
                    .flex()
                    .flex_col()
                    .gap(body_gap)
                    // Row 1: Priority Icon + Mono Key | Assignee Avatar + Name
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .id(("kb-card-prio", scoped_key))
                                            .p(px(2.0))
                                            .rounded(px(4.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip({
                                                let lbl = task.priority.label();
                                                move |window, cx| {
                                                    Tooltip::with_keystroke(
                                                        format!("Priority: {lbl} (click to cycle)"),
                                                        "p",
                                                        window,
                                                        cx,
                                                    )
                                                }
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cycle_priority(task_id, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(render_priority_icon(task.priority, bt)),
                                    )
                                    .when_some(source_dot_color, |row, dot| {
                                        row.child(div().size(px(4.5)).rounded_full().flex_none().bg(dot))
                                    })
                                    .when_some(issue_key_str, |row, key| {
                                        row.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.text_muted)
                                                .child(key),
                                        )
                                    }),
                            )
                            .child(assignee_el),
                    )
                    // Row 2: Clean readable 13px MEDIUM title (+ optional 1-line desc)
                    .child(
                        div()
                            .w_full()
                            .text_size(px(13.0))
                            .line_height(px(18.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .overflow_hidden()
                            .child(title_preview),
                    )
                    .when_some(desc_preview, |el, preview| {
                        el.child(
                            div()
                                .w_full()
                                .text_size(px(11.5))
                                .line_height(px(15.5))
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(preview),
                        )
                    })
                    // Row 3: Smart metadata chips (ONLY when present)
                    .when(!chips.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(4.0))
                                .children(chips),
                        )
                    }),
            )
            .child(hover_actions);

        // Slot-level drop handlers ONLY in Status Board mode
        if let Some(col) = status_col_for_dnd {
            let col_idx = column_index(col);
            card = card
                .can_drop(move |value, _, _| {
                    value
                        .downcast_ref::<DraggedKanbanCard>()
                        .is_some_and(|drag| drag.source_pane_id == pane_id && drag.task_id != task_id)
                })
                .on_drag_move::<DraggedKanbanCard>(cx.listener(
                    move |this, event: &DragMoveEvent<DraggedKanbanCard>, _, cx| {
                        let drag = event.drag(cx);
                        if drag.source_pane_id != pane_id {
                            return;
                        }
                        let drag_task_id = drag.task_id;
                        let pos = event.event.position;
                        let in_bounds = this.board_scroll_handle.bounds().contains(&pos)
                            && this.col_scroll_handles[col_idx].bounds().contains(&pos);
                        if in_bounds && event.bounds.contains(&pos) {
                            if drag_task_id == task_id {
                                this.update_drag_target(drag_task_id, None, cx);
                            } else if !manual_sort && drag.source_column != col {
                                // Non-manual sort cross-column drag: highlight column cleanly without slot line
                                this.update_drag_target(
                                    drag_task_id,
                                    Some(KanbanDropTarget::StatusColumn {
                                        column: col,
                                        placement: DropPlacement::End,
                                    }),
                                    cx,
                                );
                            } else {
                                let placement = compute_card_drop_placement(
                                    f32::from(pos.y),
                                    f32::from(event.bounds.origin.y),
                                    f32::from(event.bounds.size.height),
                                    task_id,
                                );
                                this.update_drag_target(
                                    drag_task_id,
                                    Some(KanbanDropTarget::StatusColumn {
                                        column: col,
                                        placement,
                                    }),
                                    cx,
                                );
                            }
                        } else if !in_bounds
                            && matches!(
                                &this.drop_target,
                                Some(KanbanDropTarget::StatusColumn {
                                    column,
                                    placement: DropPlacement::Before(id) | DropPlacement::After(id),
                                }) if *column == col && *id == task_id
                            )
                        {
                            this.update_drag_target(drag_task_id, None, cx);
                        }
                    },
                ))
                .on_drop::<DraggedKanbanCard>(cx.listener(
                    move |this, drag: &DraggedKanbanCard, _, cx| {
                        if drag.source_pane_id != pane_id || drag.task_id == task_id {
                            return;
                        }
                        let placement = match &this.drop_target {
                            Some(KanbanDropTarget::StatusColumn {
                                column,
                                placement: p @ (DropPlacement::Before(id) | DropPlacement::After(id)),
                            }) if *column == col && *id == task_id => *p,
                            _ if this.sort_by != KanbanSortBy::Manual
                                && drag.source_column != col =>
                            {
                                DropPlacement::End
                            }
                            _ => DropPlacement::Before(task_id),
                        };
                        this.finish_status_card_drop(drag.task_id, col, placement, cx);
                        cx.stop_propagation();
                    },
                ));

            let show_before = self.drop_target
                == Some(KanbanDropTarget::StatusColumn {
                    column: col,
                    placement: DropPlacement::Before(task_id),
                });
            let show_after = self.drop_target
                == Some(KanbanDropTarget::StatusColumn {
                    column: col,
                    placement: DropPlacement::After(task_id),
                });

            if show_before || show_after {
                return div()
                    .w_full()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .when(show_before, |el| el.child(render_drop_indicator(bt)))
                    .child(card)
                    .when(show_after, |el| el.child(render_drop_indicator(bt)))
                    .into_any_element();
            }
        }

        card.into_any_element()
    }

    // -----------------------------------------------------------------------
    // Collapsed Status Rail (40px)
    // -----------------------------------------------------------------------

    fn render_collapsed_column_rail(
        &self,
        pane_key: u64,
        col: TaskColumn,
        count: usize,
        running_in_col: usize,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_id = self.pane_id;
        let col_dot = column_dot_color(col, bt);
        let is_drop_col = matches!(
            &self.drop_target,
            Some(KanbanDropTarget::StatusColumn { column, .. }) if *column == col
        );
        let raised_hover_bg = bt.surface_raised_hover;

        div()
            .id(SharedString::from(format!("kb-col-rail-{pane_key}-{col:?}")))
            .w(px(40.0))
            .flex_none()
            .h_full()
            .rounded(px(BezelTheme::panel_radius()))
            .bg(if is_drop_col {
                bt.drop_target
            } else {
                bt.surface
            })
            .border_1()
            .border_color(if is_drop_col {
                bt.accent
            } else {
                bt.border_faint
            })
            .py(px(10.0))
            .px(px(4.0))
            .cursor_pointer()
            .when(!is_drop_col, |el| el.hover(move |s| s.bg(raised_hover_bg)))
            .can_drop(move |value, _, _| {
                value
                    .downcast_ref::<DraggedKanbanCard>()
                    .is_some_and(|drag| drag.source_pane_id == pane_id)
            })
            .on_drag_move::<DraggedKanbanCard>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedKanbanCard>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.source_pane_id != pane_id {
                        return;
                    }
                    let drag_id = drag.task_id;
                    let pos = event.event.position;
                    let in_board = this.board_scroll_handle.bounds().contains(&pos);
                    if in_board && event.bounds.contains(&pos) {
                        this.update_drag_target(
                            drag_id,
                            Some(KanbanDropTarget::StatusColumn {
                                column: col,
                                placement: DropPlacement::End,
                            }),
                            cx,
                        );
                    } else if matches!(
                        &this.drop_target,
                        Some(KanbanDropTarget::StatusColumn { column, .. }) if *column == col
                    ) {
                        this.update_drag_target(drag_id, None, cx);
                    }
                },
            ))
            .on_drop::<DraggedKanbanCard>(cx.listener(
                move |this, drag: &DraggedKanbanCard, _, cx| {
                    if drag.source_pane_id != pane_id {
                        return;
                    }
                    this.finish_status_card_drop(drag.task_id, col, DropPlacement::End, cx);
                    cx.stop_propagation();
                },
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.collapsed_columns.remove(&col);
                this.focused_column = col;
                cx.notify();
            }))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                kb_icon_btn(
                    SharedString::from(format!("kb-col-expand-{pane_key}-{col:?}")),
                    glyph::ChevronRight,
                    false,
                    bt,
                )
                .tooltip(move |window, cx| {
                    Tooltip::text(format!("Expand {}", col.label()), window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.collapsed_columns.remove(&col);
                    this.focused_column = col;
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            .child(if running_in_col > 0 {
                mini_gradient_spinner(
                    SharedString::from(format!("kb-rail-spin-{pane_key}-{col:?}")),
                    2.0,
                    Painter::of(cx),
                    cx,
                )
                .into_any_element()
            } else {
                status_dot(col_dot).into_any_element()
            })
            .child(
                div()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_muted)
                    .child(count.to_string()),
            )
            .child(
                div()
                    .text_size(px(9.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if is_drop_col { bt.text } else { bt.text_faint })
                    .child(column_rail_label(col)),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Linear-Style Grouped List View
    // -----------------------------------------------------------------------

    fn render_no_matching_issues(
        &self,
        btn_id: &'static str,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .px(px(24.0))
                    .py(px(18.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.surface)
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .child("No matching issues"),
                    )
                    .when(self.filter_query.is_active(), |el| {
                        el.child(
                            bt.button("Clear Filters", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id((btn_id, pane_key))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_all_filters(cx);
                                    cx.stop_propagation();
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_list_view(
        &self,
        pane_key: u64,
        filtered_tasks: Vec<&KanbanTask>,
        now_ms: u64,
        today_ymd: &str,
        selected_task_id: Option<TaskId>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if filtered_tasks.is_empty() && !self.tasks.is_empty() {
            return self.render_no_matching_issues("kb-list-empty-clear", pane_key, bt, cx);
        }

        let groups = group_tasks(filtered_tasks, self.group_by);
        let hover_bg = bt.element_hover;

        if groups.is_empty() {
            return self.render_no_matching_issues("kb-list-empty-clear", pane_key, bt, cx);
        }

        let mut list_children: Vec<AnyElement> = Vec::new();

        for (g_idx, group) in groups.into_iter().enumerate() {
            let group_key = scoped_group_key(self.group_by, &group.key);
            let group_key_toggle = group_key.clone();
            let is_collapsed = self.collapsed_groups.contains(&group_key);
            let group_count = group.tasks.len();

            let group_icon: AnyElement = match self.group_by {
                KanbanGroupBy::Status => {
                    let dot = group
                        .column
                        .map(|c| column_dot_color(c, bt))
                        .unwrap_or(bt.text_faint);
                    status_dot(dot).into_any_element()
                }
                KanbanGroupBy::Assignee => {
                    if group.key == "unassigned" {
                        render_unassigned_avatar(16.0, bt)
                    } else {
                        render_avatar(&group.label, 16.0, bt)
                    }
                }
                KanbanGroupBy::Priority => {
                    let p = parse_priority_from_group_key(&group.key).unwrap_or(TaskPriority::None);
                    render_priority_icon(p, bt)
                }
                KanbanGroupBy::Project => {
                    let dot = group
                        .accent_color
                        .as_deref()
                        .and_then(parse_hex_color)
                        .unwrap_or(bt.accent);
                    bicons::icon(glyph::Folder)
                        .size(px(12.0))
                        .text_color(dot)
                        .into_any_element()
                }
                KanbanGroupBy::Team => bicons::icon(glyph::Layers)
                    .size(px(12.0))
                    .text_color(bt.text_muted)
                    .into_any_element(),
            };

            // Collapsible 30px Group Header
            list_children.push(
                div()
                    .id(SharedString::from(format!(
                        "kb-list-grp-hdr-{pane_key}-{g_idx}"
                    )))
                    .w_full()
                    .h(px(30.0))
                    .px(px(14.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.collapsed_groups.contains(&group_key_toggle) {
                            this.collapsed_groups.remove(&group_key_toggle);
                        } else {
                            this.collapsed_groups.insert(group_key_toggle.clone());
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(
                                bicons::icon(if is_collapsed {
                                    glyph::ChevronRight
                                } else {
                                    glyph::ChevronDown
                                })
                                .size(px(11.5))
                                .text_color(bt.text_faint),
                            )
                            .child(group_icon)
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(group.label.clone()),
                            )
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(group_count.to_string()),
                            ),
                    )
                    .when_some(group.column, |hdr, col| {
                        hdr.child(
                            kb_icon_btn(
                                SharedString::from(format!("kb-list-add-{pane_key}-{col:?}")),
                                glyph::Plus,
                                false,
                                bt,
                            )
                            .size(px(20.0))
                            .tooltip(move |window, cx| {
                                Tooltip::text(format!("New issue in {}", col.label()), window, cx)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_task_draft.column = col;
                                this.open_new_task_bar(window, cx);
                                cx.stop_propagation();
                            })),
                        )
                    })
                    .into_any_element(),
            );

            if is_collapsed {
                continue;
            }

            // Crisp 38px Linear-Style Horizontal Rows
            for task in group.tasks {
                let task_id = task.id;
                let task_key = task_id.as_u64_pair().0;
                let scoped_key = scoped_task_key(pane_key, task_key);
                let row_group = SharedString::from(format!("kb-list-row-grp-{scoped_key}"));
                let is_selected = selected_task_id == Some(task_id);
                let is_focused = self.focused_task_id == Some(task_id);
                let linked_pane = task.linked_pane_id;
                let linked_running =
                    linked_pane.is_some_and(|pid| self.running_panes.contains(&pid));
                let key_str = task
                    .external
                    .as_ref()
                    .map(|e| e.key.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .unwrap_or_else(|| "LOCAL".to_string());
                let all_labels = task.all_labels();
                let project_cycle = task.external.as_ref().and_then(|e| {
                    e.project_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|p| truncate_chars(p, 14))
                        .or_else(|| format_cycle_short(e))
                });
                let (local_done, local_total) = task.subtask_progress();
                let sub_prog = if local_total > 0 {
                    Some((local_done, local_total))
                } else {
                    task.external.as_ref().and_then(|e| {
                        (e.sub_issue_count > 0)
                            .then_some((e.sub_issue_done_count as usize, e.sub_issue_count as usize))
                    })
                };
                let estimate = task.effective_estimate();
                let due_date = task.effective_due_date().map(str::to_string);
                let overdue = task.is_overdue(today_ymd);
                let age = format_relative_age(task.effective_updated_ms(), now_ms);
                let ext_url = task
                    .external
                    .as_ref()
                    .map(|e| e.url.clone())
                    .filter(|u| !u.trim().is_empty());

                let row_bg = if is_selected {
                    bt.element_active
                } else if is_focused {
                    bt.accent.opacity(0.08)
                } else {
                    bt.bg
                };

                list_children.push(
                    div()
                        .id(("kb-list-row", scoped_key))
                        .group(row_group.clone())
                        .relative()
                        .w_full()
                        .h(px(38.0))
                        .px(px(14.0))
                        .bg(row_bg)
                        .border_b_1()
                        .border_color(if is_focused {
                            bt.accent.opacity(0.55)
                        } else {
                            bt.border_faint
                        })
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .cursor_pointer()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.open_task_detail(task_id, cx);
                        }))
                        .on_secondary_press(cx.listener(move |this, position, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.open_task_context_menu(task_id, *position, window, cx);
                            cx.stop_propagation();
                        }))
                        // Priority icon (clickable)
                        .child(
                            div()
                                .id(("kb-list-prio", scoped_key))
                                .p(px(2.0))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .flex_none()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cycle_priority(task_id, cx);
                                    cx.stop_propagation();
                                }))
                                .child(render_priority_icon(task.priority, bt)),
                        )
                        // Key (mono 72px)
                        .child(
                            div()
                                .w(px(72.0))
                                .flex_none()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(if task.external.is_some() {
                                    bt.text_muted
                                } else {
                                    bt.text_faint
                                })
                                .truncate()
                                .child(key_str),
                        )
                        // Status dot when not grouped by Status
                        .when(self.group_by != KanbanGroupBy::Status, |row| {
                            row.child(status_dot(column_dot_color(task.column, bt)))
                        })
                        // Active agent indicator if linked
                        .when(linked_pane.is_some(), |row| {
                            row.child(if linked_running {
                                mini_gradient_spinner(
                                    SharedString::from(format!("kb-list-spin-{scoped_key}")),
                                    2.0,
                                    Painter::of(cx),
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                status_dot(bt.accent).into_any_element()
                            })
                        })
                        // Title (flex_1 truncate)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .truncate()
                                .child(task.title.clone()),
                        )
                        // Colored Labels (max 2)
                        .when(!all_labels.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(all_labels.iter().take(2).enumerate().map(
                                        |(li, lbl)| {
                                            let pill_color = label_pill_color(task, lbl, bt);
                                            let lbl_click = lbl.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "kb-list-lbl-{scoped_key}-{li}"
                                                )))
                                                .px(px(5.5))
                                                .py(px(1.5))
                                                .rounded(px(4.5))
                                                .bg(pill_color.opacity(0.14))
                                                .border_1()
                                                .border_color(pill_color.opacity(0.3))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .gap(px(3.5))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    toggle_ci_string(
                                                        &mut this.filter_query.labels,
                                                        &lbl_click,
                                                    );
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }))
                                                .child(
                                                    div()
                                                        .size(px(4.5))
                                                        .rounded_full()
                                                        .bg(pill_color),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(bt.text)
                                                        .child(truncate_chars(lbl, 12)),
                                                )
                                        },
                                    )),
                            )
                        })
                        // Project / Cycle
                        .when_some(project_cycle, |row, pc| {
                            row.child(
                                div()
                                    .flex_none()
                                    .px(px(5.5))
                                    .py(px(1.5))
                                    .rounded(px(4.5))
                                    .bg(bt.ink(0.05))
                                    .text_size(px(10.0))
                                    .text_color(bt.text_muted)
                                    .child(pc),
                            )
                        })
                        // Sub-issues
                        .when_some(sub_prog, |row, (done, total)| {
                            row.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(if done == total {
                                        bt.success
                                    } else {
                                        bt.text_faint
                                    })
                                    .child(format!("{done}/{total}")),
                            )
                        })
                        // Estimate
                        .when_some(estimate, |row, est| {
                            row.child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.text_faint)
                                    .child(format_estimate(est)),
                            )
                        })
                        // Due Date
                        .when_some(due_date, |row, due| {
                            row.child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(if overdue { bt.danger } else { bt.text_muted })
                                    .child(format_due_short(&due)),
                            )
                        })
                        // Assignee Avatar + Name (128px)
                        .child(
                            div()
                                .w(px(128.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .overflow_hidden()
                                .child(if let Some(a) = task.effective_assignee() {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .child(render_avatar(a, 18.0, bt))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(bt.text_muted)
                                                .truncate()
                                                .child(a.to_string()),
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(render_unassigned_avatar(18.0, bt))
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(bt.text_faint)
                                                .child("Unassigned"),
                                        )
                                        .into_any_element()
                                }),
                        )
                        // Updated Age
                        .child(
                            div()
                                .w(px(32.0))
                                .flex_none()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(age),
                        )
                        // Hover-only micro actions
                        .child(
                            div()
                                .absolute()
                                .right(px(10.0))
                                .px(px(4.0))
                                .py(px(2.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.surface_overlay.opacity(0.96))
                                .border_1()
                                .border_color(bt.border)
                                .shadow(content_shadows())
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .opacity(0.0)
                                .group_hover(row_group, |s| s.opacity(1.0))
                                .child(
                                    kb_icon_btn(
                                        ("kb-list-act-agent", scoped_key),
                                        if linked_pane.is_some() {
                                            glyph::Terminal
                                        } else {
                                            glyph::Sparkles
                                        },
                                        false,
                                        bt,
                                    )
                                    .size(px(20.0))
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            if linked_pane.is_some() {
                                                "Focus Agent Pane"
                                            } else {
                                                "Launch Agent"
                                            },
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(pid) = linked_pane {
                                            cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                                        } else {
                                            this.dispatch_task(task_id, cx);
                                        }
                                        cx.stop_propagation();
                                    })),
                                )
                                .child(
                                    kb_icon_btn(
                                        ("kb-list-act-wt", scoped_key),
                                        glyph::GitBranch,
                                        false,
                                        bt,
                                    )
                                    .size(px(20.0))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Solve in Worktree", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.solve_ticket_in_worktree(task_id, cx);
                                        cx.stop_propagation();
                                    })),
                                )
                                .when_some(ext_url, |strip, url| {
                                    strip.child(
                                        kb_icon_btn(
                                            ("kb-list-act-ext", scoped_key),
                                            glyph::ExternalLink,
                                            false,
                                            bt,
                                        )
                                        .size(px(20.0))
                                        .tooltip(|window, cx| {
                                            Tooltip::text("Open in Issue Tracker", window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_issue_url(&url, cx);
                                            cx.stop_propagation();
                                        })),
                                    )
                                }),
                        )
                        .into_any_element(),
                );
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("kb-list-vp-{pane_key}")),
                    div()
                        .id(("kb-list-scroll", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .children(list_children),
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.list_scroll_handle),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Empty Board Onboarding State
    // -----------------------------------------------------------------------

    fn render_empty_onboarding(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .w(px(420.0))
                    .max_w(relative(0.95))
                    .p(px(24.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.surface)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .size(px(40.0))
                            .rounded(px(10.0))
                            .bg(bt.accent.opacity(0.14))
                            .border_1()
                            .border_color(bt.accent.opacity(0.32))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                bicons::icon(glyph::SquareKanban)
                                    .size(px(20.0))
                                    .text_color(bt.accent),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child(format!("No issues in {} yet", self.space_name)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .line_height(px(17.5))
                                    .text_color(bt.text_muted)
                                    .child("Create local issues or connect Linear / Jira to triage tickets, track assignees, and dispatch Coding Agents."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                bt.button("+ Create First Task", ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(("kb-empty-create", pane_key))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_task_bar(window, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                            .child(
                                bt.button("Connect Linear / Jira", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(("kb-empty-sync", pane_key))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_sync_settings_drawer(cx);
                                        cx.stop_propagation();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Always-Overlay Slide-Over Issue Inspector Drawer (Auto-Saving!)
    // -----------------------------------------------------------------------

    fn render_task_detail_drawer(
        &self,
        pane_key: u64,
        detail: &TaskDetailState,
        today_ymd: &str,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(task) = self.tasks.iter().find(|t| t.id == detail.task_id) else {
            return div().into_any_element();
        };
        let task_id = task.id;
        let task_key = task_id.as_u64_pair().0;
        let scoped_key = scoped_task_key(pane_key, task_key);
        let linked_pane = task.linked_pane_id;
        let linked_running = linked_pane.is_some_and(|pid| self.running_panes.contains(&pid));
        let linked_backend = task.linked_backend.unwrap_or(self.selected_backend);
        let hover_bg = bt.element_hover;

        let field_label = |label: &str| {
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_faint)
                .child(popover::tracked_upper(label))
        };

        // Status selector (commits & pushes immediately)
        let mut status_group = bt.control_group().items_center().self_start();
        for col in TaskColumn::ALL.iter().copied() {
            let active = task.column == col;
            status_group = status_group.child(
                div()
                    .id(SharedString::from(format!(
                        "kb-detail-col-{pane_key}-{task_key}-{col:?}"
                    )))
                    .h(px(22.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_task(task_id, col, cx);
                        cx.stop_propagation();
                    }))
                    .child(status_dot(column_dot_color(col, bt)))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(col.label()),
                    ),
            );
        }

        // Priority selector (5-tier, commits & pushes immediately)
        let mut prio_group = bt.control_group().items_center().self_start();
        for prio in TaskPriority::ALL {
            let active = task.priority == prio;
            prio_group = prio_group.child(
                div()
                    .id(SharedString::from(format!(
                        "kb-detail-prio-{pane_key}-{task_key}-{prio:?}"
                    )))
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_task_priority(task_id, prio, cx);
                        cx.stop_propagation();
                    }))
                    .child(render_priority_icon(prio, bt))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(prio.short_label()),
                    ),
            );
        }

        // Inline Assignee picker (Unassigned, Me, known_members, existing assignees, custom input)
        let current_assignee = task.effective_assignee().map(str::to_string);
        let viewer = active_viewer(&self.sync_config).cloned();
        let mut candidate_members: Vec<(String, Option<String>, Option<String>)> = Vec::new();
        let mut seen_names: HashSet<String> = HashSet::new();
        if let Some(v) = &viewer {
            let vname = viewer_display_label(v);
            if seen_names.insert(vname.to_ascii_lowercase()) {
                candidate_members.push((
                    vname,
                    (!v.id.trim().is_empty()).then(|| v.id.clone()),
                    v.email.clone(),
                ));
            }
        }
        for m in &self.sync_config.known_members {
            let mname = if !m.name.trim().is_empty() {
                m.name.trim().to_string()
            } else {
                m.display_name.trim().to_string()
            };
            if !mname.is_empty() && seen_names.insert(mname.to_ascii_lowercase()) {
                candidate_members.push((
                    mname,
                    (!m.id.trim().is_empty()).then(|| m.id.clone()),
                    m.email.clone(),
                ));
            }
        }
        for t in &self.tasks {
            if let Some(a) = t.effective_assignee()
                && seen_names.insert(a.to_ascii_lowercase())
            {
                let aid = t.external.as_ref().and_then(|e| e.assignee_id.clone());
                let aemail = t.external.as_ref().and_then(|e| e.assignee_email.clone());
                candidate_members.push((a.to_string(), aid, aemail));
            }
        }

        let assignee_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(field_label("Assignee"))
            .child(
                div()
                    .id(("kb-detail-assignee-toggle", scoped_key))
                    .w_full()
                    .h(px(30.0))
                    .px(px(9.0))
                    .rounded(px(BezelTheme::button_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(if detail.assignee_picker_open {
                        bt.accent
                    } else {
                        bt.border
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer {
                            state.assignee_picker_open = !state.assignee_picker_open;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(if let Some(ref a) = current_assignee {
                                render_avatar(a, 18.0, bt)
                            } else {
                                render_unassigned_avatar(18.0, bt)
                            })
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if current_assignee.is_some() {
                                        bt.text
                                    } else {
                                        bt.text_faint
                                    })
                                    .truncate()
                                    .child(
                                        current_assignee
                                            .clone()
                                            .unwrap_or_else(|| "Unassigned".to_string()),
                                    ),
                            ),
                    )
                    .child(
                        bicons::icon(if detail.assignee_picker_open {
                            glyph::ChevronUp
                        } else {
                            glyph::ChevronDown
                        })
                        .size(px(11.5))
                        .text_color(bt.text_faint),
                    ),
            )
            .when(detail.assignee_picker_open, |el| {
                el.child(
                    div()
                        .w_full()
                        .p(px(6.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_strong)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        // Unassigned option
                        .child(
                            div()
                                .id(("kb-detail-assign-none", scoped_key))
                                .w_full()
                                .h(px(26.0))
                                .px(px(7.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .when(current_assignee.is_none(), |r| r.bg(bt.element_active))
                                .when(current_assignee.is_some(), |r| {
                                    r.hover(move |s| s.bg(hover_bg))
                                })
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_task_assignee(task_id, None, None, None, cx);
                                    if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer
                                    {
                                        state.assignee_picker_open = false;
                                    }
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(render_unassigned_avatar(16.0, bt))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(bt.text_muted)
                                                .child("Unassigned"),
                                        ),
                                )
                                .when(current_assignee.is_none(), |r| {
                                    r.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(11.0))
                                            .text_color(bt.accent),
                                    )
                                }),
                        )
                        // Known members & assignees
                        .children(candidate_members.into_iter().take(12).enumerate().map(
                            |(mi, (mname, mid, memail))| {
                                let is_cur = current_assignee
                                    .as_deref()
                                    .is_some_and(|c| c.eq_ignore_ascii_case(&mname));
                                let mname_click = mname.clone();
                                div()
                                    .id(SharedString::from(format!(
                                        "kb-detail-assign-mem-{scoped_key}-{mi}"
                                    )))
                                    .w_full()
                                    .h(px(26.0))
                                    .px(px(7.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .when(is_cur, |r| r.bg(bt.element_active))
                                    .when(!is_cur, |r| r.hover(move |s| s.bg(hover_bg)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_task_assignee(
                                            task_id,
                                            Some(mname_click.clone()),
                                            mid.clone(),
                                            memail.clone(),
                                            cx,
                                        );
                                        if let ActiveDrawer::TaskDetail(state) =
                                            &mut this.active_drawer
                                        {
                                            state.assignee_picker_open = false;
                                        }
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(7.0))
                                            .min_w_0()
                                            .child(render_avatar(&mname, 16.0, bt))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(mname),
                                            ),
                                    )
                                    .when(is_cur, |r| {
                                        r.child(
                                            bicons::icon(glyph::Check)
                                                .size(px(11.0))
                                                .text_color(bt.accent),
                                        )
                                    })
                            },
                        ))
                        // Custom assignee input
                        .child(
                            div()
                                .mt(px(3.0))
                                .w_full()
                                .h(px(26.0))
                                .px(px(7.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .child(self.detail_assignee_input.clone()),
                        ),
                )
            });

        // Linear / Jira Structured Metadata Grid (when synced)
        let metadata_section: Option<AnyElement> = task.external.as_ref().map(|ext| {
            let mut meta_rows: Vec<(String, AnyElement)> = Vec::new();
            if let Some(team) = ext
                .team_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(ext.team_key.as_deref().filter(|s| !s.trim().is_empty()))
            {
                meta_rows.push((
                    "Team".to_string(),
                    div()
                        .text_size(px(11.5))
                        .text_color(bt.text)
                        .child(team.to_string())
                        .into_any_element(),
                ));
            }
            if let Some(proj) = ext.project_name.as_deref().filter(|s| !s.trim().is_empty()) {
                let p_dot = ext
                    .project_color
                    .as_deref()
                    .and_then(parse_hex_color)
                    .unwrap_or(bt.accent);
                meta_rows.push((
                    "Project".to_string(),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(status_dot(p_dot))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .truncate()
                                .child(proj.to_string()),
                        )
                        .into_any_element(),
                ));
            }
            if let Some(cyc) = format_cycle_short(ext) {
                meta_rows.push((
                    "Cycle".to_string(),
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text)
                        .child(cyc)
                        .into_any_element(),
                ));
            }
            if !ext.remote_status.trim().is_empty() {
                let st_dot = ext
                    .remote_state_color
                    .as_deref()
                    .and_then(parse_hex_color)
                    .unwrap_or(bt.text_muted);
                meta_rows.push((
                    "Remote State".to_string(),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(status_dot(st_dot))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .child(ext.remote_status.clone()),
                        )
                        .into_any_element(),
                ));
            }
            if let Some(creator) = ext.creator.as_deref().filter(|s| !s.trim().is_empty()) {
                meta_rows.push((
                    "Creator".to_string(),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(render_avatar(creator, 15.0, bt))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(creator.to_string()),
                        )
                        .into_any_element(),
                ));
            }
            if let Some(est) = task.effective_estimate() {
                meta_rows.push((
                    "Estimate".to_string(),
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text)
                        .child(format_estimate(est))
                        .into_any_element(),
                ));
            }
            if let Some(due) = task.effective_due_date() {
                let overdue = task.is_overdue(today_ymd);
                meta_rows.push((
                    "Due Date".to_string(),
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(if overdue { bt.danger } else { bt.text })
                        .child(if overdue {
                            format!("{} (Overdue)", format_due_short(due))
                        } else {
                            format_due_short(due)
                        })
                        .into_any_element(),
                ));
            }
            if let Some(parent) = ext.parent_key.as_deref().filter(|s| !s.trim().is_empty()) {
                meta_rows.push((
                    "Parent".to_string(),
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .child(parent.to_string())
                        .into_any_element(),
                ));
            }
            if ext.comment_count > 0 {
                meta_rows.push((
                    "Comments".to_string(),
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .child(format_comment_count(ext.comment_count))
                        .into_any_element(),
                ));
            }
            let branch_row = ext
                .branch_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            div()
                .w_full()
                .p(px(10.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(field_label(&format!("{} Metadata", ext.provider.label())))
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child(ext.key.clone()),
                        ),
                )
                .children(meta_rows.into_iter().map(|(k, v)| {
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .flex_none()
                                .child(k),
                        )
                        .child(div().min_w_0().child(v))
                }))
                .when_some(branch_row, |card, branch| {
                    let branch_copy = branch.clone();
                    card.child(
                        div()
                            .w_full()
                            .pt(px(4.0))
                            .border_t_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .min_w_0()
                                    .child(
                                        bicons::icon(glyph::GitBranch)
                                            .size(px(11.0))
                                            .text_color(bt.text_faint),
                                    )
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_muted)
                                            .truncate()
                                            .child(branch),
                                    ),
                            )
                            .child(
                                kb_icon_btn(
                                    ("kb-detail-copy-branch", scoped_key),
                                    glyph::Copy,
                                    false,
                                    bt,
                                )
                                .size(px(20.0))
                                .tooltip(|window, cx| Tooltip::text("Copy Git Branch", window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_with_banner(
                                        branch_copy.clone(),
                                        format!("Copied branch '{branch_copy}'."),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })),
                            ),
                    )
                })
                .into_any_element()
        });

        // Labels section (real colored pills + inline add + quick suggestions)
        let all_labels = task.all_labels();
        let local_labels = task.labels.clone();
        let labels_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(field_label("Labels"))
            .when(!all_labels.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(all_labels.iter().enumerate().map(|(li, lbl)| {
                            let is_local = local_labels
                                .iter()
                                .any(|l| l.eq_ignore_ascii_case(lbl));
                            let pill_color = label_pill_color(task, lbl, bt);
                            let lbl_rem = lbl.clone();
                            div()
                                .px(px(6.5))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(pill_color.opacity(0.14))
                                .border_1()
                                .border_color(pill_color.opacity(0.32))
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .child(div().size(px(5.0)).rounded_full().bg(pill_color))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(bt.text)
                                        .child(lbl.clone()),
                                )
                                .when(is_local, |pill| {
                                    pill.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "kb-detail-lbl-rm-{scoped_key}-{li}"
                                            )))
                                            .size(px(14.0))
                                            .rounded(px(3.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.remove_local_label(task_id, &lbl_rem, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                bicons::icon(glyph::X)
                                                    .size(px(9.0))
                                                    .text_color(bt.text_faint),
                                            ),
                                    )
                                })
                        })),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(self.detail_label_input.clone()),
                    )
                    .child(
                        bt.button("Add", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("kb-detail-lbl-add", scoped_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_label_from_input(cx);
                                cx.stop_propagation();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .children(QUICK_LABEL_SUGGESTIONS.iter().copied().map(|sugg| {
                        let already = all_labels.iter().any(|l| l.eq_ignore_ascii_case(sugg));
                        div()
                            .id(SharedString::from(format!(
                                "kb-detail-lbl-sugg-{scoped_key}-{sugg}"
                            )))
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(bt.ink(0.04))
                            .border_1()
                            .border_color(bt.border_faint)
                            .when(!already, |el| el.hover(move |s| s.bg(hover_bg)).cursor_pointer())
                            .when(already, |el| el.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !already {
                                    this.add_label_to_task(task_id, sugg, cx);
                                }
                                cx.stop_propagation();
                            }))
                            .text_size(px(10.0))
                            .text_color(bt.text_muted)
                            .child(format!("+ {sugg}"))
                    })),
            );

        // Subtasks & Linear sub-issue counter
        let (sub_done, sub_total) = task.subtask_progress();
        let remote_sub_info = task.external.as_ref().and_then(|e| {
            (e.sub_issue_count > 0).then_some((e.sub_issue_done_count, e.sub_issue_count))
        });
        let subtasks_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(field_label("Subtasks"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when_some(remote_sub_info, |el, (rd, rt)| {
                                el.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(bt.accent)
                                        .child(format!("Linear sub-issues: {rd}/{rt}")),
                                )
                            })
                            .when(sub_total > 0, |el| {
                                el.child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(if sub_done == sub_total {
                                            bt.success
                                        } else {
                                            bt.text_faint
                                        })
                                        .child(format!("{sub_done}/{sub_total}")),
                                )
                            }),
                    ),
            )
            .children(task.subtasks.iter().map(|sub| {
                let sub_id = sub.id;
                let sub_key = sub_id.as_u64_pair().0;
                let done = sub.done;
                div()
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(("kb-sub-toggle", scoped_task_key(pane_key, sub_key)))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_subtask(task_id, sub_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                div()
                                    .size(px(14.0))
                                    .rounded(px(3.5))
                                    .border_1()
                                    .border_color(if done { bt.success } else { bt.border_strong })
                                    .bg(if done { bt.success } else { bt.input_bg })
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(done, |el| {
                                        el.child(
                                            bicons::icon(glyph::Check)
                                                .size(px(9.5))
                                                .text_color(bt.on_accent),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(if done { bt.text_faint } else { bt.text })
                                    .when(done, |el| el.line_through())
                                    .truncate()
                                    .child(sub.title.clone()),
                            ),
                    )
                    .child(
                        kb_icon_btn(
                            ("kb-sub-rm", scoped_task_key(pane_key, sub_key)),
                            glyph::X,
                            false,
                            bt,
                        )
                        .size(px(18.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_subtask(task_id, sub_id, cx);
                            cx.stop_propagation();
                        })),
                    )
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(self.detail_subtask_input.clone()),
                    )
                    .child(
                        bt.button("Add", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("kb-detail-sub-add", scoped_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_subtask_from_input(cx);
                                cx.stop_propagation();
                            })),
                    ),
            );

        // Description Edit | Preview toggle + MarkdownView
        let desc_tab = detail.desc_tab;
        let desc_switcher = bt
            .control_group()
            .items_center()
            .child(
                div()
                    .id(("kb-desc-tab-edit", scoped_key))
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(desc_tab == DescriptionTab::Edit, |el| {
                        el.bg(bt.element_active)
                    })
                    .when(desc_tab != DescriptionTab::Edit, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer {
                            state.desc_tab = DescriptionTab::Edit;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::Pencil)
                            .size(px(10.0))
                            .text_color(if desc_tab == DescriptionTab::Edit {
                                bt.text
                            } else {
                                bt.text_muted
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if desc_tab == DescriptionTab::Edit {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .child("Edit"),
                    ),
            )
            .child(
                div()
                    .id(("kb-desc-tab-preview", scoped_key))
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(desc_tab == DescriptionTab::Preview, |el| {
                        el.bg(bt.element_active)
                    })
                    .when(desc_tab != DescriptionTab::Preview, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let ActiveDrawer::TaskDetail(state) = &mut this.active_drawer {
                            state.desc_tab = DescriptionTab::Preview;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::Eye)
                            .size(px(10.0))
                            .text_color(if desc_tab == DescriptionTab::Preview {
                                bt.text
                            } else {
                                bt.text_muted
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if desc_tab == DescriptionTab::Preview {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .child("Preview"),
                    ),
            );

        let desc_content: AnyElement = match desc_tab {
            DescriptionTab::Edit => div()
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(bt.input_bg)
                .border_1()
                .border_color(bt.border)
                .child(self.detail_desc_input.clone())
                .into_any_element(),
            DescriptionTab::Preview => {
                if task.description.trim().is_empty() {
                    div()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_faint)
                        .text_size(px(12.0))
                        .text_color(bt.text_faint)
                        .child("No description. Switch to Edit to add context.")
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_faint)
                        .child(MarkdownView::new(scoped_key, task.description.clone()))
                        .into_any_element()
                }
            }
        };

        let ext_url = task
            .external
            .as_ref()
            .map(|e| e.url.clone())
            .filter(|u| !u.trim().is_empty());
        let header_key = task
            .external
            .as_ref()
            .map(|e| e.key.clone())
            .filter(|k| !k.trim().is_empty())
            .unwrap_or_else(|| "Local Issue".to_string());

        div()
            .w_full()
            .h_full()
            .bg(bt.surface_overlay)
            .border_l_1()
            .border_color(bt.border)
            .font_family(bt.font_sans.clone())
            .flex()
            .flex_col()
            // Inspector Header
            .child(
                div()
                    .h(px(BezelTheme::TITLEBAR_HEIGHT))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .min_w_0()
                            .child(render_priority_icon(task.priority, bt))
                            .child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(header_key),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if detail.pending_remote_text_push {
                                        bt.accent
                                    } else {
                                        bt.text_faint
                                    })
                                    .child(if detail.pending_remote_text_push {
                                        "Syncing…"
                                    } else {
                                        "Auto-saved"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_none()
                            .child(
                                kb_icon_btn(
                                    ("kb-detail-copy-prompt", scoped_key),
                                    glyph::Copy,
                                    false,
                                    bt,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::text("Copy Agent Prompt", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_task_prompt(task_id, cx);
                                    cx.stop_propagation();
                                })),
                            )
                            .child(popover::kbd_hint(bt, "Esc"))
                            .child(
                                kb_icon_btn(("kb-detail-close", scoped_key), glyph::X, false, bt)
                                    .tooltip(|window, cx| Tooltip::text("Close Inspector", window, cx))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_drawer(window, cx);
                                        cx.stop_propagation();
                                    })),
                            ),
                    ),
            )
            // Scrollable Inspector Body
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("kb-detail-vp-{pane_key}-{task_key}")),
                    div()
                        .id(("kb-detail-body", scoped_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(13.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(field_label("Title"))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(34.0))
                                        .px(px(10.0))
                                        .rounded(px(BezelTheme::button_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.detail_title_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(field_label("Status"))
                                .child(status_group),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(field_label("Priority"))
                                .child(prio_group),
                        )
                        .child(assignee_section)
                        .when_some(metadata_section, |el, meta| el.child(meta))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(field_label("Description"))
                                        .child(desc_switcher),
                                )
                                .child(desc_content),
                        )
                        .child(labels_section)
                        .child(subtasks_section)
                        .when_some(linked_pane, |el, pid| {
                            el.child(
                                div()
                                    .w_full()
                                    .p(px(10.0))
                                    .rounded(px(BezelTheme::button_radius()))
                                    .bg(bt.surface_card)
                                    .border_1()
                                    .border_color(if linked_running { bt.busy } else { bt.border })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(if linked_running {
                                                mini_gradient_spinner(
                                                    SharedString::from(format!(
                                                        "kb-detail-spin-{scoped_key}"
                                                    )),
                                                    2.0,
                                                    Painter::of(cx),
                                                    cx,
                                                )
                                                .into_any_element()
                                            } else {
                                                status_dot(bt.accent).into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(bt.text)
                                                    .child(if linked_running {
                                                        format!(
                                                            "{} working ({})",
                                                            linked_backend.short_label(),
                                                            format_short_pane_id(pid)
                                                        )
                                                    } else {
                                                        format!(
                                                            "Linked to {} ({})",
                                                            linked_backend.short_label(),
                                                            format_short_pane_id(pid)
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        bt.button("Focus", ButtonStyle::Secondary, None)
                                            .control_size(ControlSize::Small)
                                            .id(("kb-detail-focus-pane", scoped_key))
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                                                cx.stop_propagation();
                                            })),
                                    ),
                            )
                        }),
                    Axis::Vertical,
                )
                .fill(),
            )
            // Inspector Bottom Action Bar
            .child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(11.0))
                    .bg(bt.band)
                    .border_t_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .flex_none()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bt.button(
                                    if linked_pane.is_some() {
                                        "Focus Agent"
                                    } else {
                                        "Launch Agent"
                                    },
                                    ButtonStyle::Prominent,
                                    None,
                                )
                                .control_size(ControlSize::Small)
                                .id(("kb-detail-launch-agent", scoped_key))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(pid) = linked_pane {
                                        cx.emit(KanbanViewEvent::FocusLinkedPane(pid));
                                    } else {
                                        this.dispatch_task(task_id, cx);
                                    }
                                    cx.stop_propagation();
                                })),
                            )
                            .child(
                                bt.button("Solve in Worktree", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(("kb-detail-solve-wt", scoped_key))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.solve_ticket_in_worktree(task_id, cx);
                                        cx.stop_propagation();
                                    })),
                            )
                            .when_some(ext_url.clone(), |bar, url| {
                                let url_open = url.clone();
                                let url_copy = url;
                                bar.child(
                                    kb_icon_btn(
                                        ("kb-detail-open-ext", scoped_key),
                                        glyph::ExternalLink,
                                        false,
                                        bt,
                                    )
                                    .size(px(24.0))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Open in Linear / Jira", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_issue_url(&url_open, cx);
                                        cx.stop_propagation();
                                    })),
                                )
                                .child(
                                    kb_icon_btn(
                                        ("kb-detail-copy-link", scoped_key),
                                        glyph::Link,
                                        false,
                                        bt,
                                    )
                                    .size(px(24.0))
                                    .tooltip(|window, cx| Tooltip::text("Copy Issue Link", window, cx))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_banner(
                                            url_copy.clone(),
                                            "Copied issue link to clipboard.".to_string(),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    })),
                                )
                            }),
                    )
                    .child(if task.external.is_none() && detail.confirming_delete {
                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(BezelTheme::button_radius()))
                            .bg(bt.danger.opacity(0.08))
                            .border_1()
                            .border_color(bt.danger.opacity(0.28))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.danger_muted)
                                    .child("Delete this issue?"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("Cancel", ButtonStyle::Ghost, None)
                                            .control_size(ControlSize::Small)
                                            .id(("kb-detail-del-cancel", scoped_key))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let ActiveDrawer::TaskDetail(state) =
                                                    &mut this.active_drawer
                                                {
                                                    state.confirming_delete = false;
                                                    cx.notify();
                                                }
                                                cx.stop_propagation();
                                            })),
                                    )
                                    .child(
                                        bt.button("Delete", ButtonStyle::Destructive, None)
                                            .control_size(ControlSize::Small)
                                            .id(("kb-detail-del-confirm", scoped_key))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.delete_task(task_id, window, cx);
                                                cx.stop_propagation();
                                            })),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .children(task.external.is_none().then(|| {
                                div()
                                    .id(("kb-detail-del-start", scoped_key))
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .hover(move |s| s.bg(hover_bg))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let ActiveDrawer::TaskDetail(state) =
                                            &mut this.active_drawer
                                        {
                                            state.confirming_delete = true;
                                            cx.notify();
                                        }
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(11.5))
                                            .text_color(bt.danger_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(bt.danger_muted)
                                            .child("Delete"),
                                    )
                            }))
                            .when(linked_pane.is_some(), |el| {
                                el.child(
                                    bt.button("Re-dispatch", ButtonStyle::Ghost, None)
                                        .control_size(ControlSize::Small)
                                        .id(("kb-detail-redispatch", scoped_key))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.dispatch_task(task_id, cx);
                                            cx.stop_propagation();
                                        })),
                                )
                            })
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Always-Overlay Slide-Over Sync Settings Drawer
    // -----------------------------------------------------------------------

    fn render_sync_settings_drawer(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_pull = self.sync_queue.active_pull_provider();
        let linear_pulling = active_pull == Some(IssueSyncProvider::Linear);
        let jira_pulling = active_pull == Some(IssueSyncProvider::Jira);
        let pending_ops = self.sync_queue.pending_count();
        let linear_viewer = self.sync_config.linear_viewer.as_ref();

        let field_group = |label: &str, input: Entity<TextInput>| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_faint)
                        .child(popover::tracked_upper(label)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .child(input),
                )
        };

        div()
            .w_full()
            .h_full()
            .bg(bt.surface_overlay)
            .border_l_1()
            .border_color(bt.border)
            .font_family(bt.font_sans.clone())
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(BezelTheme::TITLEBAR_HEIGHT))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                bicons::icon(glyph::SlidersHorizontal)
                                    .size(px(13.5))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Sync Settings"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(popover::kbd_hint(bt, "Esc"))
                            .child(
                                kb_icon_btn(
                                    ("kb-sync-drawer-close", pane_key),
                                    glyph::X,
                                    false,
                                    bt,
                                )
                                .tooltip(|window, cx| {
                                    Tooltip::text("Close Sync Settings", window, cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_drawer(window, cx);
                                    cx.stop_propagation();
                                })),
                            ),
                    ),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("kb-sync-vp-{pane_key}")),
                    div()
                        .id(("kb-sync-drawer-body", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        // Linear Card
                        .child(
                            div()
                                .w_full()
                                .p(px(12.0))
                                .rounded(px(BezelTheme::panel_radius()))
                                .bg(bt.surface_card)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text)
                                                .child("Linear"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(self.keychain_linear_ready, |el| {
                                                    el.child(status_dot(bt.success)).child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .text_color(bt.success)
                                                            .child("Keychain"),
                                                    )
                                                })
                                                .when(self.linear_env_ready, |el| {
                                                    el.child(status_dot(bt.accent)).child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .text_color(bt.text_muted)
                                                            .child("Env"),
                                                    )
                                                }),
                                        ),
                                )
                                // Authenticated viewer pill when connected
                                .when_some(linear_viewer, |card, viewer| {
                                    let vlabel = viewer_display_label(viewer);
                                    let detail_txt = match &viewer.email {
                                        Some(email) if !email.trim().is_empty() => {
                                            format!("Connected as {vlabel} ({email})")
                                        }
                                        _ => format!("Connected as {vlabel}"),
                                    };
                                    card.child(
                                        div()
                                            .w_full()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(BezelTheme::control_radius()))
                                            .bg(bt.success.opacity(0.1))
                                            .border_1()
                                            .border_color(bt.success.opacity(0.28))
                                            .flex()
                                            .items_center()
                                            .gap(px(7.0))
                                            .child(render_avatar(&vlabel, 18.0, bt))
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(bt.success_muted)
                                                    .truncate()
                                                    .child(detail_txt),
                                            ),
                                    )
                                })
                                .child(field_group("Personal API Key", self.linear_key_input.clone()))
                                .child(field_group(
                                    "Team Key (optional)",
                                    self.linear_team_input.clone(),
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .p(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.ink(0.03))
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.text_muted)
                                                .child("Quick Setup (2 steps):"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .line_height(px(15.0))
                                                .text_color(bt.text_faint)
                                                .child("1. Linear → Settings → Security & Access → Personal API Keys"),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .line_height(px(15.0))
                                                .text_color(bt.text_faint)
                                                .child("2. Paste key above and press Enter to save & pull."),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            bt.button(
                                                if linear_pulling {
                                                    "Syncing Linear…"
                                                } else {
                                                    "Pull Linear Now"
                                                },
                                                ButtonStyle::Prominent,
                                                None,
                                            )
                                            .control_size(ControlSize::Small)
                                            .id(("kb-drawer-sync-lin", pane_key))
                                            .when(linear_pulling, |el| el.opacity(0.5))
                                            .when(!linear_pulling, |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    this.pull_from_provider(
                                                        IssueSyncProvider::Linear,
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }))
                                            }),
                                        )
                                        .when(linear_pulling, |row| {
                                            row.child(mini_gradient_spinner(
                                                SharedString::from(format!(
                                                    "kb-sync-lin-spin-{pane_key}"
                                                )),
                                                2.0,
                                                Painter::of(cx),
                                                cx,
                                            ))
                                        }),
                                ),
                        )
                        // Jira Card
                        .child(
                            div()
                                .w_full()
                                .p(px(12.0))
                                .rounded(px(BezelTheme::panel_radius()))
                                .bg(bt.surface_card)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text)
                                                .child("Jira"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(self.keychain_jira_ready, |el| {
                                                    el.child(status_dot(bt.success)).child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .text_color(bt.success)
                                                            .child("Keychain"),
                                                    )
                                                })
                                                .when(self.jira_env_ready, |el| {
                                                    el.child(status_dot(bt.accent)).child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .text_color(bt.text_muted)
                                                            .child("Env"),
                                                    )
                                                }),
                                        ),
                                )
                                .child(field_group("Base URL", self.jira_url_input.clone()))
                                .child(field_group("Email", self.jira_email_input.clone()))
                                .child(field_group("API Token", self.jira_token_input.clone()))
                                .child(field_group(
                                    "Project Key (optional)",
                                    self.jira_project_input.clone(),
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            bt.button(
                                                if jira_pulling {
                                                    "Syncing Jira…"
                                                } else {
                                                    "Pull Jira Now"
                                                },
                                                ButtonStyle::Secondary,
                                                None,
                                            )
                                            .control_size(ControlSize::Small)
                                            .id(("kb-drawer-sync-jira", pane_key))
                                            .when(jira_pulling, |el| el.opacity(0.5))
                                            .when(!jira_pulling, |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    this.pull_from_provider(
                                                        IssueSyncProvider::Jira,
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }))
                                            }),
                                        )
                                        .when(jira_pulling, |row| {
                                            row.child(mini_gradient_spinner(
                                                SharedString::from(format!(
                                                    "kb-sync-jira-spin-{pane_key}"
                                                )),
                                                2.0,
                                                Painter::of(cx),
                                                cx,
                                            ))
                                        }),
                                ),
                        )
                        // Status / security note
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .when_some(self.sync_config.last_sync_summary.clone(), |el, summary| {
                                    el.child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text_muted)
                                            .child(format!("Last sync: {summary}")),
                                    )
                                })
                                .when(self.sync_queue.is_busy(), |el| {
                                    el.child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(bt.accent)
                                            .child(if pending_ops > 0 {
                                                format!("Sync active ({pending_ops} queued)")
                                            } else {
                                                "Sync in progress…".to_string()
                                            }),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .line_height(px(16.0))
                                        .text_color(bt.text_faint)
                                        .child("Secrets are stored in macOS Keychain per Space ID and never written to session files. Moving or editing synced cards pushes updates back sequentially."),
                                ),
                        ),
                    Axis::Vertical,
                )
                .fill(),
            )
            .child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(11.0))
                    .bg(bt.band)
                    .border_t_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_end()
                    .flex_none()
                    .child(
                        bt.button("Save Config", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("kb-drawer-save", pane_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_sync_config_from_inputs(true, cx);
                                cx.stop_propagation();
                            })),
                    ),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Board View (Status Columns OR Dynamic Grouped Columns)
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn render_board_view(
        &self,
        pane_key: u64,
        filtered_tasks: Vec<&KanbanTask>,
        today_ymd: &str,
        selected_task_id: Option<TaskId>,
        is_filtering: bool,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_id = self.pane_id;
        let hover_bg = bt.element_hover;
        let manual_sort = self.sort_by == KanbanSortBy::Manual;

        let columns: Vec<AnyElement> = if self.group_by == KanbanGroupBy::Status {
            TaskColumn::ALL
                .iter()
                .copied()
                .map(|col| {
                    let col_tasks: Vec<&KanbanTask> = filtered_tasks
                        .iter()
                        .copied()
                        .filter(|t| t.column == col)
                        .collect();
                    let count = col_tasks.len();
                    let running_in_col = col_tasks
                        .iter()
                        .filter(|t| {
                            t.linked_pane_id
                                .is_some_and(|pid| self.running_panes.contains(&pid))
                        })
                        .count();

                    if self.collapsed_columns.contains(&col) {
                        return self.render_collapsed_column_rail(
                            pane_key,
                            col,
                            count,
                            running_in_col,
                            bt,
                            cx,
                        );
                    }

                    let col_idx = column_index(col);
                    let col_dot = column_dot_color(col, bt);
                    let is_drop_col = matches!(
                        &self.drop_target,
                        Some(KanbanDropTarget::StatusColumn { column, .. }) if *column == col
                    );
                    let show_end_indicator = manual_sort
                        && !col_tasks.is_empty()
                        && self.drop_target
                            == Some(KanbanDropTarget::StatusColumn {
                                column: col,
                                placement: DropPlacement::End,
                            });
                    let inline_top = self.inline_add
                        == Some(InlineAddState {
                            col,
                            at_bottom: false,
                        });
                    let inline_bottom = self.inline_add
                        == Some(InlineAddState {
                            col,
                            at_bottom: true,
                        });

                    let cards: Vec<AnyElement> = col_tasks
                        .into_iter()
                        .map(|task| {
                            self.render_task_card(
                                pane_key,
                                Some(col),
                                task,
                                today_ymd,
                                selected_task_id,
                                bt,
                                cx,
                            )
                        })
                        .collect();
                    let is_empty = cards.is_empty();

                    div()
                        .id(SharedString::from(format!("kb-col-wrap-{pane_key}-{col:?}")))
                        .flex_1()
                        .min_w(px(220.0))
                        .h_full()
                        .rounded(px(BezelTheme::panel_radius()))
                        .bg(if is_drop_col {
                            bt.drop_target
                        } else {
                            bt.surface
                        })
                        .border_1()
                        .border_color(if is_drop_col {
                            bt.accent
                        } else {
                            bt.border_faint
                        })
                        .p(px(9.0))
                        .can_drop(move |value, _, _| {
                            value
                                .downcast_ref::<DraggedKanbanCard>()
                                .is_some_and(|drag| drag.source_pane_id == pane_id)
                        })
                        .on_drag_move::<DraggedKanbanCard>(cx.listener(
                            move |this, event: &DragMoveEvent<DraggedKanbanCard>, _, cx| {
                                let drag = event.drag(cx);
                                if drag.source_pane_id != pane_id {
                                    return;
                                }
                                let drag_id = drag.task_id;
                                let pos = event.event.position;
                                let in_board = this.board_scroll_handle.bounds().contains(&pos);
                                if in_board && event.bounds.contains(&pos) {
                                    let already_targeting_card = matches!(
                                        &this.drop_target,
                                        Some(KanbanDropTarget::StatusColumn {
                                            column,
                                            placement:
                                                DropPlacement::Before(_) | DropPlacement::After(_),
                                        }) if *column == col
                                    );
                                    let allow_col_fallback = drag.source_column != col || is_empty;
                                    if !already_targeting_card && allow_col_fallback {
                                        this.update_drag_target(
                                            drag_id,
                                            Some(KanbanDropTarget::StatusColumn {
                                                column: col,
                                                placement: DropPlacement::End,
                                            }),
                                            cx,
                                        );
                                    } else if this.active_drag_task != Some(drag_id) {
                                        this.active_drag_task = Some(drag_id);
                                        cx.notify();
                                    }
                                } else if matches!(
                                    &this.drop_target,
                                    Some(KanbanDropTarget::StatusColumn { column, .. })
                                        if *column == col
                                ) {
                                    this.update_drag_target(drag_id, None, cx);
                                }
                            },
                        ))
                        .on_drop::<DraggedKanbanCard>(cx.listener(
                            move |this, drag: &DraggedKanbanCard, _, cx| {
                                if drag.source_pane_id != pane_id {
                                    return;
                                }
                                let placement =
                                    resolve_column_drop_placement(this.drop_target.as_ref(), col);
                                this.finish_status_card_drop(drag.task_id, col, placement, cx);
                                cx.stop_propagation();
                            },
                        ))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        // Column Header
                        .child(
                            div()
                                .w_full()
                                .px(px(3.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.5))
                                        .min_w_0()
                                        .child(status_dot(col_dot))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.text)
                                                .truncate()
                                                .child(col.label()),
                                        )
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_faint)
                                                .child(count.to_string()),
                                        )
                                        .when(running_in_col > 0, |row| {
                                            row.child(mini_gradient_spinner(
                                                SharedString::from(format!(
                                                    "kb-col-spin-{pane_key}-{col:?}"
                                                )),
                                                2.0,
                                                Painter::of(cx),
                                                cx,
                                            ))
                                            .child(
                                                div()
                                                    .font_family(bt.font_mono.clone())
                                                    .text_size(px(10.0))
                                                    .text_color(bt.busy)
                                                    .child(format!("{running_in_col} live")),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .flex_none()
                                        .child(
                                            kb_icon_btn(
                                                SharedString::from(format!(
                                                    "kb-col-add-{pane_key}-{col:?}"
                                                )),
                                                glyph::Plus,
                                                false,
                                                bt,
                                            )
                                            .size(px(20.0))
                                            .tooltip(move |window, cx| {
                                                Tooltip::with_keystroke(
                                                    format!("Add issue at top of {}", col.label()),
                                                    "c",
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_inline_add(col, false, window, cx);
                                                cx.stop_propagation();
                                            })),
                                        )
                                        .child(
                                            kb_icon_btn(
                                                SharedString::from(format!(
                                                    "kb-col-collapse-{pane_key}-{col:?}"
                                                )),
                                                glyph::ChevronLeft,
                                                false,
                                                bt,
                                            )
                                            .size(px(20.0))
                                            .tooltip(move |window, cx| {
                                                Tooltip::text(
                                                    format!("Collapse {}", col.label()),
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.collapse_column(col, window, cx);
                                                cx.stop_propagation();
                                            })),
                                        ),
                                ),
                        )
                        // Scrollable Column Cards
                        .child(
                            scroll::Viewport::new(
                                SharedString::from(format!("kb-col-vp-{pane_key}-{col:?}")),
                                div()
                                    .id(SharedString::from(format!("kb-col-{pane_key}-{col:?}")))
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.0))
                                    // Top inline composer when triggered from header `+`
                                    .when(inline_top, |el| {
                                        el.child(
                                            self.render_inline_column_composer(pane_key, col, bt, cx),
                                        )
                                    })
                                    .when(is_empty && !inline_top && !inline_bottom, |el| {
                                        el.child(
                                            div()
                                                .py(px(22.0))
                                                .px(px(12.0))
                                                .rounded(px(BezelTheme::button_radius()))
                                                .border_1()
                                                .border_color(if is_drop_col {
                                                    bt.accent
                                                } else {
                                                    bt.border_faint
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.5))
                                                .text_color(if is_drop_col {
                                                    bt.text
                                                } else {
                                                    bt.text_faint
                                                })
                                                .child(if is_drop_col {
                                                    "Drop issue here"
                                                } else if is_filtering {
                                                    "No matching issues"
                                                } else {
                                                    "No issues"
                                                }),
                                        )
                                    })
                                    .children(cards)
                                    .when(show_end_indicator, |el| {
                                        el.child(render_drop_indicator(bt))
                                    })
                                    // Bottom inline composer right where `+ Add issue` was clicked
                                    .when(inline_bottom, |el| {
                                        el.child(
                                            self.render_inline_column_composer(pane_key, col, bt, cx),
                                        )
                                    })
                                    .when(!inline_bottom, |el| {
                                        el.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "kb-col-bottom-add-{pane_key}-{col:?}"
                                                )))
                                                .w_full()
                                                .px(px(8.0))
                                                .py(px(6.0))
                                                .rounded(px(BezelTheme::control_radius()))
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_inline_add(col, true, window, cx);
                                                    cx.stop_propagation();
                                                }))
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .flex_none()
                                                .child(
                                                    bicons::icon(glyph::Plus)
                                                        .size(px(11.0))
                                                        .text_color(bt.text_faint),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .text_color(bt.text_muted)
                                                        .child("Add issue"),
                                                ),
                                        )
                                    })
                                    // Flexible bottom drop-tail
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "kb-col-tail-{pane_key}-{col:?}"
                                            )))
                                            .flex_1()
                                            .min_h(px(32.0))
                                            .w_full()
                                            .can_drop(move |value, _, _| {
                                                value
                                                    .downcast_ref::<DraggedKanbanCard>()
                                                    .is_some_and(|drag| {
                                                        drag.source_pane_id == pane_id
                                                    })
                                            })
                                            .on_drag_move::<DraggedKanbanCard>(cx.listener(
                                                move |this,
                                                      event: &DragMoveEvent<DraggedKanbanCard>,
                                                      _,
                                                      cx| {
                                                    let drag = event.drag(cx);
                                                    if drag.source_pane_id != pane_id {
                                                        return;
                                                    }
                                                    let pos = event.event.position;
                                                    let in_bounds = this
                                                        .board_scroll_handle
                                                        .bounds()
                                                        .contains(&pos)
                                                        && this.col_scroll_handles[col_idx]
                                                            .bounds()
                                                            .contains(&pos);
                                                    if in_bounds && event.bounds.contains(&pos) {
                                                        this.update_drag_target(
                                                            drag.task_id,
                                                            Some(KanbanDropTarget::StatusColumn {
                                                                column: col,
                                                                placement: DropPlacement::End,
                                                            }),
                                                            cx,
                                                        );
                                                    }
                                                },
                                            )),
                                    ),
                                Axis::Vertical,
                            )
                            .fill()
                            .track_scroll(&self.col_scroll_handles[col_idx]),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            // Empty filtered state when grouping dynamically (Assignee, Priority, Project, Team)
            if filtered_tasks.is_empty() && !self.tasks.is_empty() {
                return self.render_no_matching_issues("kb-board-empty-clear", pane_key, bt, cx);
            }

            // Dynamic Group By Columns (Assignee, Priority, Project, Team)
            let mut groups = group_tasks(filtered_tasks, self.group_by);
            match self.group_by {
                KanbanGroupBy::Priority => {
                    let mut by_key: std::collections::HashMap<String, KanbanGroup<'_>> =
                        groups.into_iter().map(|g| (g.key.clone(), g)).collect();
                    groups = TaskPriority::ALL
                        .into_iter()
                        .map(|prio| {
                            let key = prio.label().to_ascii_lowercase();
                            by_key.remove(&key).unwrap_or_else(|| KanbanGroup {
                                key,
                                label: prio.label().to_string(),
                                accent_color: None,
                                column: None,
                                tasks: Vec::new(),
                            })
                        })
                        .collect();
                }
                KanbanGroupBy::Assignee if !groups.iter().any(|g| g.key == "unassigned") => {
                    groups.push(KanbanGroup {
                        key: "unassigned".to_string(),
                        label: "Unassigned".to_string(),
                        accent_color: None,
                        column: None,
                        tasks: Vec::new(),
                    });
                }
                _ => {}
            }
            let supports_drop = matches!(
                self.group_by,
                KanbanGroupBy::Assignee | KanbanGroupBy::Priority
            );
            groups
                .into_iter()
                .enumerate()
                .map(|(g_idx, group)| {
                    let g_key = group.key.clone();
                    let g_label = group.label.clone();
                    let count = group.tasks.len();
                    let is_drop = matches!(
                        &self.drop_target,
                        Some(KanbanDropTarget::DynamicGroup { group_key }) if group_key == &g_key
                    );
                    let header_icon: AnyElement = match self.group_by {
                        KanbanGroupBy::Assignee => {
                            if g_key == "unassigned" {
                                render_unassigned_avatar(18.0, bt)
                            } else {
                                render_avatar(&g_label, 18.0, bt)
                            }
                        }
                        KanbanGroupBy::Priority => {
                            let p = parse_priority_from_group_key(&g_key)
                                .unwrap_or(TaskPriority::None);
                            render_priority_icon(p, bt)
                        }
                        KanbanGroupBy::Project => {
                            let color = group
                                .accent_color
                                .as_deref()
                                .and_then(parse_hex_color)
                                .unwrap_or(bt.accent);
                            bicons::icon(glyph::Folder)
                                .size(px(12.5))
                                .text_color(color)
                                .into_any_element()
                        }
                        _ => bicons::icon(glyph::Layers)
                            .size(px(12.5))
                            .text_color(bt.text_muted)
                            .into_any_element(),
                    };

                    let cards: Vec<AnyElement> = group
                        .tasks
                        .into_iter()
                        .map(|task| {
                            self.render_task_card(
                                pane_key,
                                None,
                                task,
                                today_ymd,
                                selected_task_id,
                                bt,
                                cx,
                            )
                        })
                        .collect();

                    let mut col_div = div()
                        .id(SharedString::from(format!(
                            "kb-dyn-col-{pane_key}-{g_idx}"
                        )))
                        .flex_1()
                        .min_w(px(236.0))
                        .max_w(px(360.0))
                        .h_full()
                        .rounded(px(BezelTheme::panel_radius()))
                        .bg(if is_drop { bt.drop_target } else { bt.surface })
                        .border_1()
                        .border_color(if is_drop { bt.accent } else { bt.border_faint })
                        .p(px(9.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0));

                    if supports_drop {
                        let key_move = g_key.clone();
                        let key_drop = g_key.clone();
                        let label_drop = g_label.clone();
                        col_div = col_div
                            .can_drop(move |value, _, _| {
                                value
                                    .downcast_ref::<DraggedKanbanCard>()
                                    .is_some_and(|drag| drag.source_pane_id == pane_id)
                            })
                            .on_drag_move::<DraggedKanbanCard>(cx.listener(
                                move |this, event: &DragMoveEvent<DraggedKanbanCard>, _, cx| {
                                    let drag = event.drag(cx);
                                    if drag.source_pane_id != pane_id {
                                        return;
                                    }
                                    let pos = event.event.position;
                                    if this.board_scroll_handle.bounds().contains(&pos)
                                        && event.bounds.contains(&pos)
                                    {
                                        this.update_drag_target(
                                            drag.task_id,
                                            Some(KanbanDropTarget::DynamicGroup {
                                                group_key: key_move.clone(),
                                            }),
                                            cx,
                                        );
                                    } else if matches!(
                                        &this.drop_target,
                                        Some(KanbanDropTarget::DynamicGroup { group_key })
                                            if group_key == &key_move
                                    ) {
                                        this.update_drag_target(drag.task_id, None, cx);
                                    }
                                },
                            ))
                            .on_drop::<DraggedKanbanCard>(cx.listener(
                                move |this, drag: &DraggedKanbanCard, _, cx| {
                                    if drag.source_pane_id != pane_id {
                                        return;
                                    }
                                    this.finish_dynamic_group_drop(
                                        drag.task_id,
                                        &key_drop,
                                        &label_drop,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                },
                            ));
                    }

                    col_div
                        .child(
                            div()
                                .w_full()
                                .px(px(3.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .flex_none()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .min_w_0()
                                        .child(header_icon)
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(bt.text)
                                                .truncate()
                                                .child(g_label),
                                        )
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_faint)
                                                .child(count.to_string()),
                                        ),
                                ),
                        )
                        .child(
                            scroll::Viewport::new(
                                SharedString::from(format!("kb-dyn-vp-{pane_key}-{g_idx}")),
                                div()
                                    .id(SharedString::from(format!(
                                        "kb-dyn-scroll-{pane_key}-{g_idx}"
                                    )))
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.0))
                                    .when(cards.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .py(px(22.0))
                                                .px(px(12.0))
                                                .rounded(px(BezelTheme::button_radius()))
                                                .border_1()
                                                .border_color(if is_drop {
                                                    bt.accent
                                                } else {
                                                    bt.border_faint
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.5))
                                                .text_color(if is_drop {
                                                    bt.text
                                                } else {
                                                    bt.text_faint
                                                })
                                                .child(if is_drop {
                                                    "Drop issue here"
                                                } else {
                                                    "No issues"
                                                }),
                                        )
                                    })
                                    .children(cards),
                                Axis::Vertical,
                            )
                            .fill(),
                        )
                        .into_any_element()
                })
                .collect()
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("kb-board-vp-{pane_key}")),
                    div()
                        .id(("kb-board-scroll", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(12.0))
                        .flex()
                        .flex_row()
                        .gap(px(10.0))
                        .children(columns),
                    Axis::Horizontal,
                )
                .fill()
                .track_scroll(&self.board_scroll_handle),
            )
            .into_any_element()
    }
}

fn self_detail_snapshot(drawer: &ActiveDrawer) -> ActiveDrawer {
    drawer.clone()
}

// ---------------------------------------------------------------------------
// Main Render
// ---------------------------------------------------------------------------

impl Render for KanbanView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag()
            && (self.active_drag_task.is_some() || self.drop_target.is_some())
        {
            self.active_drag_task = None;
            self.drop_target = None;
        }

        let bt = BezelTheme::of(cx).clone();
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let now_ms = now_unix_ms();
        let today_ymd = today_utc_ymd();
        let hover_bg = bt.element_hover;

        // Keep filter_query.search synced with search_input
        let search_val = self.search_input.read(cx).value().to_string();
        if self.filter_query.search != search_val {
            self.filter_query.search = search_val.clone();
        }

        let viewer = active_viewer(&self.sync_config);
        let facets = extract_kanban_facets(&self.tasks, viewer, &today_ymd);
        let filtered_tasks = filter_and_sort_tasks(
            &self.tasks,
            &self.filter_query,
            viewer,
            self.sort_by,
            self.sort_desc,
            &today_ymd,
        );
        let total_count = self.tasks.len();
        let filtered_count = filtered_tasks.len();
        let is_filtering = self.filter_query.is_active();
        let selected_task_id = match &self.active_drawer {
            ActiveDrawer::TaskDetail(detail) => Some(detail.task_id),
            _ => None,
        };

        // ---- Row 1: Main Command Bar ----
        let view_switcher = bt
            .control_group()
            .items_center()
            .self_center()
            .child({
                let active = self.view_mode == KanbanViewMode::Board;
                div()
                    .id(("kb-mode-board", pane_key))
                    .h(px(21.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| Tooltip::with_keystroke("Board View", "v", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_mode = KanbanViewMode::Board;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::SquareKanban)
                            .size(px(11.0))
                            .text_color(if active { bt.text } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child("Board"),
                    )
            })
            .child({
                let active = self.view_mode == KanbanViewMode::List;
                div()
                    .id(("kb-mode-list", pane_key))
                    .h(px(21.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| Tooltip::with_keystroke("List View", "v", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_mode = KanbanViewMode::List;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::Rows2)
                            .size(px(11.0))
                            .text_color(if active { bt.text } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child("List"),
                    )
            });

        // Group By Popover Trigger
        let group_open = self.group_popup.is_open();
        let group_showing = self.group_popup.get().is_some();
        let group_active = self.group_by != KanbanGroupBy::Status;
        let group_selector = div()
            .relative()
            .flex_none()
            .child(popover::trigger_press(
                div()
                    .id(("kb-group-trigger", pane_key))
                    .h(px(24.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if group_open || group_active {
                        bt.element_active
                    } else {
                        bt.surface
                    })
                    .border_1()
                    .border_color(if group_active {
                        bt.accent.opacity(0.45)
                    } else {
                        bt.border
                    })
                    .when(!group_open && !group_active, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .tooltip(|window, cx| Tooltip::text("Group Issues By", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.group_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.group_popup);
                        } else {
                            this.close_all_popovers(cx);
                            this.group_popup.open(());
                        }
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::Layers)
                            .size(px(11.0))
                            .text_color(if group_active { bt.accent } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if group_active { bt.text } else { bt.text_muted })
                            .whitespace_nowrap()
                            .child(self.group_by.label()),
                    )
                    .child(
                        bicons::icon(glyph::ChevronDown)
                            .size(px(10.0))
                            .text_color(bt.text_faint),
                    ),
                |v| &mut v.group_popup,
                cx,
            ))
            .when(group_showing, |el| {
                el.child(self.render_group_popover(pane_key, &bt, cx))
            });

        // Sort Popover Trigger
        let sort_open = self.sort_popup.is_open();
        let sort_showing = self.sort_popup.get().is_some();
        let sort_active = self.sort_by != KanbanSortBy::Manual;
        let sort_selector = div()
            .relative()
            .flex_none()
            .child(popover::trigger_press(
                div()
                    .id(("kb-sort-trigger", pane_key))
                    .h(px(24.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if sort_open || sort_active {
                        bt.element_active
                    } else {
                        bt.surface
                    })
                    .border_1()
                    .border_color(if sort_active {
                        bt.accent.opacity(0.45)
                    } else {
                        bt.border
                    })
                    .when(!sort_open && !sort_active, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .tooltip(|window, cx| Tooltip::text("Sort Issues", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.sort_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.sort_popup);
                        } else {
                            this.close_all_popovers(cx);
                            this.sort_popup.open(());
                        }
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::ArrowUpDown)
                            .size(px(11.0))
                            .text_color(if sort_active { bt.accent } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if sort_active { bt.text } else { bt.text_muted })
                            .whitespace_nowrap()
                            .child(self.sort_by.label()),
                    )
                    .when(sort_active, |el| {
                        el.child(
                            bicons::icon(if self.sort_desc {
                                glyph::ArrowDown
                            } else {
                                glyph::ArrowUp
                            })
                            .size(px(10.0))
                            .text_color(bt.accent),
                        )
                    }),
                |v| &mut v.sort_popup,
                cx,
            ))
            .when(sort_showing, |el| {
                el.child(self.render_sort_popover(pane_key, &bt, cx))
            });

        // 1-Click Sync Button OR "Connect Linear" pill
        let sync_configured = self.is_linear_configured() || self.is_jira_configured();
        let sync_busy = self.sync_queue.is_busy();
        let sync_tooltip_text = {
            let mut parts = Vec::new();
            if let Some(v) = viewer {
                parts.push(format!("Synced as {}", viewer_display_label(v)));
            }
            if let Some(ts) = self.sync_config.last_sync_ms {
                let age = format_relative_age(ts, now_ms);
                if !age.is_empty() {
                    parts.push(if age == "now" {
                        "just now".to_string()
                    } else {
                        format!("{age} ago")
                    });
                }
            }
            if parts.is_empty() {
                "Sync Linear / Jira".to_string()
            } else {
                parts.join(" · ")
            }
        };

        let sync_action_btn: AnyElement = if sync_configured {
            div()
                .id(("kb-one-click-sync", pane_key))
                .h(px(24.0))
                .px(px(7.5))
                .rounded(px(BezelTheme::control_radius()))
                .bg(if sync_busy {
                    bt.accent.opacity(0.14)
                } else {
                    bt.surface
                })
                .border_1()
                .border_color(if sync_busy {
                    bt.accent.opacity(0.45)
                } else {
                    bt.border
                })
                .when(!sync_busy, |el| el.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .tooltip(move |window, cx| {
                    Tooltip::with_keystroke(sync_tooltip_text.clone(), "r", window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.trigger_one_click_sync(cx);
                    cx.stop_propagation();
                }))
                .child(if sync_busy {
                    mini_gradient_spinner(
                        SharedString::from(format!("kb-hdr-sync-spin-{pane_key}")),
                        2.0,
                        Painter::of(cx),
                        cx,
                    )
                    .into_any_element()
                } else {
                    bicons::icon(glyph::RefreshCw)
                        .size(px(11.5))
                        .text_color(bt.text_muted)
                        .into_any_element()
                })
                .when(sync_busy, |el| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.accent)
                            .child("Syncing…"),
                    )
                })
                .into_any_element()
        } else {
            div()
                .id(("kb-connect-linear", pane_key))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(BezelTheme::control_radius()))
                .bg(bt.accent.opacity(0.12))
                .border_1()
                .border_color(bt.accent.opacity(0.35))
                .hover(move |s| s.bg(hover_bg))
                .cursor_pointer()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .tooltip(|window, cx| {
                    Tooltip::text("Connect Linear or Jira to sync issues", window, cx)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_sync_settings_drawer(cx);
                    cx.stop_propagation();
                }))
                .child(
                    bicons::icon(glyph::Plug)
                        .size(px(11.0))
                        .text_color(bt.accent),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.accent)
                        .whitespace_nowrap()
                        .child("Connect Linear"),
                )
                .into_any_element()
        };

        // Backend selector
        let backend_open = self.backend_popup.is_open();
        let backend_showing = self.backend_popup.get().is_some();
        let selected_backend_installed = self.is_backend_installed(self.selected_backend);
        let backend_selector = div()
            .relative()
            .flex_none()
            .child(popover::trigger_press(
                div()
                    .id(("kb-backend-trigger", pane_key))
                    .h(px(24.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if backend_open {
                        bt.element_active
                    } else {
                        bt.surface
                    })
                    .border_1()
                    .border_color(bt.border)
                    .when(!backend_open, |el| el.hover(move |s| s.bg(hover_bg)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .tooltip(|window, cx| Tooltip::text("Coding Agent Backend", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.backend_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.backend_popup);
                        } else {
                            this.close_all_popovers(cx);
                            this.backend_popup.open(());
                        }
                        cx.notify();
                    }))
                    .child(status_dot(if selected_backend_installed {
                        bt.success
                    } else {
                        bt.text_faint
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .whitespace_nowrap()
                            .child(self.selected_backend.short_label()),
                    )
                    .child(
                        bicons::icon(glyph::ChevronDown)
                            .size(px(10.0))
                            .text_color(bt.text_faint),
                    ),
                |v| &mut v.backend_popup,
                cx,
            ))
            .when(backend_showing, |el| {
                el.child(self.render_backend_popover(pane_key, &bt, cx))
            });

        let sync_drawer_open = matches!(self.active_drawer, ActiveDrawer::SyncSettings);
        let density_label = self.density.label();

        // Wrap the two groups at their natural widths, then wrap controls within
        // each group if the pane is narrower than the group itself.
        let command_row = div()
            .min_h(px(BezelTheme::TITLEBAR_HEIGHT))
            .w_full()
            .px(px(12.0))
            .py(px(5.0))
            .flex_none()
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .max_w(px(120.0))
                            .child(
                                bicons::icon(glyph::SquareKanban)
                                    .flex_none()
                                    .size(px(13.5))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(self.space_name.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(if is_filtering {
                                        bt.accent.opacity(0.16)
                                    } else {
                                        bt.ink(0.06)
                                    })
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(if is_filtering { bt.accent } else { bt.text_muted })
                                    .child(if is_filtering {
                                        format!("{filtered_count}/{total_count}")
                                    } else {
                                        format!("{total_count}")
                                    }),
                            ),
                    )
                    .child(view_switcher)
                    .child(group_selector)
                    .child(sort_selector),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        kb_icon_btn(
                            ("kb-view-defaults", pane_key),
                            glyph::Bookmark,
                            saved_view(&cx.global::<AppThemeState>().settings, self.space_id)
                                .is_some(),
                            &bt,
                        )
                        .size(px(24.0))
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "Save, reapply or reset this space’s default view",
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                            this.open_view_menu(event.position(), window, cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(sync_action_btn)
                    .child(backend_selector)
                    .child(
                        kb_icon_btn(
                            ("kb-density-toggle", pane_key),
                            glyph::LayoutGrid,
                            self.density == CardDensity::Compact,
                            &bt,
                        )
                        .size(px(24.0))
                        .tooltip(move |window, cx| {
                            Tooltip::with_keystroke(
                                format!("Density: {density_label}"),
                                "d",
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.density = this.density.toggle();
                            cx.notify();
                            cx.stop_propagation();
                        })),
                    )
                    .child(
                        bt.button("+ New", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("kb-toggle-new", pane_key))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.new_task_draft.open {
                                    this.new_task_draft.open = false;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                } else {
                                    this.open_new_task_bar(window, cx);
                                }
                                cx.stop_propagation();
                            })),
                    )
                    .child(
                        div()
                            .id(("kb-sync-setup", pane_key))
                            .relative()
                            .size(px(24.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(sync_drawer_open, |el| el.bg(bt.element_active))
                            .when(!sync_drawer_open, |el| el.hover(move |s| s.bg(hover_bg)))
                            .tooltip(|window, cx| {
                                Tooltip::text("Sync Settings (Linear & Jira)", window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                if matches!(this.active_drawer, ActiveDrawer::SyncSettings) {
                                    this.close_drawer(window, cx);
                                } else {
                                    this.open_sync_settings_drawer(cx);
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::SlidersHorizontal)
                                    .size(px(13.0))
                                    .text_color(if sync_drawer_open {
                                        bt.text
                                    } else {
                                        bt.text_muted
                                    }),
                            )
                            .when(sync_busy || sync_configured, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .top(px(3.5))
                                        .right(px(3.5))
                                        .size(px(5.0))
                                        .rounded_full()
                                        .bg(if sync_busy { bt.accent } else { bt.success }),
                                )
                            }),
                    )
                    .child(
                        kb_icon_btn(("kb-open-diff", pane_key), glyph::FileDiff, false, &bt)
                            .size(px(24.0))
                            .tooltip(|window, cx| {
                                Tooltip::with_keystroke("Open Git Diff Split", "⌘⇧G", window, cx)
                            })
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(KanbanViewEvent::OpenDiff);
                                cx.stop_propagation();
                            })),
                    ),
            );

        // ---- Row 2: Linear-Style Wrapping Filter Bar (ZERO right-side clipping!) ----
        let urgent_high_active = self.filter_query.priorities.len() == 2
            && self.filter_query.priorities.contains(&TaskPriority::Urgent)
            && self.filter_query.priorities.contains(&TaskPriority::High);

        let quick_pill = |id: SharedString,
                          label: &'static str,
                          count: Option<usize>,
                          active: bool,
                          shortcut: Option<&'static str>| {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(BezelTheme::control_radius()))
                .bg(if active {
                    bt.accent.opacity(0.16)
                } else {
                    bt.surface
                })
                .border_1()
                .border_color(if active {
                    bt.accent.opacity(0.55)
                } else {
                    bt.border
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .when_some(shortcut, |el, key| {
                    el.tooltip(move |window, cx| Tooltip::with_keystroke(label, key, window, cx))
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { bt.accent } else { bt.text_muted })
                        .whitespace_nowrap()
                        .child(label),
                )
                .when_some(count, |el, c| {
                    el.child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(if active { bt.accent } else { bt.text_faint })
                            .child(c.to_string()),
                    )
                })
        };

        // Assignee Facet Trigger
        let assignee_open = self.assignee_popup.is_open();
        let assignee_showing = self.assignee_popup.get().is_some();
        let assignee_active_count = self.filter_query.assignees.len()
            + usize::from(self.filter_query.only_mine)
            + usize::from(self.filter_query.only_unassigned);
        let assignee_trigger = div()
            .relative()
            .flex_none()
            .child(popover::trigger_press(
                div()
                    .id(("kb-assignee-trigger", pane_key))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if assignee_open || assignee_active_count > 0 {
                        bt.element_active
                    } else {
                        bt.surface
                    })
                    .border_1()
                    .border_color(if assignee_active_count > 0 {
                        bt.accent.opacity(0.55)
                    } else {
                        bt.border
                    })
                    .when(!assignee_open && assignee_active_count == 0, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.assignee_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.assignee_popup);
                        } else {
                            this.close_all_popovers(cx);
                            this.assignee_popup.open(());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if assignee_active_count > 0 {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if assignee_active_count > 0 {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .whitespace_nowrap()
                            .child("Assignee"),
                    )
                    .when(assignee_active_count > 0, |el| {
                        el.child(
                            div()
                                .min_w(px(15.0))
                                .h(px(15.0))
                                .px(px(4.0))
                                .rounded_full()
                                .bg(bt.accent_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.on_accent)
                                .child(assignee_active_count.to_string()),
                        )
                    })
                    .child(
                        bicons::icon(glyph::ChevronDown)
                            .size(px(10.0))
                            .text_color(bt.text_faint),
                    ),
                |v| &mut v.assignee_popup,
                cx,
            ))
            .when(assignee_showing, |el| {
                el.child(self.render_assignee_popover(pane_key, &facets, &bt, cx))
            });

        // Multi-Facet Filters Trigger (Priority, Source, Project, Team, Cycle, Labels, Overdue)
        let filter_open = self.filter_popup.is_open();
        let filter_showing = self.filter_popup.get().is_some();
        let facet_filter_count = self.filter_query.priorities.len()
            + self.filter_query.sources.len()
            + self.filter_query.projects.len()
            + self.filter_query.teams.len()
            + self.filter_query.cycles.len()
            + self.filter_query.labels.len()
            + usize::from(self.filter_query.only_overdue);
        let filters_trigger = div()
            .relative()
            .flex_none()
            .child(popover::trigger_press(
                div()
                    .id(("kb-filter-popover-trigger", pane_key))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if filter_open || facet_filter_count > 0 {
                        bt.element_active
                    } else {
                        bt.surface
                    })
                    .border_1()
                    .border_color(if facet_filter_count > 0 {
                        bt.accent.opacity(0.55)
                    } else {
                        bt.border
                    })
                    .when(!filter_open && facet_filter_count == 0, |el| {
                        el.hover(move |s| s.bg(hover_bg))
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if this.filter_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.filter_popup);
                        } else {
                            this.close_all_popovers(cx);
                            this.filter_popup.open(());
                        }
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::ListFilter)
                            .size(px(11.0))
                            .text_color(if facet_filter_count > 0 {
                                bt.accent
                            } else {
                                bt.text_muted
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(if facet_filter_count > 0 {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if facet_filter_count > 0 {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .whitespace_nowrap()
                            .child("Filters"),
                    )
                    .when(facet_filter_count > 0, |el| {
                        el.child(
                            div()
                                .min_w(px(15.0))
                                .h(px(15.0))
                                .px(px(4.0))
                                .rounded_full()
                                .bg(bt.accent_strong)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.on_accent)
                                .child(facet_filter_count.to_string()),
                        )
                    })
                    .child(
                        bicons::icon(glyph::ChevronDown)
                            .size(px(10.0))
                            .text_color(bt.text_faint),
                    ),
                |v| &mut v.filter_popup,
                cx,
            ))
            .when(filter_showing, |el| {
                el.child(self.render_filter_popover(pane_key, &facets, &bt, cx))
            });

        let filter_row = div()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .bg(bt.bg)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(6.0))
            .gap_y(px(5.0))
            // Search input
            .child(
                div()
                    .w(px(180.0))
                    .min_w(px(120.0))
                    .h(px(24.0))
                    .px(px(7.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(if !search_val.is_empty() {
                        bt.accent.opacity(0.55)
                    } else {
                        bt.border
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        bicons::icon(glyph::Search)
                            .size(px(11.5))
                            .text_color(bt.text_faint),
                    )
                    .child(div().flex_1().min_w_0().h_full().child(self.search_input.clone()))
                    .when(search_val.is_empty(), |el| {
                        el.child(popover::kbd_hint(&bt, "/"))
                    })
                    .when(!search_val.is_empty(), |el| {
                        el.child(
                            kb_icon_btn(("kb-search-clear", pane_key), glyph::X, false, &bt)
                                .size(px(16.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_input.update(cx, |input, cx| input.clear(cx));
                                    this.filter_query.search.clear();
                                    cx.notify();
                                    cx.stop_propagation();
                                })),
                        )
                    }),
            )
            // 1-Click Quick Filter Pills
            .child(
                quick_pill(
                    SharedString::from(format!("kb-qf-mine-{pane_key}")),
                    "My Issues",
                    viewer.map(|_| facets.mine_count),
                    self.filter_query.only_mine,
                    Some("m"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_only_mine(cx);
                    cx.stop_propagation();
                })),
            )
            .child(
                quick_pill(
                    SharedString::from(format!("kb-qf-unassigned-{pane_key}")),
                    "Unassigned",
                    Some(facets.unassigned_count),
                    self.filter_query.only_unassigned,
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter_query.only_unassigned = !this.filter_query.only_unassigned;
                    if this.filter_query.only_unassigned {
                        this.filter_query.only_mine = false;
                        this.filter_query.assignees.clear();
                    }
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            .child(
                quick_pill(
                    SharedString::from(format!("kb-qf-urgent-high-{pane_key}")),
                    "Urgent/High",
                    None,
                    urgent_high_active,
                    None,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if urgent_high_active {
                        this.filter_query.priorities.clear();
                    } else {
                        this.filter_query.priorities =
                            vec![TaskPriority::Urgent, TaskPriority::High];
                    }
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            .child(
                quick_pill(
                    SharedString::from(format!("kb-qf-agent-{pane_key}")),
                    "Agent",
                    Some(facets.agent_linked_count),
                    self.filter_query.only_with_agent,
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter_query.only_with_agent = !this.filter_query.only_with_agent;
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            // Faceted Popovers
            .child(assignee_trigger)
            .child(filters_trigger);

        // ---- Active Filter Chips Strip (ONLY shown when query.is_active()) ----
        let active_chips_strip: Option<AnyElement> = is_filtering.then(|| {
            let chips = build_active_filter_chips(&self.filter_query);
            div()
                .w_full()
                .px(px(12.0))
                .py(px(5.0))
                .bg(bt.surface.opacity(0.6))
                .border_b_1()
                .border_color(bt.border_faint)
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(5.0))
                        .children(chips.into_iter().enumerate().map(|(ci, chip)| {
                            let label = chip.label();
                            div()
                                .id(SharedString::from(format!("kb-chip-{pane_key}-{ci}")))
                                .h(px(21.0))
                                .px(px(7.0))
                                .rounded(px(4.5))
                                .bg(bt.accent.opacity(0.12))
                                .border_1()
                                .border_color(bt.accent.opacity(0.32))
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_filter_chip(chip.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .child(label),
                                )
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(9.5))
                                        .text_color(bt.text_muted),
                                )
                        }))
                        .child(
                            div()
                                .id(("kb-chips-clear-all", pane_key))
                                .h(px(21.0))
                                .px(px(7.0))
                                .rounded(px(4.5))
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_all_filters(cx);
                                    cx.stop_propagation();
                                }))
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child("Clear all"),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child(format!("Showing {filtered_count} of {total_count}")),
                )
                .into_any_element()
        });

        // Undo Delete Banner
        let undo_banner_el: Option<AnyElement> =
            self.delete_history.banner().map(|message| {
                div()
                    .w_full()
                    .px(px(12.0))
                    .pt(px(8.0))
                    .flex_none()
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(BezelTheme::button_radius()))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border_strong)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(13.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(bt.text)
                                            .truncate()
                                            .child(message),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_none()
                                    .child(popover::kbd_hint(&bt, "⌘Z"))
                                    .child(
                                        bt.button("Undo delete", ButtonStyle::Prominent, None)
                                            .control_size(ControlSize::Small)
                                            .id(("kb-undo-del", pane_key))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.undo_last_delete(cx);
                                                cx.stop_propagation();
                                            })),
                                    )
                                    .child(
                                        kb_icon_btn(
                                            ("kb-undo-dismiss", pane_key),
                                            glyph::X,
                                            false,
                                            &bt,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.delete_history.banner_hidden = true;
                                            cx.notify();
                                            cx.stop_propagation();
                                        })),
                                    ),
                            ),
                    )
                    .into_any_element()
            });

        let banner_el: Option<AnyElement> = self.sync_banner.clone().map(|(tone, msg)| {
            render_kanban_banner(tone, msg, self.last_failed_pull, pane_key, &bt, cx)
        });

        // Main Workspace Body (Empty Onboarding OR Board OR List)
        let main_body: AnyElement = if total_count == 0 {
            self.render_empty_onboarding(pane_key, &bt, cx)
        } else {
            match self.view_mode {
                KanbanViewMode::Board => self.render_board_view(
                    pane_key,
                    filtered_tasks,
                    &today_ymd,
                    selected_task_id,
                    is_filtering,
                    &bt,
                    cx,
                ),
                KanbanViewMode::List => self.render_list_view(
                    pane_key,
                    filtered_tasks,
                    now_ms,
                    &today_ymd,
                    selected_task_id,
                    &bt,
                    cx,
                ),
            }
        };

        // Always-Overlay Right-Anchored Slide-Over Drawer (Zero Board Crushing!)
        let overlay_drawer: Option<(f32, AnyElement)> = match &self.active_drawer {
            ActiveDrawer::None => None,
            ActiveDrawer::TaskDetail(detail) => Some((
                420.0,
                self.render_task_detail_drawer(pane_key, detail, &today_ymd, &bt, cx),
            )),
            ActiveDrawer::SyncSettings => {
                Some((380.0, self.render_sync_settings_drawer(pane_key, &bt, cx)))
            }
        };

        let card_context_menu = self.context_menu.render(
            SharedString::from(format!("kb-card-ctx-{pane_key}")),
            |v| &mut v.context_menu,
            window,
            cx,
        );

        div()
            .id(("kanban-view", pane_key))
            .relative()
            .size_full()
            .bg(bt.bg)
            .font_family(bt.font_sans.clone())
            .flex()
            .flex_col()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.emit(KanbanViewEvent::Focused(this.pane_id));
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up_cleanup))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_mouse_up_cleanup))
            .child(command_row)
            .child(filter_row)
            .when_some(active_chips_strip, |el, strip| el.child(strip))
            .when(self.new_task_draft.open, |el| {
                el.child(self.render_quick_create_bar(pane_key, &bt, cx))
            })
            .when_some(undo_banner_el, |el, b| el.child(b))
            .when_some(banner_el, |el, b| el.child(b))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(main_body)
                    .when_some(overlay_drawer, |el, (width_px, drawer)| {
                        el.child(
                            div()
                                .id(("kb-drawer-backdrop", pane_key))
                                .absolute()
                                .inset_0()
                                .bg(bt.scrim())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.close_drawer(window, cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(px(width_px))
                                .max_w(relative(0.92))
                                .shadow(frame_shadows())
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(drawer),
                        )
                    }),
            )
            .when_some(card_context_menu, |el, menu| el.child(menu))
    }
}

fn render_kanban_banner(
    tone: BannerTone,
    msg: String,
    retry_provider: Option<IssueSyncProvider>,
    pane_key: u64,
    bt: &BezelTheme,
    cx: &mut Context<KanbanView>,
) -> AnyElement {
    let retry_btn: Option<AnyElement> =
        if tone == BannerTone::Danger {
            retry_provider.map(|prov| {
                bt.button("Retry", ButtonStyle::Secondary, None)
                    .control_size(ControlSize::Small)
                    .id(("kb-banner-retry", pane_key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pull_from_provider(prov, cx);
                        cx.stop_propagation();
                    }))
                    .into_any_element()
            })
        } else {
            None
        };

    let dismiss = kb_icon_btn(("kb-banner-dismiss", pane_key), glyph::X, false, bt)
        .size(px(20.0))
        .on_click(cx.listener(|this, _, _, cx| {
            this.sync_banner = None;
            this.last_failed_pull = None;
            cx.notify();
            cx.stop_propagation();
        }));

    let trailing = div()
        .ml_auto()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.0))
        .when_some(retry_btn, |el, btn| el.child(btn))
        .child(dismiss);

    let inner: AnyElement = match tone {
        BannerTone::Danger => bt
            .error_strip(msg)
            .mt(px(0.0))
            .items_center()
            .child(trailing)
            .into_any_element(),
        BannerTone::Warning => bt
            .warning_strip(msg)
            .mt(px(0.0))
            .items_center()
            .child(trailing)
            .into_any_element(),
        BannerTone::Success => div()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(BezelTheme::panel_radius()))
            .border_1()
            .border_color(bt.success.opacity(0.24))
            .bg(bt.success.opacity(0.07))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        bicons::icon(glyph::Check)
                            .size(px(13.5))
                            .text_color(bt.success_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(bt.success_muted)
                            .child(msg),
                    ),
            )
            .child(trailing)
            .into_any_element(),
        BannerTone::Info => div()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(BezelTheme::panel_radius()))
            .border_1()
            .border_color(bt.border)
            .bg(bt.surface_card)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        bicons::icon(glyph::RefreshCw)
                            .size(px(12.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .child(msg),
                    ),
            )
            .child(trailing)
            .into_any_element(),
    };

    div()
        .w_full()
        .px(px(12.0))
        .pt(px(8.0))
        .flex_none()
        .child(inner)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_view_is_scoped_to_the_space_and_reset_restores_board_defaults() {
        let mut settings = term_core::AppSettings::default();
        let space = SpaceId::new();
        settings.kanban_views.insert(
            space,
            KanbanViewDefaults {
                view_mode: KanbanViewMode::List,
                group_by: KanbanGroupBy::Priority,
                sort_by: KanbanSortBy::DueDate,
                sort_desc: false,
                compact: true,
            },
        );
        assert!(saved_view(&settings, SpaceId::new()).is_none());
        let saved = saved_view(&settings, space).unwrap();
        assert_eq!(saved.view_mode, KanbanViewMode::List);
        assert_eq!(saved.group_by, KanbanGroupBy::Priority);
        assert_eq!(saved.sort_by, KanbanSortBy::DueDate);
        assert!(!saved.sort_desc);
        assert_eq!(CardDensity::from_compact(saved.compact), CardDensity::Compact);

        settings.kanban_views.remove(&space);
        let reset = saved_view(&settings, space).unwrap_or_default();
        assert_eq!(reset.view_mode, KanbanViewMode::Board);
        assert_eq!(reset.group_by, KanbanGroupBy::Status);
        assert_eq!(reset.sort_by, KanbanSortBy::Manual);
        assert_eq!(
            CardDensity::from_compact(reset.compact),
            CardDensity::Comfortable
        );
    }

    fn make_task(
        title: &str,
        description: &str,
        priority: TaskPriority,
        key: Option<&str>,
        assignee: Option<&str>,
        labels: &[&str],
    ) -> KanbanTask {
        let mut task = KanbanTask::new(title, description);
        task.priority = priority;
        if let Some(k) = key {
            task.external = Some(ExternalIssueRef {
                provider: if k.starts_with("PROJ") {
                    IssueSyncProvider::Jira
                } else {
                    IssueSyncProvider::Linear
                },
                external_id: format!("ext-{k}"),
                key: k.to_string(),
                url: format!("https://linear.app/eng/issue/{k}"),
                remote_status: "Todo".to_string(),
                assignee: assignee.map(str::to_string),
                labels: labels.iter().map(|s| (*s).to_string()).collect(),
                ..Default::default()
            });
        } else {
            task.assignee = assignee.map(str::to_string);
            task.labels = labels.iter().map(|s| (*s).to_string()).collect();
        }
        task
    }

    #[test]
    fn undo_names_latest_deletion_and_restores_manual_order() {
        let mut history = DeleteHistory::default();
        let mut tasks = vec![
            KanbanTask::new("A", ""),
            KanbanTask::new("B", "details"),
            KanbanTask::new("C", ""),
        ];
        let original: Vec<_> = tasks.iter().map(|t| t.id).collect();
        let focus = (tasks[1].id, tasks[1].column);
        history.delete(&mut tasks, original[1]).unwrap();
        history.banner_hidden = true;
        assert!(history.banner().is_none());
        history.delete(&mut tasks, original[0]).unwrap();
        assert_eq!(history.banner().unwrap(), "2 deleted · Last: \"A\"");
        history.restore(&mut tasks).unwrap();
        assert_eq!(history.banner().unwrap(), "Deleted \"B\"");
        assert_eq!(history.restore(&mut tasks), Some(focus));
        assert_eq!(tasks.iter().map(|t| t.id).collect::<Vec<_>>(), original);
        assert_eq!(tasks[1].description, "details");
        assert!(history.banner().is_none());
        assert!(history.restore(&mut tasks).is_none());
    }

    #[test]
    fn delete_history_excludes_synced_issues_and_sibling_restores() {
        let mut history = DeleteHistory::default();
        let remote = make_task("Remote", "", TaskPriority::Low, Some("AIR-1"), None, &[]);
        let local = KanbanTask::new("Local", "");
        let mut tasks = vec![remote.clone(), local.clone()];
        assert!(history.delete(&mut tasks, remote.id).is_none());
        history.delete(&mut tasks, local.id).unwrap();
        tasks.push(local);
        history.reconcile(&tasks);
        assert!(history.restore(&mut tasks).is_none());
        assert_eq!(tasks.len(), 2);
    }

    #[test]
    fn delete_history_evicts_oldest_and_clamps_stale_positions() {
        let mut history = DeleteHistory::default();
        let mut tasks = vec![KanbanTask::new("Anchor", "")];
        for i in 0..=DeleteHistory::LIMIT {
            let task = KanbanTask::new(format!("Task {i}"), "");
            let id = task.id;
            tasks.push(task);
            history.delete(&mut tasks, id).unwrap();
        }
        tasks.clear();
        while history.restore(&mut tasks).is_some() {}
        assert_eq!(tasks.len(), DeleteHistory::LIMIT);
        assert!(tasks.iter().all(|t| t.title != "Task 0"));
    }

    #[test]
    fn parse_hex_color_supports_short_full_and_alpha_formats() {
        assert!(parse_hex_color("#5e6ad2").is_some());
        assert!(parse_hex_color("5E6AD2").is_some());
        assert!(parse_hex_color("#f0a").is_some());
        assert!(parse_hex_color("#5e6ad280").is_some());
        assert!(parse_hex_color("").is_none());
        assert!(parse_hex_color("#zzzzzz").is_none());
        assert!(parse_hex_color("#12345").is_none());
    }

    #[test]
    fn assignee_initials_and_short_name_handle_utf8_and_multiword() {
        assert_eq!(assignee_initials("Justin Lee"), "JL");
        assert_eq!(assignee_initials("Ada"), "AD");
        assert_eq!(assignee_initials("Mary Jane Watson"), "MW");
        assert_eq!(assignee_initials("   "), "?");
        assert_eq!(assignee_short_name("Justin Lee"), "Justin");
        assert_eq!(format_due_short("2026-12-08"), "Dec 8");
        assert_eq!(format_estimate(3.0), "3pt");
        assert_eq!(format_estimate(2.5), "2.5pt");
    }

    #[test]
    fn validate_external_url_allows_http_and_https_only() {
        assert_eq!(
            validate_external_url("https://linear.app/eng/issue/LIN-123"),
            Ok("https://linear.app/eng/issue/LIN-123".to_string())
        );
        assert_eq!(
            validate_external_url("  http://jira.local:8080/browse/CORE-7  "),
            Ok("http://jira.local:8080/browse/CORE-7".to_string())
        );
        assert!(validate_external_url("").is_err());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("-a Calculator").is_err());
        assert!(validate_external_url("https://example.com/path with space").is_err());
        assert!(validate_external_url("https://").is_err());
    }

    #[test]
    fn drag_drop_placement_and_apply_card_drop_respect_manual_vs_sorted() {
        let mut t1 = make_task("A", "", TaskPriority::Low, None, None, &[]);
        let mut t2 = make_task("B", "", TaskPriority::High, None, None, &[]);
        let mut t3 = make_task("C", "", TaskPriority::Medium, None, None, &[]);
        t1.column = TaskColumn::Todo;
        t2.column = TaskColumn::Todo;
        t3.column = TaskColumn::InProgress;
        let (id1, id2, id3) = (t1.id, t2.id, t3.id);

        assert_eq!(
            compute_card_drop_placement(110.0, 100.0, 60.0, id1),
            DropPlacement::Before(id1)
        );
        assert_eq!(
            compute_card_drop_placement(140.0, 100.0, 60.0, id1),
            DropPlacement::After(id1)
        );

        let target = KanbanDropTarget::StatusColumn {
            column: TaskColumn::Todo,
            placement: DropPlacement::Before(id1),
        };
        assert_eq!(
            resolve_column_drop_placement(Some(&target), TaskColumn::Todo),
            DropPlacement::Before(id1)
        );
        assert_eq!(
            resolve_column_drop_placement(Some(&target), TaskColumn::Done),
            DropPlacement::End
        );

        let mut tasks = vec![t1, t2, t3];
        let mut sort_by = KanbanSortBy::Priority;

        // Intra-column drag in non-manual sort materializes order and switches to Manual
        let res = apply_card_drop(
            &mut tasks,
            id1,
            TaskColumn::Todo,
            DropPlacement::Before(id2),
            &mut sort_by,
            true,
            "2026-12-08",
        );
        assert_eq!(res, Some((TaskColumn::Todo, TaskColumn::Todo, true)));
        assert_eq!(sort_by, KanbanSortBy::Manual);

        // Cross-column drag in non-manual sort keeps sort_by untouched and appends cleanly
        sort_by = KanbanSortBy::Updated;
        let cross = apply_card_drop(
            &mut tasks,
            id1,
            TaskColumn::InProgress,
            DropPlacement::Before(id3),
            &mut sort_by,
            true,
            "2026-12-08",
        );
        assert_eq!(
            cross,
            Some((TaskColumn::Todo, TaskColumn::InProgress, false))
        );
        assert_eq!(sort_by, KanbanSortBy::Updated);
    }

    #[test]
    fn keyboard_navigation_selects_vertical_and_skips_collapsed_columns() {
        let a = KanbanTask::new("a", "").id;
        let b = KanbanTask::new("b", "").id;
        let c = KanbanTask::new("c", "").id;
        let d = KanbanTask::new("d", "").id;
        let e = KanbanTask::new("e", "").id;

        assert_eq!(navigate_vertical(&[a, b, c], None, 1), Some(a));
        assert_eq!(navigate_vertical(&[a, b, c], None, -1), Some(c));
        assert_eq!(navigate_vertical(&[a, b, c], Some(a), 1), Some(b));
        assert_eq!(navigate_vertical(&[a, b, c], Some(c), 1), Some(c));
        assert_eq!(navigate_vertical(&[], None, 1), None);

        let cols = vec![
            (TaskColumn::Todo, vec![a, b, c]),
            (TaskColumn::InProgress, vec![d]),
            (TaskColumn::Review, vec![e]),
            (TaskColumn::Done, vec![]),
        ];
        let mut collapsed = HashSet::new();
        collapsed.insert(TaskColumn::InProgress);

        assert_eq!(
            navigate_horizontal(&cols, &collapsed, TaskColumn::Todo, Some(c), 1),
            Some((TaskColumn::Review, Some(e)))
        );
        assert_eq!(
            navigate_horizontal(&cols, &collapsed, TaskColumn::Review, Some(e), 1),
            Some((TaskColumn::Done, None))
        );
    }

    #[test]
    fn sync_queue_coalesces_column_and_linear_field_updates() {
        let mut queue = SyncQueue::default();
        let t1 = KanbanTask::new("Task 1", "").id;

        queue.enqueue_push_column(
            t1,
            IssueSyncProvider::Linear,
            "id-1".to_string(),
            "AIR-1".to_string(),
            TaskColumn::InProgress,
        );
        queue.enqueue_push_column(
            t1,
            IssueSyncProvider::Linear,
            "id-1".to_string(),
            "AIR-1".to_string(),
            TaskColumn::Done,
        );
        assert_eq!(queue.pending_count(), 1);
        let first = queue.pop_next();
        assert!(matches!(
            first,
            Some(SyncOp::PushColumn {
                target_col: TaskColumn::Done,
                ..
            })
        ));
        queue.finish_active();

        queue.enqueue_linear_update(
            t1,
            "id-1".to_string(),
            "AIR-1".to_string(),
            Some("New title".to_string()),
            None,
            None,
            None,
        );
        queue.enqueue_linear_update(
            t1,
            "id-1".to_string(),
            "AIR-1".to_string(),
            None,
            None,
            Some(TaskPriority::Urgent),
            Some(Some("user-42".to_string())),
        );
        assert_eq!(queue.pending_count(), 1);
        let second = queue.pop_next();
        assert!(matches!(
            second,
            Some(SyncOp::PushIssueUpdate {
                title: Some(_),
                priority: Some(TaskPriority::Urgent),
                assignee_id: Some(Some(_)),
                ..
            })
        ));
    }

    #[test]
    fn keychain_space_id_key_is_stable_and_persisted_config_strips_secrets() {
        let sid = SpaceId::new();
        assert_eq!(
            keychain_account_key_for_space(sid, IssueSyncProvider::Linear),
            format!("kanban-linear-api-key-space-{}", sid.0)
        );
        assert_eq!(
            keychain_account_key("My App / Core", IssueSyncProvider::Linear),
            "kanban-linear-api-key-my-app---core"
        );

        let mut cfg = KanbanSyncConfig::default();
        cfg.linear.api_key = "lin_api_secret".to_string();
        cfg.jira.api_token = "jira_secret".to_string();
        let persisted = sanitize_persisted_sync_config(&cfg);
        assert!(persisted.linear.api_key.is_empty());
        assert!(persisted.jira.api_token.is_empty());
    }

    #[test]
    fn active_filter_chips_reflect_all_active_predicates() {
        let mut q = KanbanFilterQuery::default();
        assert!(build_active_filter_chips(&q).is_empty());
        q.search = "auth".to_string();
        q.only_mine = true;
        q.priorities.push(TaskPriority::Urgent);
        q.labels.push("bug".to_string());
        q.projects.push("Core".to_string());
        let chips = build_active_filter_chips(&q);
        assert_eq!(chips.len(), 5);
        assert_eq!(chips[1].label(), "My Issues");
        assert_eq!(chips[2].label(), "Priority: Urgent");
    }

    #[test]
    fn remote_status_differs_skips_matching_and_highlights_triage_or_backlog() {
        let mut task = make_task("Test", "", TaskPriority::Medium, Some("AIR-1"), None, &[]);
        task.column = TaskColumn::Todo;
        assert!(remote_status_differs(&task).is_none());

        if let Some(ext) = &mut task.external {
            ext.remote_status = "Triage".to_string();
        }
        assert_eq!(remote_status_differs(&task), Some(("Triage", None)));
    }

    #[test]
    fn format_comment_count_caps_at_50_plus_and_scoped_group_keys_isolate_modes() {
        assert_eq!(format_comment_count(1), "1");
        assert_eq!(format_comment_count(49), "49");
        assert_eq!(format_comment_count(50), "50+");
        assert_eq!(format_comment_count(120), "50+");

        assert_ne!(
            scoped_group_key(KanbanGroupBy::Status, "todo"),
            scoped_group_key(KanbanGroupBy::Assignee, "todo")
        );
    }
}
