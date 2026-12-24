use crate::components::{MarkdownView, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{ControlSize, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::menu::Item;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Layout as _, SplitStyle, Status as _, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, ClipboardItem, Context, DragMoveEvent, Empty, Entity,
    EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use term_core::inbox::{
    InboxAgentSnapshot, InboxFetchError, InboxNotificationEntry, fetch_github_inbox_prs_checked,
    format_relative_timestamp, inbox_items_from_agents, inbox_items_from_notifications,
    inbox_items_from_task_subtasks, load_archived_ids, load_read_ids, local_task_inbox_items,
    save_read_ids, update_archived_ids,
};
use term_core::{
    InboxItem, InboxSource, KanbanTask, PaneId, SpaceId, inbox_items_from_kanban, now_unix_ms,
};
use term_core::history::Uuid;

const NARROW_VIEWPORT_WIDTH: f32 = 760.0;
const DEFAULT_LIST_WIDTH_PX: f32 = 368.0;
const MIN_LIST_WIDTH_PX: f32 = 250.0;
const MAX_LIST_WIDTH_PX: f32 = 580.0;

/// Per-space Kanban tasks passed into `InboxView` so the Everything Inbox stays live across all Spaces.
#[derive(Debug, Clone, Default)]
pub struct InboxSpaceTasks {
    pub space_id: SpaceId,
    pub space_name: String,
    pub tasks: Vec<KanbanTask>,
}

/// Unified live workspace snapshot pushed from `WorkspaceView` into every mounted `InboxView`.
#[derive(Debug, Clone, Default)]
pub struct InboxLiveFeed {
    pub spaces_tasks: Vec<InboxSpaceTasks>,
    pub agents: Vec<InboxAgentSnapshot>,
    pub notifications: Vec<InboxNotificationEntry>,
}

#[derive(Debug, Clone)]
pub enum InboxViewEvent {
    OpenSettings,
    Focused(PaneId),
    DispatchToAgent { cwd: PathBuf, prompt: String },
    FocusPane { space_id: Option<SpaceId>, pane_id: PaneId },
    OpenKanbanTask { space_id: Option<SpaceId>, task_id: Uuid },
    QuickAddTodo { title: String },
    ToggleTaskComplete { space_id: Option<SpaceId>, task_id: Uuid },
    ClearNotifications,
    RefreshRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InboxFilter {
    All,
    Unread,
    Agents,
    Tasks,
    Todos,
    Notifications,
    Prs,
    Archived,
}

impl InboxFilter {
    const ALL: [Self; 8] = [
        Self::All,
        Self::Unread,
        Self::Agents,
        Self::Tasks,
        Self::Todos,
        Self::Notifications,
        Self::Prs,
        Self::Archived,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Unread => "Unread",
            Self::Agents => "Agents",
            Self::Tasks => "Tasks",
            Self::Todos => "Todos",
            Self::Notifications => "Alerts",
            Self::Prs => "PRs",
            Self::Archived => "Archived",
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::All => "All items (1)",
            Self::Unread => "Unread items (2)",
            Self::Agents => "Live Coding Agents (3)",
            Self::Tasks => "Linear, Jira & local Kanban tasks (4)",
            Self::Todos => "Agent plan steps & task subtasks (5)",
            Self::Notifications => "Notifications, terminal alerts & automations (6)",
            Self::Prs => "GitHub Pull Requests & Issues (7)",
            Self::Archived => "Archived items in this project (8)",
        }
    }

    fn from_shortcut_key(key: &str) -> Option<Self> {
        match key {
            "1" => Some(Self::All),
            "2" => Some(Self::Unread),
            "3" => Some(Self::Agents),
            "4" => Some(Self::Tasks),
            "5" => Some(Self::Todos),
            "6" => Some(Self::Notifications),
            "7" => Some(Self::Prs),
            "8" => Some(Self::Archived),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTone {
    Info,
    Archived,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone)]
struct InboxNotice {
    tone: NoticeTone,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GitHubSyncState {
    Idle,
    Loading,
    Ready,
    Error(InboxFetchError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NarrowPane {
    List,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChecksSeverity {
    Pass,
    Pending,
    Fail,
}

#[derive(Clone, Copy)]
struct InboxSplitDrag(u64);

#[derive(Debug, Clone)]
enum InboxContextAction {
    FocusPane { space_id: Option<SpaceId>, pane_id: PaneId },
    OpenKanban { space_id: Option<SpaceId>, task_id: Uuid },
    ToggleTaskComplete { space_id: Option<SpaceId>, task_id: Uuid },
    DispatchAgent(String),
    ToggleRead(String),
    Archive(String),
    CopyUrl(String),
    OpenUrl(String),
}

struct DiagnosticPresentation {
    tone: NoticeTone,
    glyph: &'static [u8],
    title: &'static str,
    summary: &'static str,
    command_hint: Option<&'static str>,
    raw_detail: Option<String>,
}

/// Unified "Everything" Command Center aggregating live Coding Agents, Tasks (Linear/Jira/Kanban),
/// Todos (Agent Plans & Subtasks), Notifications & Automations, and GitHub PRs.
pub struct InboxView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    pub focus_handle: FocusHandle,
    items: Vec<InboxItem>,
    filter: InboxFilter,
    selected_id: Option<String>,
    narrow_pane: NarrowPane,
    pane_width_px: Rc<Cell<f32>>,
    gh_state: GitHubSyncState,
    gh_notice_dismissed: bool,
    live_feed: InboxLiveFeed,
    github_items: Vec<InboxItem>,
    read_ids: HashSet<String>,
    user_marked_unread: HashSet<String>,
    archived_ids: HashSet<String>,
    last_archive: Option<String>,
    archive_changes: smol::channel::Sender<(HashSet<String>, HashSet<String>)>,
    read_ids_loaded: bool,
    read_save_in_flight: bool,
    read_save_pending: bool,
    search_input: Entity<TextInput>,
    quick_todo_input: Entity<TextInput>,
    notice: Option<InboxNotice>,
    list_width: f32,
    dragging_split: bool,
    list_scroll_handle: ScrollHandle,
    detail_scroll_handle: ScrollHandle,
    context_menu: ContextMenu<Self>,
    window_subs_registered: bool,
    _refresh_task: Option<Task<()>>,
    _load_read_task: Option<Task<()>>,
    _save_read_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<InboxViewEvent> for InboxView {}

impl Focusable for InboxView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl InboxView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        initial_feed: InboxLiveFeed,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let theme_sub = cx.observe_global::<AppThemeState>(|_, cx| cx.notify());
        let search_input = cx.new(|cx| {
            TextInput::new("Search agents, tasks, todos, alerts, PRs…", cx).with_font_size(px(12.0))
        });
        let quick_todo_input = cx.new(|cx| {
            TextInput::new("Add a task or todo… (Enter)", cx).with_font_size(px(12.0))
        });

        // Serialize archive deltas so an immediate restore cannot race its archive.
        // Drain queued changes even if the pane closes before the write completes.
        let (archive_changes, changes) = smol::channel::unbounded::<(HashSet<String>, HashSet<String>)>();
        let archive_root = root_dir.clone();
        cx.spawn(async move |this, cx| {
            while let Ok((add, remove)) = changes.recv().await {
                let root = archive_root.clone();
                let result = cx.background_executor()
                    .spawn(async move { update_archived_ids(&root, &add, &remove) })
                    .await;
                if let Err(err) = result {
                    let _ = this.update(cx, |view, cx| {
                        view.notice = Some(InboxNotice {
                            tone: NoticeTone::Warning,
                            message: format!("Archive change not saved: {err}"),
                        });
                        cx.notify();
                    });
                }
            }
        }).detach();

        let root = root_dir.clone();
        let load_read_task = cx.spawn(async move |this, cx| {
            let (loaded, archives) = cx
                .background_executor()
                .spawn(async move { (load_read_ids(), load_archived_ids(&root)) })
                .await;
            let _ = this.update(cx, |view, cx| {
                match archives {
                    Ok(ids) => view.archived_ids = ids,
                    Err(err) => view.notice = Some(InboxNotice {
                        tone: NoticeTone::Warning,
                        message: format!("Could not load archived items: {err}"),
                    }),
                }
                merge_persisted_read_ids(&mut view.read_ids, &view.user_marked_unread, loaded);
                view.read_ids_loaded = true;
                view.rebuild_items(cx);
                if view.read_save_pending {
                    view.persist_read_ids_async(cx);
                }
                cx.notify();
            });
        });

        let mut view = Self {
            pane_id,
            root_dir,
            focus_handle,
            items: Vec::new(),
            filter: if cx.global::<AppThemeState>().settings.inbox_start_unread {
                InboxFilter::Unread
            } else {
                InboxFilter::All
            },
            selected_id: None,
            narrow_pane: NarrowPane::List,
            pane_width_px: Rc::new(Cell::new(0.0)),
            gh_state: GitHubSyncState::Idle,
            gh_notice_dismissed: false,
            live_feed: initial_feed,
            github_items: Vec::new(),
            read_ids: HashSet::new(),
            user_marked_unread: HashSet::new(),
            archived_ids: HashSet::new(),
            last_archive: None,
            archive_changes,
            read_ids_loaded: false,
            read_save_in_flight: false,
            read_save_pending: false,
            search_input,
            quick_todo_input,
            notice: None,
            list_width: DEFAULT_LIST_WIDTH_PX,
            dragging_split: false,
            list_scroll_handle: ScrollHandle::new(),
            detail_scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            window_subs_registered: false,
            _refresh_task: None,
            _load_read_task: Some(load_read_task),
            _save_read_task: None,
            _subscriptions: vec![theme_sub],
        };
        view.rebuild_items(cx);
        view.refresh_async(cx);
        view
    }

    pub fn display_title(&self) -> SharedString {
        let unread = self.unread_count();
        if unread > 0 {
            SharedString::from(format!("inbox ({unread})"))
        } else {
            SharedString::from("inbox")
        }
    }

    pub fn sync_live_feed(&mut self, feed: InboxLiveFeed, cx: &mut Context<Self>) {
        self.live_feed = feed;
        self.rebuild_items(cx);
        cx.notify();
    }

    pub fn refresh_async(&mut self, cx: &mut Context<Self>) {
        let root = self.root_dir.clone();
        self.gh_state = GitHubSyncState::Loading;
        self.gh_notice_dismissed = false;
        cx.emit(InboxViewEvent::RefreshRequested);
        cx.notify();
        self._refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fetch_github_inbox_prs_checked(&root) })
                .await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(gh_items) => {
                        view.github_items = gh_items;
                        view.gh_state = GitHubSyncState::Ready;
                    }
                    Err(err) => {
                        view.github_items.clear();
                        view.gh_state = GitHubSyncState::Error(err);
                    }
                }
                view.rebuild_items(cx);
                cx.notify();
            });
        }));
    }

    fn persist_read_ids_async(&mut self, cx: &mut Context<Self>) {
        let Some(mut snapshot) = begin_read_save(
            &self.read_ids,
            self.read_ids_loaded,
            &mut self.read_save_in_flight,
            &mut self.read_save_pending,
        ) else {
            return;
        };

        self._save_read_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let to_save = snapshot;
                let result = cx
                    .background_executor()
                    .spawn(async move { save_read_ids(&to_save) })
                    .await;

                let next_snapshot = this
                    .update(cx, |view, cx| {
                        if let Err(err) = result {
                            view.notice = Some(InboxNotice {
                                tone: NoticeTone::Warning,
                                message: format!("Could not persist inbox read state: {err}"),
                            });
                            cx.notify();
                        }
                        finish_read_save_step(
                            &view.read_ids,
                            &mut view.read_save_in_flight,
                            &mut view.read_save_pending,
                        )
                    })
                    .ok()
                    .flatten();

                match next_snapshot {
                    Some(next) => snapshot = next,
                    None => break,
                }
            }
        }));
    }

    fn unread_count(&self) -> usize {
        self.count_for_filter(InboxFilter::Unread)
    }

    fn urgent_unread_count(&self) -> usize {
        self.items.iter().filter(|item| {
            item.is_urgent && item.unread && !self.archived_ids.contains(&item.id)
        }).count()
    }

    fn count_for_filter(&self, filter: InboxFilter) -> usize {
        self.items.iter().filter(|item| in_filter(item, &self.archived_ids, filter)).count()
    }

    fn has_urgent_for_filter(&self, filter: InboxFilter) -> bool {
        self.items.iter().any(|item| {
            item.is_urgent && item.unread && in_filter(item, &self.archived_ids, filter)
        })
    }

    fn notification_count(&self) -> usize {
        self.count_for_filter(InboxFilter::Notifications)
    }

    fn search_query(&self, cx: &gpui::App) -> String {
        self.search_input.read(cx).value().trim().to_string()
    }

    fn rebuild_items(&mut self, cx: &gpui::App) {
        let agent_items = inbox_items_from_agents(&self.live_feed.agents);
        let notification_items = inbox_items_from_notifications(&self.live_feed.notifications);

        let multi_space = self.live_feed.spaces_tasks.len() > 1;
        let mut task_and_subtask_items = Vec::new();
        for space in &self.live_feed.spaces_tasks {
            let space_label = space.space_name.trim();
            for mut item in inbox_items_from_kanban(&space.tasks)
                .into_iter()
                .chain(local_task_inbox_items(&space.tasks))
                .chain(inbox_items_from_task_subtasks(&space.tasks, space.space_id))
            {
                if item.space_id.is_none() {
                    item.space_id = Some(space.space_id);
                }
                if multi_space
                    && !space_label.is_empty()
                    && !item
                        .labels
                        .iter()
                        .any(|l| l.eq_ignore_ascii_case(space_label))
                {
                    item.labels.push(space_label.to_string());
                }
                task_and_subtask_items.push(item);
            }
        }

        let total_cap = agent_items.len()
            + notification_items.len()
            + task_and_subtask_items.len()
            + self.github_items.len();
        let mut merged = Vec::with_capacity(total_cap);
        let mut seen = HashSet::new();

        for mut item in agent_items
            .into_iter()
            .chain(notification_items)
            .chain(task_and_subtask_items)
            .chain(self.github_items.iter().cloned())
        {
            if !seen.insert(item.id.clone()) {
                continue;
            }
            if self.read_ids.contains(&item.id) {
                item.unread = false;
            } else if self.user_marked_unread.contains(&item.id) {
                item.unread = true;
            }
            merged.push(item);
        }

        sort_inbox_items(&mut merged);

        self.items = merged;
        self.ensure_valid_selection(cx);
    }

    fn filtered_items(&self, cx: &gpui::App) -> Vec<&InboxItem> {
        let query = self.search_query(cx);
        filter_inbox_items(&self.items, &self.archived_ids, self.filter, &query)
    }

    fn ensure_valid_selection(&mut self, cx: &gpui::App) {
        let visible_ids: Vec<String> = self
            .filtered_items(cx)
            .into_iter()
            .map(|item| item.id.clone())
            .collect();

        let still_visible = self
            .selected_id
            .as_ref()
            .is_some_and(|id| visible_ids.iter().any(|candidate| candidate == id));

        if !still_visible {
            self.selected_id = visible_ids.into_iter().next();
            if self.selected_id.is_none() {
                self.narrow_pane = NarrowPane::List;
            }
        }
    }

    fn selected_item(&self) -> Option<&InboxItem> {
        let selected_id = self.selected_id.as_deref()?;
        self.items.iter().find(|item| item.id == selected_id)
    }

    pub(crate) fn show_notifications(&mut self, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.clear(cx));
        self.narrow_pane = NarrowPane::List;
        self.set_filter(InboxFilter::Notifications, cx);
    }

    fn set_filter(&mut self, filter: InboxFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.ensure_valid_selection(cx);
        cx.notify();
    }

    fn submit_quick_todo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.quick_todo_input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        self.quick_todo_input.update(cx, |input, cx| input.clear(cx));
        cx.emit(InboxViewEvent::QuickAddTodo {
            title: title.clone(),
        });
        self.notice = Some(InboxNotice {
            tone: NoticeTone::Success,
            message: format!("Added \"{}\" to Tasks.", truncate_chars(&title, 48)),
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn select_item(&mut self, item_id: String, open_detail: bool, cx: &mut Context<Self>) {
        self.selected_id = Some(item_id);
        if open_detail {
            self.narrow_pane = NarrowPane::Detail;
        }
        self.notice = None;
        cx.notify();
    }

    fn select_relative(&mut self, delta: isize, cx: &mut Context<Self>) {
        let visible_ids: Vec<String> = self
            .filtered_items(cx)
            .into_iter()
            .map(|item| item.id.clone())
            .collect();
        if visible_ids.is_empty() {
            return;
        }
        let current_idx = self
            .selected_id
            .as_deref()
            .and_then(|id| visible_ids.iter().position(|candidate| candidate == id));

        let next_idx = match current_idx {
            Some(idx) => {
                if delta >= 0 {
                    (idx + (delta as usize)).min(visible_ids.len().saturating_sub(1))
                } else {
                    idx.saturating_sub(delta.unsigned_abs())
                }
            }
            None => 0,
        };

        if let Some(next_id) = visible_ids.get(next_idx).cloned() {
            self.selected_id = Some(next_id);
            self.notice = None;
            cx.notify();
        }
    }

    fn toggle_read(&mut self, item_id: &str, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(item) = self.items.iter_mut().find(|item| item.id == item_id) {
            changed = true;
            if item.unread {
                item.unread = false;
                self.read_ids.insert(item.id.clone());
                self.user_marked_unread.remove(&item.id);
            } else {
                item.unread = true;
                self.read_ids.remove(&item.id);
                self.user_marked_unread.insert(item.id.clone());
            }
        }
        if changed {
            sort_inbox_items(&mut self.items);
            self.ensure_valid_selection(cx);
            self.persist_read_ids_async(cx);
            cx.notify();
        }
    }

    fn mark_visible_read(&mut self, cx: &mut Context<Self>) {
        if !self.read_ids_loaded {
            return;
        }
        let query = self.search_query(cx);
        let changed = mark_matching_read(
            &mut self.items,
            &mut self.read_ids,
            &mut self.user_marked_unread,
            &self.archived_ids,
            self.filter,
            &query,
        );
        if changed > 0 {
            self.ensure_valid_selection(cx);
            self.persist_read_ids_async(cx);
            self.notice = Some(InboxNotice {
                tone: NoticeTone::Success,
                message: format!(
                    "Marked {} {} as read.",
                    changed,
                    if changed == 1 { "item" } else { "items" }
                ),
            });
            cx.notify();
        }
    }

    fn archive_item(&mut self, item_id: &str, cx: &mut Context<Self>) {
        if !self.read_ids_loaded {
            return;
        }
        let visible = self.filtered_items(cx);
        let Some(item) = visible.iter().find(|item| item.id == item_id) else {
            return;
        };
        let key = item.key.clone();
        let ids: Vec<_> = visible.iter().map(|item| item.id.clone()).collect();
        if self.selected_id.as_deref() == Some(item_id) {
            self.selected_id = next_selection_after_removal(&ids, item_id);
        }
        let change = HashSet::from([item_id.to_string()]);
        if self.archived_ids.remove(item_id) {
            self.save_archive_change(HashSet::new(), change, format!("Restored {key}."), cx);
        } else {
            self.archived_ids.insert(item_id.to_string());
            self.save_archive_change(change, HashSet::new(), format!("Archived {key}."), cx);
        }
    }

    fn restore_visible(&mut self, cx: &mut Context<Self>) {
        if self.filter != InboxFilter::Archived {
            return;
        }
        let ids: HashSet<_> = self.filtered_items(cx).iter().map(|item| item.id.clone()).collect();
        let count = ids.len();
        self.archived_ids.retain(|id| !ids.contains(id));
        self.save_archive_change(HashSet::new(), ids, format!("Restored {count} items."), cx);
    }

    fn save_archive_change(
        &mut self,
        add: HashSet<String>,
        remove: HashSet<String>,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.last_archive = add.iter().next().cloned();
        let tone = if self.last_archive.is_some() { NoticeTone::Archived } else { NoticeTone::Info };
        self.notice = Some(if self.archive_changes.try_send((add, remove)).is_ok() {
            InboxNotice { tone, message }
        } else {
            InboxNotice { tone: NoticeTone::Warning, message: "Archive change not saved.".into() }
        });
        self.ensure_valid_selection(cx);
        cx.notify();
    }

    fn clear_notifications(&mut self, cx: &mut Context<Self>) {
        cx.emit(InboxViewEvent::ClearNotifications);
        self.notice = Some(InboxNotice {
            tone: NoticeTone::Info,
            message: "Cleared workspace alerts.".to_string(),
        });
        cx.notify();
    }

    fn focus_item_pane(&mut self, space_id: Option<SpaceId>, pane_id: PaneId, cx: &mut Context<Self>) {
        cx.emit(InboxViewEvent::FocusPane { space_id, pane_id });
    }

    fn open_item_kanban(&mut self, space_id: Option<SpaceId>, task_id: Uuid, cx: &mut Context<Self>) {
        cx.emit(InboxViewEvent::OpenKanbanTask { space_id, task_id });
    }

    fn toggle_item_task_complete(
        &mut self,
        space_id: Option<SpaceId>,
        task_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        cx.emit(InboxViewEvent::ToggleTaskComplete { space_id, task_id });
    }

    fn jump_selected_primary_target(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        if let Some(pane_id) = item.pane_id
            && matches!(
                item.source,
                InboxSource::Agent | InboxSource::Notification | InboxSource::Automation
            )
        {
            self.focus_item_pane(item.space_id, pane_id, cx);
        } else if let Some(task_id) = item.task_id {
            self.open_item_kanban(item.space_id, task_id, cx);
        } else if let Some(pane_id) = item.pane_id {
            self.focus_item_pane(item.space_id, pane_id, cx);
        } else if is_safe_http_url(&item.url) {
            self.open_in_browser(&item.url, cx);
        }
    }

    fn copy_text(&mut self, text: String, label: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some(InboxNotice {
            tone: NoticeTone::Success,
            message: format!("Copied {label} to clipboard."),
        });
        cx.notify();
    }

    fn open_in_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        if !is_safe_http_url(trimmed) {
            self.notice = Some(InboxNotice {
                tone: NoticeTone::Warning,
                message: "Blocked opening non-HTTP(S) URL.".to_string(),
            });
            cx.notify();
            return;
        }
        #[cfg(target_os = "macos")]
        let spawn_res = Command::new("open").args(["--", trimmed]).spawn();
        #[cfg(not(target_os = "macos"))]
        let spawn_res = Command::new("xdg-open").arg(trimmed).spawn();

        match spawn_res {
            Ok(_) => {
                self.notice = None;
                cx.notify();
            }
            Err(err) => {
                self.notice = Some(InboxNotice {
                    tone: NoticeTone::Danger,
                    message: format!("Failed to open browser URL: {err}"),
                });
                cx.notify();
            }
        }
    }

    fn dispatch_item_to_agent(
        &mut self,
        item: InboxItem,
        prompt: String,
        notice_label: String,
        cx: &mut Context<Self>,
    ) {
        if item.unread {
            self.read_ids.insert(item.id.clone());
            self.user_marked_unread.remove(&item.id);
            if let Some(target) = self.items.iter_mut().find(|entry| entry.id == item.id) {
                target.unread = false;
            }
            self.persist_read_ids_async(cx);
        }
        self.notice = Some(InboxNotice {
            tone: NoticeTone::Success,
            message: notice_label,
        });
        cx.emit(InboxViewEvent::DispatchToAgent {
            cwd: self.root_dir.clone(),
            prompt,
        });
        cx.notify();
    }

    fn dispatch_selected_to_agent(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        let prompt = build_agent_dispatch_prompt(&item);
        let msg = format!(
            "Dispatched {} ({}) to Coding Agent.",
            item.key,
            item.source.label()
        );
        self.dispatch_item_to_agent(item, prompt, msg, cx);
    }

    fn dispatch_selected_pr_diff_to_agent(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        let prompt = build_pr_diff_review_prompt(&item);
        let msg = format!(
            "Dispatched focused diff review for {} to Coding Agent.",
            item.key
        );
        self.dispatch_item_to_agent(item, prompt, msg, cx);
    }

    fn open_row_context_menu(
        &mut self,
        item: InboxItem,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_safe_url = is_safe_http_url(&item.url);
        let dispatch_label = if item.source == InboxSource::GitHubPr {
            "Review with Agent"
        } else {
            "Ask Emu"
        };
        let read_label = if item.unread {
            "Mark Read"
        } else {
            "Mark Unread"
        };
        let read_icon = if item.unread {
            glyph::MailOpen
        } else {
            glyph::Mail
        };

        let mut menu_items = Vec::new();
        let mut actions: Vec<Option<InboxContextAction>> = Vec::new();

        if let Some(pane_id) = item.pane_id {
            menu_items.push(
                Item::action(if item.source == InboxSource::Agent {
                    "Jump to Agent Pane"
                } else {
                    "Jump to Pane"
                })
                .with_icon(glyph::ArrowUpRight)
                .with_keystroke("g"),
            );
            actions.push(Some(InboxContextAction::FocusPane {
                space_id: item.space_id,
                pane_id,
            }));
        }

        if let Some(task_id) = item.task_id {
            menu_items.push(
                Item::action("Open in Kanban")
                    .with_icon(glyph::Kanban)
                    .with_keystroke("g"),
            );
            actions.push(Some(InboxContextAction::OpenKanban {
                space_id: item.space_id,
                task_id,
            }));

            let done_label = if item.state.eq_ignore_ascii_case("Done") {
                "Reopen Task"
            } else {
                "Mark Done"
            };
            menu_items.push(Item::action(done_label).with_icon(glyph::Check));
            actions.push(Some(InboxContextAction::ToggleTaskComplete {
                space_id: item.space_id,
                task_id,
            }));
        }

        if !menu_items.is_empty() {
            menu_items.push(Item::Separator);
            actions.push(None);
        }

        menu_items.push(
            Item::action(dispatch_label)
                .with_icon(glyph::Sparkles)
                .with_keystroke("a"),
        );
        actions.push(Some(InboxContextAction::DispatchAgent(item.id.clone())));

        menu_items.push(
            Item::action(read_label)
                .with_icon(read_icon)
                .with_keystroke("m"),
        );
        actions.push(Some(InboxContextAction::ToggleRead(item.id.clone())));

        menu_items.push(
            Item::action(if self.filter == InboxFilter::Archived { "Restore" } else { "Archive" })
                .with_icon(glyph::Archive)
                .with_keystroke("e"),
        );
        actions.push(Some(InboxContextAction::Archive(item.id.clone())));

        menu_items.push(Item::Separator);
        actions.push(None);

        menu_items.push(
            Item::action("Copy URL")
                .with_icon(glyph::Copy)
                .disabled(!has_safe_url),
        );
        actions.push(Some(InboxContextAction::CopyUrl(item.url.clone())));

        menu_items.push(
            Item::action("Open in Browser")
                .with_icon(glyph::ExternalLink)
                .with_keystroke("o")
                .disabled(!has_safe_url),
        );
        actions.push(Some(InboxContextAction::OpenUrl(item.url.clone())));

        self.context_menu.open(
            (),
            Place::At(position),
            menu_items,
            move |view: &mut InboxView, path: &[usize], _, cx| {
                let Some(&idx) = path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    InboxContextAction::FocusPane { space_id, pane_id } => {
                        view.focus_item_pane(space_id, pane_id, cx);
                    }
                    InboxContextAction::OpenKanban { space_id, task_id } => {
                        view.open_item_kanban(space_id, task_id, cx);
                    }
                    InboxContextAction::ToggleTaskComplete { space_id, task_id } => {
                        view.toggle_item_task_complete(space_id, task_id, cx);
                    }
                    InboxContextAction::DispatchAgent(id) => {
                        if let Some(target) = view.items.iter().find(|i| i.id == id).cloned() {
                            let prompt = build_agent_dispatch_prompt(&target);
                            let msg = format!(
                                "Dispatched {} ({}) to Coding Agent.",
                                target.key,
                                target.source.label()
                            );
                            view.dispatch_item_to_agent(target, prompt, msg, cx);
                        }
                    }
                    InboxContextAction::ToggleRead(id) => {
                        view.toggle_read(&id, cx);
                    }
                    InboxContextAction::Archive(id) => {
                        view.archive_item(&id, cx);
                    }
                    InboxContextAction::CopyUrl(url) => {
                        if is_safe_http_url(&url) {
                            view.copy_text(url, "URL", cx);
                        }
                    }
                    InboxContextAction::OpenUrl(url) => {
                        view.open_in_browser(&url, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_input.read(cx).focus_handle(cx).is_focused(window)
            || self
                .quick_todo_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }

        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        if self.context_menu.is_open() {
            if key == "escape" && !mods.platform && !mods.control && !mods.alt {
                ContextMenu::close(self, |v| &mut v.context_menu, cx);
                cx.stop_propagation();
            }
            return;
        }

        if mods.platform || mods.control || mods.alt {
            return;
        }

        if !mods.shift
            && let Some(filter) = InboxFilter::from_shortcut_key(key.as_str())
        {
            self.set_filter(filter, cx);
            cx.stop_propagation();
            return;
        }

        match (key.as_str(), mods.shift) {
            ("j", false) | ("down", false) => {
                self.select_relative(1, cx);
                cx.stop_propagation();
            }
            ("k", false) | ("up", false) => {
                self.select_relative(-1, cx);
                cx.stop_propagation();
            }
            ("m", false) => {
                if let Some(id) = self.selected_id.clone() {
                    self.toggle_read(&id, cx);
                }
                cx.stop_propagation();
            }
            ("m", true) => {
                self.mark_visible_read(cx);
                cx.stop_propagation();
            }
            ("g", false) => {
                self.jump_selected_primary_target(cx);
                cx.stop_propagation();
            }
            ("a", false) => {
                self.dispatch_selected_to_agent(cx);
                cx.stop_propagation();
            }
            ("o", false) => {
                if let Some(url) = self.selected_item().map(|item| item.url.clone()) {
                    self.open_in_browser(&url, cx);
                }
                cx.stop_propagation();
            }
            ("e", false) => {
                if let Some(id) = self.selected_id.clone() {
                    self.archive_item(&id, cx);
                }
                cx.stop_propagation();
            }
            ("r", false) => {
                self.refresh_async(cx);
                cx.stop_propagation();
            }
            ("n", false) => {
                self.quick_todo_input
                    .update(cx, |input, cx| input.focus(window, cx));
                cx.stop_propagation();
            }
            ("/", false) => {
                self.search_input
                    .update(cx, |input, cx| input.focus(window, cx));
                cx.stop_propagation();
            }
            ("enter", false) => {
                if self.selected_id.is_some() {
                    self.narrow_pane = NarrowPane::Detail;
                    cx.notify();
                } else {
                    self.select_relative(0, cx);
                }
                cx.stop_propagation();
            }
            ("escape", _) => {
                if self.context_menu.is_open() {
                    ContextMenu::close(self, |v| &mut v.context_menu, cx);
                    cx.stop_propagation();
                } else if !self.search_input.read(cx).value().is_empty() {
                    self.search_input.update(cx, |input, cx| input.clear(cx));
                    self.ensure_valid_selection(cx);
                    cx.notify();
                    cx.stop_propagation();
                } else if self.narrow_pane == NarrowPane::Detail {
                    self.narrow_pane = NarrowPane::List;
                    cx.notify();
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn render_notice_strip(
        &self,
        notice: &InboxNotice,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let dismiss = div()
            .id(("inbox-banner-dismiss", pane_key))
            .ml_auto()
            .flex_none()
            .size(px(20.0))
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(|window, cx| Tooltip::text("Dismiss", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.notice = None;
                cx.notify();
            }))
            .child(
                bicons::icon(glyph::X)
                    .size(px(12.0))
                    .text_color(bt.text_muted),
            );

        let strip = match notice.tone {
            NoticeTone::Danger => bt
                .error_strip(notice.message.clone())
                .mt(px(0.0))
                .items_center()
                .child(dismiss),
            NoticeTone::Warning => bt
                .warning_strip(notice.message.clone())
                .mt(px(0.0))
                .items_center()
                .child(dismiss),
            NoticeTone::Success => div()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(BezelTheme::surface_radius()))
                .border_1()
                .border_color(bt.success.opacity(0.24))
                .bg(bt.success.opacity(0.08))
                .text_style(TextStyle::Callout)
                .text_color(bt.success_muted)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::CircleCheck)
                        .size(px(14.0))
                        .text_color(bt.success),
                )
                .child(div().flex_1().min_w_0().child(notice.message.clone()))
                .child(dismiss),
            NoticeTone::Archived | NoticeTone::Info => div()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(BezelTheme::surface_radius()))
                .border_1()
                .border_color(bt.border)
                .bg(bt.surface_card)
                .text_style(TextStyle::Callout)
                .text_color(bt.text_muted)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::Info)
                        .size(px(14.0))
                        .text_color(bt.accent),
                )
                .child(div().flex_1().min_w_0().child(notice.message.clone()))
                .when(notice.tone == NoticeTone::Archived, |el| {
                    el.child(
                        bt.button("Undo", ButtonStyle::Ghost, None)
                            .id(("inbox-undo-archive", pane_key))
                            .control_size(ControlSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.last_archive.take()
                                    && this.archived_ids.remove(&id)
                                {
                                    this.save_archive_change(
                                        HashSet::new(), HashSet::from([id]), "Archive undone.".into(), cx,
                                    );
                                }
                            })),
                    )
                })
                .child(dismiss),
        };

        div()
            .px(px(12.0))
            .pt(px(8.0))
            .flex_none()
            .child(strip)
            .into_any_element()
    }

    fn render_diagnostic_banner(
        &self,
        err: &InboxFetchError,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let diag = present_diagnostic(err);
        let hover_bg = bt.element_hover;

        let actions = div()
            .flex_none()
            .ml_auto()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                bt.button("Retry", ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("inbox-diag-retry", pane_key))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_async(cx);
                    })),
            )
            .child(
                div()
                    .id(("inbox-diag-dismiss", pane_key))
                    .size(px(22.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Dismiss GitHub status", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.gh_notice_dismissed = true;
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::X)
                            .size(px(12.0))
                            .text_color(bt.text_muted),
                    ),
            );

        let message = match diag.command_hint {
            Some(cmd) => format!("{} — {} ({cmd})", diag.title, diag.summary),
            None => format!("{} — {}", diag.title, diag.summary),
        };

        let strip = match diag.tone {
            NoticeTone::Danger => bt
                .error_strip(message)
                .mt(px(0.0))
                .items_center()
                .child(actions),
            NoticeTone::Warning | NoticeTone::Info | NoticeTone::Archived | NoticeTone::Success => bt
                .warning_strip(message)
                .mt(px(0.0))
                .items_center()
                .child(actions),
        };

        div()
            .flex_none()
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .child(strip)
            .into_any_element()
    }

    fn render_setup_empty_card(
        &self,
        err: &InboxFetchError,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let diag = present_diagnostic(err);
        let has_other_items = !self.items.is_empty();

        div()
            .flex_none()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(bt.empty_state(diag.glyph, diag.title, diag.summary).py(px(16.0)))
            .when_some(diag.command_hint, |el, cmd| {
                el.child(
                    div()
                        .max_w(px(320.0))
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bicons::icon(glyph::Terminal)
                                .size(px(13.0))
                                .text_color(bt.accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(11.0))
                                .text_color(bt.text)
                                .truncate()
                                .child(cmd),
                        ),
                )
            })
            .when_some(diag.raw_detail, |el, detail| {
                el.child(
                    div()
                        .max_w(px(320.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_faint)
                        .child(truncate_chars(&detail, 140)),
                )
            })
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        bt.button("Retry GitHub Sync", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-empty-retry", pane_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_async(cx);
                            })),
                    )
                    .when(has_other_items, |el| {
                        el.child(
                            bt.button("Back to All", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-empty-view-all", pane_key))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_filter(InboxFilter::All, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_filter_tabs(&self, pane_key: u64, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.element_hover;

        div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(4.0))
            .children(InboxFilter::ALL.into_iter().enumerate().map(|(idx, tab)| {
                let active = self.filter == tab;
                let count = self.count_for_filter(tab);
                let urgent = self.has_urgent_for_filter(tab);
                let tip: SharedString = tab.tooltip().into();

                div()
                    .id(SharedString::from(format!("inbox-tab-{pane_key}-{idx}")))
                    .flex_none()
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .when(active, |el| el.bg(bt.element_active))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_filter(tab, cx);
                    }))
                    .when(urgent && !active, |el| el.child(status_dot(bt.danger)))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(tab.label()),
                    )
                    .when(count > 0, |el| {
                        el.child(
                            div()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(10.0))
                                .text_color(if urgent {
                                    bt.danger
                                } else if active {
                                    bt.accent
                                } else {
                                    bt.text_faint
                                })
                                .child(count.to_string()),
                        )
                    })
            }))
            .into_any_element()
    }

    fn render_item_row(
        &self,
        item: &InboxItem,
        idx: usize,
        selected: bool,
        now_ms: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let item_id = item.id.clone();
        let read_item_id = item.id.clone();
        let open_url = item.url.clone();
        let has_safe_url = is_safe_http_url(&open_url);
        let jump_pane = item.pane_id;
        let jump_space = item.space_id;
        let toggle_task = item.task_id;
        let is_done_task = item.state.eq_ignore_ascii_case("Done");
        let ctx_item = item.clone();
        let hover_bg = bt.element_hover;
        let row_group = SharedString::from(format!("inbox-row-grp-{pane_key}-{idx}"));

        let rel_time = item
            .updated_ms
            .map(|ts| format_relative_timestamp(ts, now_ms))
            .filter(|s| !s.is_empty());

        let meta_detail = if let Some(author) = item.author.as_deref() {
            if matches!(
                item.source,
                InboxSource::Agent | InboxSource::Todo | InboxSource::Notification | InboxSource::Automation
            ) {
                Some(truncate_chars(author, 22))
            } else {
                Some(format!("@{author}"))
            }
        } else if let Some(branch) = item.branch.as_deref() {
            Some(truncate_chars(branch, 22))
        } else {
            item.labels.first().cloned()
        };

        let checks_color = item
            .checks_summary
            .as_deref()
            .map(|c| checks_color(checks_severity(c), bt));

        let read_tip: SharedString = if item.unread {
            "Mark Read (m)".into()
        } else {
            "Mark Unread (m)".into()
        };

        let row_action_tint = if selected {
            bt.element_active
        } else {
            hover_bg
        };

        let quick_actions = div()
            .absolute()
            .top(px(6.0))
            .right(px(6.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.surface)
            .opacity(0.0)
            .group_hover(row_group.clone(), |s| s.opacity(1.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .px(px(3.0))
                    .py(px(1.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(row_action_tint)
                    .when_some(jump_pane, |el, pid| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("inbox-q-jump-{pane_key}-{idx}")))
                                .size(px(20.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| Tooltip::text("Jump to Pane (g)", window, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.focus_item_pane(jump_space, pid, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::ArrowUpRight)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                ),
                        )
                    })
                    .when_some(toggle_task, |el, tid| {
                        let done_tip: SharedString = if is_done_task {
                            "Reopen Task".into()
                        } else {
                            "Mark Done".into()
                        };
                        el.child(
                            div()
                                .id(SharedString::from(format!("inbox-q-done-{pane_key}-{idx}")))
                                .size(px(20.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(move |window, cx| Tooltip::text(done_tip.clone(), window, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_item_task_complete(jump_space, tid, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Check)
                                        .size(px(12.0))
                                        .text_color(if is_done_task {
                                            bt.text_muted
                                        } else {
                                            bt.success
                                        }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("inbox-q-read-{pane_key}-{idx}")))
                            .size(px(20.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| Tooltip::text(read_tip.clone(), window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_read(&read_item_id, cx);
                            }))
                            .child(
                                bicons::icon(if item.unread {
                                    glyph::MailOpen
                                } else {
                                    glyph::Mail
                                })
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                            ),
                    )
                    .when(has_safe_url, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("inbox-q-open-{pane_key}-{idx}")))
                                .size(px(20.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Open in Browser (o)", window, cx)
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_in_browser(&open_url, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::ExternalLink)
                                        .size(px(11.5))
                                        .text_color(bt.text_muted),
                                ),
                        )
                    }),
            );

        let indicator_dot = if item.is_urgent && item.unread {
            status_dot(bt.danger).into_any_element()
        } else if item.unread {
            status_dot(bt.accent).into_any_element()
        } else {
            div().flex_none().size(px(6.0)).into_any_element()
        };

        div()
            .id(SharedString::from(format!("inbox-row-{pane_key}-{idx}")))
            .group(row_group)
            .flex_none()
            .relative()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .when(selected, |el| el.bg(bt.element_active))
            .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.select_item(item_id.clone(), true, cx);
            }))
            .on_secondary_press(cx.listener(move |this, position, window, cx| {
                this.selected_id = Some(ctx_item.id.clone());
                this.open_row_context_menu(ctx_item.clone(), *position, window, cx);
                cx.stop_propagation();
            }))
            // Line 1: Indicator dot + Title | Relative timestamp
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(indicator_dot)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_style(TextStyle::Body)
                                    .text_size(px(12.5))
                                    .font_weight(if item.unread {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if selected || item.unread {
                                        bt.text
                                    } else {
                                        bt.text_muted
                                    })
                                    .truncate()
                                    .child(if item.title.trim().is_empty() {
                                        "(Untitled item)".to_string()
                                    } else {
                                        item.title.clone()
                                    }),
                            ),
                    )
                    .when_some(rel_time, |el, label| {
                        el.child(
                            div()
                                .flex_none()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(label),
                        )
                    }),
            )
            // Line 2: Semantic source icon + Mono key + Context | CI/urgent dot + State label
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .pl(px(13.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(
                                bicons::icon(source_glyph(item.source))
                                    .size(px(11.5))
                                    .text_color(source_color(item, bt)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(ui_font_mono(bt))
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child(item.key.clone()),
                            )
                            .when_some(meta_detail, |el, detail| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .child("·"),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_faint)
                                        .truncate()
                                        .child(detail),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when_some(checks_color, |el, color| el.child(status_dot(color)))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(state_color(&item.state, bt))
                                    .child(item.state.clone()),
                            ),
                    ),
            )
            .child(quick_actions)
            .into_any_element()
    }

    fn render_inspector_action_bar(
        &self,
        item: &InboxItem,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item_id = item.id.clone();
        let archive_id = item.id.clone();
        let restoring = self.filter == InboxFilter::Archived;
        let item_url = item.url.clone();
        let has_safe_url = is_safe_http_url(&item_url);
        let is_pr_with_branch = item.source == InboxSource::GitHubPr && item.branch.is_some();
        let checkout_cmd = build_pr_checkout_command(item);
        let is_done_task = item.state.eq_ignore_ascii_case("Done");
        let space_id = item.space_id;

        let mut bar = div()
            .w_full()
            .flex_none()
            .px(px(20.0))
            .py(px(8.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(7.0));

        match item.source {
            InboxSource::Agent => {
                if let Some(pid) = item.pane_id {
                    bar = bar.child(
                        bt.button("Jump to Agent Pane", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-jump-agent", pane_key))
                            .tooltip(|window, cx| {
                                Tooltip::text("Switch directly to this Agent pane (g)", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_item_pane(space_id, pid, cx);
                            })),
                    );
                }
            }
            InboxSource::Todo => {
                if let Some(tid) = item.task_id {
                    bar = bar
                        .child(
                            bt.button("Open in Kanban", ButtonStyle::Prominent, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-open-kanban", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Open parent task in Kanban (g)", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_item_kanban(space_id, tid, cx);
                                })),
                        )
                        .child(
                            bt.button(
                                if is_done_task { "Reopen" } else { "Mark Done" },
                                ButtonStyle::Secondary,
                                None,
                            )
                            .control_size(ControlSize::Small)
                            .id(("inbox-toggle-done", pane_key))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_item_task_complete(space_id, tid, cx);
                            })),
                        )
                        .child(
                            bt.button("Ask Emu", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-dispatch-agent", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Launch Coding Agent on this todo (a)", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dispatch_selected_to_agent(cx);
                                })),
                        );
                } else if let Some(pid) = item.pane_id {
                    bar = bar.child(
                        bt.button("Jump to Agent Pane", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-jump-agent", pane_key))
                            .tooltip(|window, cx| {
                                Tooltip::text("Switch directly to this Agent pane (g)", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_item_pane(space_id, pid, cx);
                            })),
                    );
                }
            }
            InboxSource::Notification | InboxSource::Automation => {
                if let Some(pid) = item.pane_id {
                    bar = bar.child(
                        bt.button("Jump to Pane", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-jump-pane", pane_key))
                            .tooltip(|window, cx| {
                                Tooltip::text("Jump to the source pane (g)", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_item_pane(space_id, pid, cx);
                            })),
                    );
                }
                bar = bar.child(
                    bt.button(
                        "Ask Emu",
                        if item.pane_id.is_some() {
                            ButtonStyle::Secondary
                        } else {
                            ButtonStyle::Prominent
                        },
                        None,
                    )
                    .control_size(ControlSize::Small)
                    .id(("inbox-dispatch-agent", pane_key))
                    .tooltip(|window, cx| {
                        Tooltip::text("Investigate with Coding Agent (a)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dispatch_selected_to_agent(cx);
                    })),
                );
            }
            InboxSource::Linear | InboxSource::Jira | InboxSource::LocalTask => {
                if let Some(tid) = item.task_id {
                    bar = bar
                        .child(
                            bt.button("Open in Kanban", ButtonStyle::Prominent, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-open-kanban", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Open task board in Kanban (g)", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_item_kanban(space_id, tid, cx);
                                })),
                        )
                        .child(
                            bt.button(
                                if is_done_task { "Reopen" } else { "Mark Done" },
                                ButtonStyle::Secondary,
                                None,
                            )
                            .control_size(ControlSize::Small)
                            .id(("inbox-toggle-done", pane_key))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_item_task_complete(space_id, tid, cx);
                            })),
                        );
                }
                if let Some(pid) = item.pane_id {
                    bar = bar.child(
                        bt.button("Jump to Agent", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-jump-linked-agent", pane_key))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_item_pane(space_id, pid, cx);
                            })),
                    );
                }
                bar = bar.child(
                    bt.button(
                        "Ask Emu",
                        if item.task_id.is_some() {
                            ButtonStyle::Secondary
                        } else {
                            ButtonStyle::Prominent
                        },
                        None,
                    )
                    .control_size(ControlSize::Small)
                    .id(("inbox-dispatch-agent", pane_key))
                    .tooltip(|window, cx| Tooltip::text("Work on task with Coding Agent (a)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dispatch_selected_to_agent(cx);
                    })),
                );
                if has_safe_url {
                    let url_clone = item_url.clone();
                    bar = bar.child(
                        bt.button("Open in Browser", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-open-browser", pane_key))
                            .tooltip(|window, cx| Tooltip::text("Open in Browser (o)", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_in_browser(&url_clone, cx);
                            })),
                    );
                }
            }
            InboxSource::GitHubPr | InboxSource::GitHubIssue => {
                if is_pr_with_branch {
                    bar = bar
                        .child(
                            bt.button("Review Diff", ButtonStyle::Prominent, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-review-diff-agent", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text(
                                        "Send a focused PR diff review prompt to Coding Agent",
                                        window,
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dispatch_selected_pr_diff_to_agent(cx);
                                })),
                        )
                        .child(
                            bt.button("Ask Emu", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-dispatch-agent", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Dispatch to Coding Agent (a)", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dispatch_selected_to_agent(cx);
                                })),
                        );
                    if let Some(cmd) = checkout_cmd {
                        let tip: SharedString = format!("Copy: {cmd}").into();
                        bar = bar.child(
                            bt.button("Copy Checkout Cmd", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-copy-checkout", pane_key))
                                .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text(cmd.clone(), "checkout command", cx);
                                })),
                        );
                    }
                } else {
                    bar = bar.child(
                        bt.button("Ask Emu", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-dispatch-agent", pane_key))
                            .tooltip(|window, cx| {
                                Tooltip::text("Dispatch to Coding Agent (a)", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dispatch_selected_to_agent(cx);
                            })),
                    );
                }
                if has_safe_url {
                    let url_clone = item_url.clone();
                    bar = bar.child(
                        bt.button("Open on GitHub", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("inbox-open-browser", pane_key))
                            .tooltip(|window, cx| Tooltip::text("Open in Browser (o)", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_in_browser(&url_clone, cx);
                            })),
                    );
                }
            }
        }

        bar.child(
            bt.button(
                if item.unread {
                    "Mark Read"
                } else {
                    "Mark Unread"
                },
                ButtonStyle::Ghost,
                None,
            )
            .control_size(ControlSize::Small)
            .id(("inbox-mark-read", pane_key))
            .tooltip(|window, cx| Tooltip::text("Toggle read status (m)", window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_read(&item_id, cx);
            })),
        )
        .child(
            bt.button(if restoring { "Restore" } else { "Archive" }, ButtonStyle::Ghost, None)
                .control_size(ControlSize::Small)
                .id(("inbox-archive-item", pane_key))
                .tooltip(move |window, cx| {
                    Tooltip::text(if restoring { "Restore to Inbox (E)" } else { "Archive in this project (E)" }, window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.archive_item(&archive_id, cx);
                })),
        )
        .into_any_element()
    }

    fn render_inspector(
        &self,
        item: &InboxItem,
        is_narrow: bool,
        now_ms: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let md_seed = markdown_seed(pane_key, &item.id);
        let rel_time = item
            .updated_ms
            .map(|ts| format_relative_timestamp(ts, now_ms))
            .filter(|s| !s.is_empty());

        let detail_header_block = div()
            .flex_none()
            .w_full()
            .px(px(20.0))
            .py(px(16.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .gap(px(11.0))
            // Source, key, state, urgent/unread & labels row
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .border_1()
                            .border_color(bt.border)
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .child(
                                bicons::icon(source_glyph(item.source))
                                    .size(px(11.0))
                                    .text_color(source_color(item, bt)),
                            )
                            .child(item.source.label()),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border)
                            .font_family(ui_font_mono(bt))
                            .text_size(px(11.0))
                            .text_color(bt.text)
                            .child(item.key.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .border_1()
                            .border_color(bt.border)
                            .text_style(TextStyle::Caption)
                            .text_color(state_color(&item.state, bt))
                            .child(status_dot(state_color(&item.state, bt)))
                            .child(item.state.clone()),
                    )
                    .when(item.is_urgent, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(bt.danger.opacity(0.14))
                                .text_style(TextStyle::Caption)
                                .text_color(bt.danger)
                                .child(status_dot(bt.danger))
                                .child("Urgent"),
                        )
                    })
                    .when(item.unread && !item.is_urgent, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(bt.accent.opacity(0.14))
                                .text_style(TextStyle::Caption)
                                .text_color(bt.accent)
                                .child(status_dot(bt.accent))
                                .child("Unread"),
                        )
                    })
                    .children(item.labels.iter().take(4).map(|label| bt.badge(label.clone()))),
            )
            // Title
            .child(
                div()
                    .w_full()
                    .text_style(TextStyle::Title3)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(bt.text)
                    .child(if item.title.trim().is_empty() {
                        "(Untitled item)".to_string()
                    } else {
                        item.title.clone()
                    }),
            )
            // Author/Space, branch, updated timestamp metadata row
            .when(
                item.author.is_some() || item.branch.is_some() || rel_time.is_some(),
                |el| {
                    let prefix = if matches!(
                        item.source,
                        InboxSource::Agent | InboxSource::Todo | InboxSource::Notification | InboxSource::Automation
                    ) {
                        "Space: "
                    } else {
                        "@"
                    };
                    el.child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(12.0))
                            .when_some(item.author.clone(), |row, author| {
                                row.child(
                                    div()
                                        .text_style(TextStyle::Callout)
                                        .text_color(bt.text_muted)
                                        .child(format!("{prefix}{author}")),
                                )
                            })
                            .when_some(item.branch.clone(), |row, branch| {
                                row.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.5))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.surface_card)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            bicons::icon(glyph::GitBranch)
                                                .size(px(11.5))
                                                .text_color(bt.accent),
                                        )
                                        .child(
                                            div()
                                                .font_family(ui_font_mono(bt))
                                                .text_size(px(11.0))
                                                .text_color(bt.text)
                                                .child(branch),
                                        ),
                                )
                            })
                            .when_some(rel_time, |row, label| {
                                row.child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_faint)
                                        .child(format!("Updated {label}")),
                                )
                            }),
                    )
                },
            )
            // CI status checks strip
            .when_some(item.checks_summary.clone(), |el, checks| {
                let sev = checks_severity(&checks);
                let strip = match sev {
                    ChecksSeverity::Fail => bt
                        .error_strip(format!("Status Checks: {checks}"))
                        .mt(px(0.0))
                        .py(px(8.0)),
                    ChecksSeverity::Pending => bt
                        .warning_strip(format!("Status Checks: {checks}"))
                        .mt(px(0.0))
                        .py(px(8.0)),
                    ChecksSeverity::Pass => div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(BezelTheme::surface_radius()))
                        .border_1()
                        .border_color(bt.success.opacity(0.24))
                        .bg(bt.success.opacity(0.08))
                        .text_style(TextStyle::Callout)
                        .text_color(bt.success_muted)
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            bicons::icon(glyph::CircleCheck)
                                .size(px(13.5))
                                .text_color(bt.success),
                        )
                        .child(format!("Status Checks: {checks}")),
                };
                el.child(strip)
            });

        let empty_hint = match item.source {
            InboxSource::Agent => {
                "Jump directly to this live Agent pane to monitor progress or respond to prompts."
            }
            InboxSource::Todo => {
                "Jump to the owning Agent or Kanban board to check off or continue this todo."
            }
            InboxSource::Notification | InboxSource::Automation => {
                "Jump to the source pane or ask Emu to investigate this alert."
            }
            _ => "Open in Kanban, launch Emu to inspect repository context, or open in your browser.",
        };

        let detail_body = div()
            .id(("inbox-detail-scroll", pane_key))
            .w_full()
            .flex()
            .flex_col()
            .child(detail_header_block)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px(px(20.0))
                    .py(px(18.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(760.0))
                            .child(if item.body.trim().is_empty() {
                                bt.empty_state(
                                    source_glyph(item.source),
                                    "No additional details",
                                    empty_hint,
                                )
                                .into_any_element()
                            } else {
                                MarkdownView::new(md_seed, item.body.clone()).into_any_element()
                            }),
                    ),
            );

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            // Responsive narrow-mode back bar
            .when(is_narrow, |el| {
                el.child(
                    div()
                        .w_full()
                        .h(px(34.0))
                        .flex_none()
                        .px(px(12.0))
                        .bg(bt.surface)
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            bt.ghost(("inbox-narrow-back", pane_key))
                                .px(px(6.0))
                                .py(px(3.0))
                                .gap(px(4.0))
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.narrow_pane = NarrowPane::List;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::ChevronLeft)
                                        .size(px(13.0))
                                        .text_color(bt.text_muted),
                                )
                                .child("Back to Inbox"),
                        )
                        .child(
                            div()
                                .font_family(ui_font_mono(bt))
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(item.key.clone()),
                        ),
                )
            })
            .child(self.render_inspector_action_bar(item, pane_key, bt, cx))
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("inbox-detail-vp-{pane_key}")),
                    detail_body,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.detail_scroll_handle),
            )
            .into_any_element()
    }
}

impl Render for InboxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.window_subs_registered {
            self.window_subs_registered = true;
            let pane_id = self.pane_id;
            let focus_sub = cx.on_focus_in(&self.focus_handle, window, move |_this, _, cx| {
                cx.emit(InboxViewEvent::Focused(pane_id));
                cx.notify();
            });
            let search_sub = cx.subscribe_in(
                &self.search_input,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Changed => {
                        this.ensure_valid_selection(cx);
                        cx.notify();
                    }
                    TextInputEvent::Cancel => {
                        if !this.search_input.read(cx).value().is_empty() {
                            this.search_input.update(cx, |input, cx| input.clear(cx));
                            this.ensure_valid_selection(cx);
                        }
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                    TextInputEvent::Submit => {
                        window.focus(&this.focus_handle, cx);
                        if this.selected_id.is_some() {
                            this.narrow_pane = NarrowPane::Detail;
                        }
                        cx.notify();
                    }
                    TextInputEvent::MoveDown => {
                        this.select_relative(1, cx);
                    }
                    TextInputEvent::MoveUp => {
                        this.select_relative(-1, cx);
                    }
                    _ => {}
                },
            );
            let quick_todo_sub = cx.subscribe_in(
                &self.quick_todo_input,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Changed => {
                        cx.notify();
                    }
                    TextInputEvent::Submit => {
                        this.submit_quick_todo(window, cx);
                    }
                    TextInputEvent::Cancel => {
                        this.quick_todo_input.update(cx, |input, cx| input.clear(cx));
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                    _ => {}
                },
            );
            self._subscriptions.push(focus_sub);
            self._subscriptions.push(search_sub);
            self._subscriptions.push(quick_todo_sub);
        }

        let bt = bezel_theme(cx);
        let hover_bg = bt.element_hover;
        let measured_width = self.pane_width_px.get();
        let effective_width = if measured_width > 1.0 {
            measured_width
        } else {
            f32::from(window.viewport_size().width)
        };
        let is_narrow = effective_width < NARROW_VIEWPORT_WIDTH;
        let now_ms = now_unix_ms();

        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let unread_count = self.unread_count();
        let urgent_count = self.urgent_unread_count();
        let notif_count = self.notification_count();
        let is_loading = matches!(self.gh_state, GitHubSyncState::Loading);
        let gh_error = match &self.gh_state {
            GitHubSyncState::Error(err) => Some(err.clone()),
            _ => None,
        };
        let search_query = self.search_query(cx);
        let search_focused = self.search_input.read(cx).focus_handle(cx).is_focused(window);
        let quick_todo_val = self.quick_todo_input.read(cx).value().trim().to_string();
        let quick_todo_focused = self
            .quick_todo_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let filtered: Vec<InboxItem> = self.filtered_items(cx).into_iter().cloned().collect();
        let visible_unread = filtered.iter().filter(|item| item.unread).count();
        let selected_id = self.selected_id.clone();
        let selected_item = self.selected_item().cloned();

        // Single calm 38px Bezel header
        let header = div()
            .w_full()
            .h(px(38.0))
            .flex_none()
            .overflow_hidden()
            .px(px(12.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        bicons::icon(glyph::Inbox)
                            .size(px(14.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_style(TextStyle::Body)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("Inbox"),
                    )
                    .when(urgent_count > 0, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(bt.danger.opacity(0.14))
                                .text_style(TextStyle::Caption)
                                .text_color(bt.danger)
                                .child(status_dot(bt.danger))
                                .child(format!("{urgent_count} urgent")),
                        )
                    })
                    .child(if unread_count > 0 {
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(bt.accent.opacity(0.14))
                            .text_style(TextStyle::Caption)
                            .text_color(bt.accent)
                            .child(status_dot(bt.accent))
                            .child(format!("{unread_count} unread"))
                    } else {
                        bt.badge_active("All Clear")
                    })
                    .when(is_loading, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .pl(px(2.0))
                                .child(mini_gradient_spinner(
                                    format!("inbox-spin-{pane_key}"),
                                    2.0,
                                    Painter::of(cx),
                                    cx,
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(notif_count > 0 && self.filter == InboxFilter::Notifications, |el| {
                        el.child(
                            bt.button("Clear Alerts", ButtonStyle::Ghost, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-clear-notifs", pane_key))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Clear workspace notifications", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_notifications(cx);
                                })),
                        )
                    })
                    .child(
                        bt.ghost(("inbox-settings", pane_key))
                            .size(px(26.0))
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Inbox settings", window, cx))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(InboxViewEvent::OpenSettings)))
                            .child(bicons::icon(glyph::Settings).size(px(14.0)).text_color(bt.text_muted)),
                    )
                    .when(self.filter == InboxFilter::Archived && filtered.len() > 1, |el| {
                        el.child(
                            bt.button(format!("Restore {}", filtered.len()), ButtonStyle::Ghost, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-restore-archived", pane_key))
                                .tooltip(|window, cx| Tooltip::text("Restore visible items", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.restore_visible(cx))),
                        )
                    })
                    .when(self.read_ids_loaded && visible_unread > 0, |el| {
                        if is_narrow {
                            el.child(
                                bt.ghost(("inbox-mark-all-read", pane_key))
                                    .size(px(26.0))
                                    .justify_center()
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            format!("Mark {visible_unread} visible unread items as read (Shift+M)"),
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mark_visible_read(cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::MailOpen)
                                            .size(px(13.0))
                                            .text_color(bt.text_muted),
                                    ),
                            )
                        } else {
                            el.child(
                                bt.button(format!("Mark {visible_unread} read"), ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("inbox-mark-all-read", pane_key))
                                    .tooltip(move |window, cx| {
                                        Tooltip::text(
                                            format!("Mark {visible_unread} visible unread items as read (Shift+M)"),
                                            window,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mark_visible_read(cx);
                                    })),
                            )
                        }
                    })
                    .child(
                        bt.ghost(("inbox-refresh", pane_key))
                            .size(px(26.0))
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Refresh Inbox (r)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_async(cx);
                            }))
                            .child(if is_loading {
                                mini_gradient_spinner(
                                    format!("inbox-refresh-spin-{pane_key}"),
                                    1.8,
                                    Painter::of(cx),
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                bicons::icon(glyph::RefreshCw)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted)
                                    .into_any_element()
                            }),
                    ),
            );

        let filter_tabs = self.render_filter_tabs(pane_key, &bt, cx);

        let quick_todo_bar = div()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.input_bg)
            .border_1()
            .border_color(if quick_todo_focused {
                bt.accent.opacity(0.65)
            } else {
                bt.border_faint
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.quick_todo_input
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.stop_propagation();
                }),
            )
            .child(
                bicons::icon(glyph::Plus)
                    .size(px(12.5))
                    .text_color(if quick_todo_focused {
                        bt.accent
                    } else {
                        bt.text_faint
                    }),
            )
            .child(div().flex_1().min_w_0().child(self.quick_todo_input.clone()))
            .when(!quick_todo_val.is_empty(), |el| {
                el.child(
                    div()
                        .id(("inbox-quick-todo-submit", pane_key))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.accent.opacity(0.16))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.accent)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_quick_todo(window, cx);
                        }))
                        .child("Add"),
                )
            });

        let search_bar = div()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.input_bg)
            .border_1()
            .border_color(if search_focused {
                bt.border_strong
            } else {
                bt.border
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.search_input
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.stop_propagation();
                }),
            )
            .child(
                bicons::icon(glyph::Search)
                    .size(px(12.5))
                    .text_color(if search_focused {
                        bt.accent
                    } else {
                        bt.text_faint
                    }),
            )
            .child(div().flex_1().min_w_0().child(self.search_input.clone()))
            .when(!search_query.is_empty(), |el| {
                el.child(
                    div()
                        .id(("inbox-search-clear", pane_key))
                        .size(px(18.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| Tooltip::text("Clear search (Esc)", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.search_input.update(cx, |input, cx| input.clear(cx));
                            this.ensure_valid_selection(cx);
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(11.0))
                                .text_color(bt.text_muted),
                        ),
                )
            });

        // Show GitHub CLI banner ONLY on the PRs filter tab so non-GitHub folders never feel broken!
        let show_inline_gh_banner = self.filter == InboxFilter::Prs
            && !filtered.is_empty()
            && !self.gh_notice_dismissed
            && gh_error.is_some();

        let list_empty_state: Option<AnyElement> = if filtered.is_empty() {
            if is_loading && self.filter == InboxFilter::Prs {
                Some(
                    div()
                        .flex_none()
                        .w_full()
                        .py(px(36.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(mini_gradient_spinner(
                            format!("inbox-empty-spin-{pane_key}"),
                            2.5,
                            Painter::of(cx),
                            cx,
                        ))
                        .child(
                            div()
                                .text_style(TextStyle::Headline)
                                .text_color(bt.text)
                                .child("Checking GitHub Pull Requests…"),
                        )
                        .into_any_element(),
                )
            } else if !search_query.is_empty() {
                Some(
                    div()
                        .flex_none()
                        .w_full()
                        .px(px(16.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            bt.empty_state(
                                glyph::Search,
                                "No matching items",
                                format!(
                                    "Nothing matches \"{}\".",
                                    truncate_chars(&search_query, 44)
                                ),
                            )
                            .py(px(20.0)),
                        )
                        .child(
                            bt.button("Clear Search", ButtonStyle::Secondary, None)
                                .control_size(ControlSize::Small)
                                .id(("inbox-empty-clear-search", pane_key))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.search_input.update(cx, |input, cx| input.clear(cx));
                                    this.ensure_valid_selection(cx);
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                )
            } else if let Some(err) = gh_error
                .as_ref()
                .filter(|_| self.filter == InboxFilter::Prs)
            {
                Some(self.render_setup_empty_card(err, &bt, cx))
            } else {
                let (icon, title, desc) = match self.filter {
                    InboxFilter::Archived => (
                        glyph::Archive,
                        "No archived items",
                        "Press E on an item to archive it. Press E here to restore it while its source is available.",
                    ),
                    InboxFilter::Unread => (
                        glyph::CircleCheck,
                        "All caught up",
                        "No unread agents, tasks, todos, alerts, or PRs right now.",
                    ),
                    InboxFilter::Agents => (
                        glyph::Sparkles,
                        "No active Agents",
                        "Open an Emu or Coding Agent pane to track status, approvals, and plans here.",
                    ),
                    InboxFilter::Tasks => (
                        glyph::Kanban,
                        "No tasks yet",
                        "Capture a quick task above or sync Linear/Jira issues from Kanban.",
                    ),
                    InboxFilter::Todos => (
                        glyph::SquareCheck,
                        "No open todos",
                        "Unfinished Agent plan steps and Kanban subtasks appear here automatically.",
                    ),
                    InboxFilter::Notifications => (
                        glyph::Bell,
                        "No recent alerts",
                        "Terminal notifications, failed commands, agent completions, and automations land here.",
                    ),
                    InboxFilter::Prs => (
                        glyph::GitPullRequest,
                        "No open Pull Requests",
                        "There are no open GitHub PRs in this repository right now.",
                    ),
                    InboxFilter::All => (
                        glyph::Inbox,
                        "Everything is clear",
                        "Live Agents, Kanban tasks, todos, notifications, automations, and PRs appear in one feed.",
                    ),
                };
                Some(
                    div()
                        .flex_none()
                        .w_full()
                        .px(px(16.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(bt.empty_state(icon, title, desc).py(px(20.0)))
                        .when(
                            matches!(self.filter, InboxFilter::All | InboxFilter::Tasks | InboxFilter::Todos),
                            |el| {
                                el.child(
                                    bt.button("+ Add Quick Todo", ButtonStyle::Secondary, None)
                                        .control_size(ControlSize::Small)
                                        .id(("inbox-empty-add-todo", pane_key))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.quick_todo_input
                                                .update(cx, |input, cx| input.focus(window, cx));
                                        })),
                                )
                            },
                        )
                        .into_any_element(),
                )
            }
        } else {
            None
        };

        let list_scroll_inner = div()
            .id(("inbox-list-scroll", pane_key))
            .w_full()
            .flex()
            .flex_col()
            .when(show_inline_gh_banner, |el| {
                if let Some(err) = gh_error.as_ref() {
                    el.child(self.render_diagnostic_banner(err, &bt, cx))
                } else {
                    el
                }
            })
            .when_some(list_empty_state, |el, empty| el.child(empty))
            .children(filtered.iter().enumerate().map(|(idx, item)| {
                let is_selected = selected_id.as_deref() == Some(item.id.as_str());
                self.render_item_row(item, idx, is_selected, now_ms, &bt, cx)
            }));

        // Slim recessed Bezel keyboard hint footer
        let key_hint_footer = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .bg(bt.band)
            .border_t_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .flex_wrap()
            .gap_x(px(10.0))
            .gap_y(px(4.0))
            .child(popover::key_hint_pair(
                &bt,
                glyph::ArrowUp,
                glyph::ArrowDown,
                "Nav",
            ))
            .child(popover::key_hint_text(&bt, "g", "Jump"))
            .child(popover::key_hint_text(&bt, "n", "Todo"))
            .child(popover::key_hint_text(&bt, "m", "Read"))
            .child(popover::key_hint_text(&bt, "a", "Agent"))
            .child(popover::key_hint_text(&bt, "/", "Search"));

        let list_panel = div()
            .when(is_narrow, |el| el.flex_1().w_full().min_w_0())
            .when(!is_narrow, |el| el.w(px(self.list_width)).flex_shrink_0())
            .h_full()
            .bg(bt.surface)
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(quick_todo_bar)
                    .child(search_bar),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("inbox-list-vp-{pane_key}")),
                    list_scroll_inner,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.list_scroll_handle),
            )
            .child(key_hint_footer);

        let inspector_panel: AnyElement = match selected_item.as_ref() {
            Some(item) => self.render_inspector(item, is_narrow, now_ms, &bt, cx),
            None => div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(bt.bg)
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::Inbox,
                    "Command Center",
                    "Select any Agent, Task, Todo, Alert, Automation, or PR to inspect and act in one click.",
                ))
                .into_any_element(),
        };

        let show_list = !is_narrow || self.narrow_pane == NarrowPane::List || selected_item.is_none();
        let show_detail =
            !is_narrow || (self.narrow_pane == NarrowPane::Detail && selected_item.is_some());

        let row_context_menu = self.context_menu.render(
            format!("inbox-row-ctx-{pane_key}"),
            |v| &mut v.context_menu,
            window,
            cx,
        );

        let width_cell = Rc::clone(&self.pane_width_px);
        let weak_self = cx.entity().downgrade();
        let current_narrow = is_narrow;
        let width_observer = canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                let width = f32::from(bounds.size.width);
                if width > 1.0 {
                    width_cell.set(width);
                    let next_narrow = width < NARROW_VIEWPORT_WIDTH;
                    if next_narrow != current_narrow {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            },
        )
        .w_full()
        .h(px(0.0));

        div()
            .id(("inbox-view", pane_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(ui_font_sans(&bt))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.emit(InboxViewEvent::Focused(pane_id));
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_split {
                        this.dragging_split = false;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_split {
                        this.dragging_split = false;
                        cx.notify();
                    }
                }),
            )
            .child(width_observer)
            .child(header)
            .child(filter_tabs)
            .when_some(self.notice.clone(), |el, notice| {
                el.child(self.render_notice_strip(&notice, pane_key, &bt, cx))
            })
            .child(
                div()
                    .id(("inbox-split-container", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<InboxSplitDrag>, _, cx| {
                            if event.drag(cx).0 != pane_key {
                                return;
                            }
                            let zoom = crate::theme::app_zoom().max(0.1);
                            let rel_x = (f32::from(event.event.position.x)
                                - f32::from(event.bounds.origin.x))
                                / zoom;
                            let max_w = ((f32::from(event.bounds.size.width) / zoom) * 0.55)
                                .clamp(MIN_LIST_WIDTH_PX, MAX_LIST_WIDTH_PX);
                            this.list_width = rel_x.clamp(MIN_LIST_WIDTH_PX, max_w);
                            this.dragging_split = true;
                            cx.notify();
                        },
                    ))
                    .when(show_list, |el| el.child(list_panel))
                    .when(!is_narrow && show_list && show_detail, |el| {
                        el.child(
                            bt.split_handle(
                                Axis::Horizontal,
                                SplitStyle::Line {
                                    dragging: self.dragging_split,
                                },
                            )
                            .id(("inbox-split-handle", pane_key))
                            .on_drag(InboxSplitDrag(pane_key), |_, _, _, cx| cx.new(|_| Empty)),
                        )
                    })
                    .when(show_detail, |el| el.child(inspector_panel)),
            )
            .children(row_context_menu)
    }
}

fn sort_inbox_items(items: &mut [InboxItem]) {
    items.sort_by(|a, b| {
        (b.is_urgent && b.unread)
            .cmp(&(a.is_urgent && a.unread))
            .then_with(|| b.unread.cmp(&a.unread))
            .then_with(|| b.updated_ms.unwrap_or(0).cmp(&a.updated_ms.unwrap_or(0)))
    });
}

fn merge_persisted_read_ids(
    read_ids: &mut HashSet<String>,
    user_marked_unread: &HashSet<String>,
    loaded: HashSet<String>,
) {
    for id in loaded {
        if !user_marked_unread.contains(&id) {
            read_ids.insert(id);
        }
    }
}

fn begin_read_save(
    read_ids: &HashSet<String>,
    read_ids_loaded: bool,
    read_save_in_flight: &mut bool,
    read_save_pending: &mut bool,
) -> Option<HashSet<String>> {
    if !read_ids_loaded || *read_save_in_flight {
        *read_save_pending = true;
        return None;
    }
    *read_save_in_flight = true;
    *read_save_pending = false;
    Some(read_ids.clone())
}

fn finish_read_save_step(
    read_ids: &HashSet<String>,
    read_save_in_flight: &mut bool,
    read_save_pending: &mut bool,
) -> Option<HashSet<String>> {
    if *read_save_pending {
        *read_save_pending = false;
        Some(read_ids.clone())
    } else {
        *read_save_in_flight = false;
        None
    }
}

fn mark_matching_read(
    items: &mut [InboxItem],
    read_ids: &mut HashSet<String>,
    user_marked_unread: &mut HashSet<String>,
    archived: &HashSet<String>,
    filter: InboxFilter,
    query: &str,
) -> usize {
    let mut changed = 0usize;
    for item in items.iter_mut() {
        if item.unread && in_filter(item, archived, filter) && matches_search_query(item, query) {
            item.unread = false;
            read_ids.insert(item.id.clone());
            user_marked_unread.remove(&item.id);
            changed += 1;
        }
    }
    if changed > 0 {
        sort_inbox_items(items);
    }
    changed
}

fn filter_inbox_items<'a>(
    items: &'a [InboxItem],
    archived_ids: &HashSet<String>,
    filter: InboxFilter,
    query: &str,
) -> Vec<&'a InboxItem> {
    items
        .iter()
        .filter(|item| in_filter(item, archived_ids, filter))
        .filter(|item| matches_search_query(item, query))
        .collect()
}

fn next_selection_after_removal(visible_ids: &[String], removed_id: &str) -> Option<String> {
    let pos = visible_ids.iter().position(|id| id == removed_id)?;
    visible_ids
        .get(pos + 1)
        .or_else(|| pos.checked_sub(1).and_then(|prev| visible_ids.get(prev)))
        .cloned()
}

fn present_diagnostic(err: &InboxFetchError) -> DiagnosticPresentation {
    match err {
        InboxFetchError::GhNotInstalled => DiagnosticPresentation {
            tone: NoticeTone::Warning,
            glyph: glyph::Terminal,
            title: "GitHub CLI (gh) not installed",
            summary:
                "Install the GitHub CLI and sign in to sync open Pull Requests into the PRs tab.",
            command_hint: Some("brew install gh && gh auth login"),
            raw_detail: None,
        },
        InboxFetchError::GhUnauthenticated(detail) => DiagnosticPresentation {
            tone: NoticeTone::Warning,
            glyph: glyph::Settings,
            title: "GitHub CLI not authenticated",
            summary: "Authenticate with GitHub CLI in your terminal, then click Retry.",
            command_hint: Some("gh auth login"),
            raw_detail: (!detail.trim().is_empty()).then(|| detail.clone()),
        },
        InboxFetchError::NotGitHubRepo(detail) => DiagnosticPresentation {
            tone: NoticeTone::Info,
            glyph: glyph::GitBranch,
            title: "Not a GitHub repository",
            summary:
                "Open a workspace with a GitHub git remote to sync PRs here. Your Agents, Tasks, Todos, and Alerts remain live in All.",
            command_hint: None,
            raw_detail: (!detail.trim().is_empty()).then(|| detail.clone()),
        },
        InboxFetchError::CommandFailed(detail) => DiagnosticPresentation {
            tone: NoticeTone::Danger,
            glyph: glyph::Inbox,
            title: "GitHub sync failed",
            summary: "Could not load Pull Requests from GitHub right now.",
            command_hint: None,
            raw_detail: (!detail.trim().is_empty()).then(|| detail.clone()),
        },
    }
}

fn in_filter(item: &InboxItem, archived: &HashSet<String>, filter: InboxFilter) -> bool {
    archived.contains(&item.id) == (filter == InboxFilter::Archived) && matches_filter(item, filter)
}

fn matches_filter(item: &InboxItem, filter: InboxFilter) -> bool {
    match filter {
        InboxFilter::All | InboxFilter::Archived => true,
        InboxFilter::Unread => item.unread,
        InboxFilter::Agents => item.source == InboxSource::Agent,
        InboxFilter::Tasks => matches!(
            item.source,
            InboxSource::Linear | InboxSource::Jira | InboxSource::LocalTask
        ),
        InboxFilter::Todos => item.source == InboxSource::Todo,
        InboxFilter::Notifications => {
            matches!(item.source, InboxSource::Notification | InboxSource::Automation)
        }
        InboxFilter::Prs => matches!(item.source, InboxSource::GitHubPr | InboxSource::GitHubIssue),
    }
}

fn matches_search_query(item: &InboxItem, query: &str) -> bool {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    item.title.to_ascii_lowercase().contains(&needle)
        || item.key.to_ascii_lowercase().contains(&needle)
        || item.state.to_ascii_lowercase().contains(&needle)
        || item.source.label().to_ascii_lowercase().contains(&needle)
        || item
            .author
            .as_deref()
            .is_some_and(|a| a.to_ascii_lowercase().contains(&needle))
        || item
            .branch
            .as_deref()
            .is_some_and(|b| b.to_ascii_lowercase().contains(&needle))
        || item
            .labels
            .iter()
            .any(|l| l.to_ascii_lowercase().contains(&needle))
}

fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    trimmed.starts_with("https://") || trimmed.starts_with("http://")
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    let mut chars = trimmed.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn source_glyph(source: InboxSource) -> &'static [u8] {
    match source {
        InboxSource::Agent => glyph::Sparkles,
        InboxSource::Todo => glyph::SquareCheck,
        InboxSource::Linear => glyph::Layers,
        InboxSource::Jira => glyph::ListChecks,
        InboxSource::LocalTask => glyph::Kanban,
        InboxSource::Notification => glyph::Bell,
        InboxSource::Automation => glyph::Zap,
        InboxSource::GitHubPr => glyph::GitPullRequest,
        InboxSource::GitHubIssue => glyph::CircleDot,
    }
}

fn source_color(item: &InboxItem, bt: &BezelTheme) -> Hsla {
    match item.source {
        InboxSource::Agent => {
            let upper = item.state.to_ascii_uppercase();
            if upper.contains("ERROR") || upper.contains("FAIL") {
                bt.danger
            } else if item.is_urgent || upper.contains("APPROVAL") {
                bt.warning
            } else {
                bt.accent
            }
        }
        InboxSource::Todo => bt.success,
        InboxSource::Linear => bt.accent,
        InboxSource::Jira => bt.warning,
        InboxSource::LocalTask => bt.accent,
        InboxSource::Notification => {
            if item.is_urgent {
                bt.danger
            } else {
                bt.warning
            }
        }
        InboxSource::Automation => bt.accent,
        InboxSource::GitHubPr => bt.success,
        InboxSource::GitHubIssue => bt.text_muted,
    }
}

fn state_color(state: &str, bt: &BezelTheme) -> Hsla {
    let upper = state.trim().to_ascii_uppercase();
    if upper.contains("ERROR")
        || upper.contains("FAIL")
        || upper.contains("BLOCK")
        || upper.contains("CANCEL")
    {
        bt.danger
    } else if upper.contains("APPROVAL")
        || upper.contains("ALERT")
        || upper.contains("REVIEW")
        || upper.contains("PROGRESS")
        || upper.contains("DRAFT")
        || upper.contains("PENDING")
    {
        bt.warning
    } else if upper.contains("MERGED")
        || upper.contains("DONE")
        || upper.contains("COMPLETED")
        || upper.contains("CLOSED")
    {
        bt.success
    } else if upper.contains("RUNNING") {
        bt.accent
    } else {
        bt.text_muted
    }
}

fn checks_severity(checks: &str) -> ChecksSeverity {
    let lower = checks.to_ascii_lowercase();
    if lower.contains("failed") || lower.contains("error") {
        ChecksSeverity::Fail
    } else if lower.contains("pending") {
        ChecksSeverity::Pending
    } else {
        ChecksSeverity::Pass
    }
}

fn checks_color(severity: ChecksSeverity, bt: &BezelTheme) -> Hsla {
    match severity {
        ChecksSeverity::Fail => bt.danger,
        ChecksSeverity::Pending => bt.warning,
        ChecksSeverity::Pass => bt.success,
    }
}

fn markdown_seed(pane_key: u64, item_id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    pane_key.hash(&mut hasher);
    item_id.hash(&mut hasher);
    hasher.finish()
}

fn shell_quote_single(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn build_pr_checkout_command(item: &InboxItem) -> Option<String> {
    if item.source != InboxSource::GitHubPr {
        return None;
    }
    let branch = item.branch.as_deref()?.trim();
    if branch.is_empty() {
        return None;
    }
    let pr_number = item
        .key
        .trim()
        .strip_prefix('#')
        .filter(|num| !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()));
    if let Some(number) = pr_number {
        Some(format!("gh pr checkout {number}"))
    } else {
        let quoted = shell_quote_single(branch);
        Some(format!("git fetch origin {quoted} && git checkout {quoted}"))
    }
}

fn build_agent_dispatch_prompt(item: &InboxItem) -> String {
    let action_line = if item.source == InboxSource::GitHubPr {
        format!(
            "Review GitHub Pull Request {} ({}): inspect the diff, verify CI checks, highlight risks or regressions, and suggest concrete fixes.",
            item.key, item.title
        )
    } else {
        format!(
            "Work on {} item {} ({}): analyze the context, inspect relevant repository files, and propose or implement a clean solution.",
            item.source.label(),
            item.key,
            item.title
        )
    };

    let mut sections = vec![action_line];
    if let Some(author) = &item.author {
        sections.push(format!("Author / Context: {author}"));
    }
    if let Some(branch) = &item.branch {
        sections.push(format!("Branch: {branch}"));
    }
    if !item.state.trim().is_empty() {
        sections.push(format!("State: {}", item.state));
    }
    if let Some(checks) = &item.checks_summary {
        sections.push(format!("CI Checks: {checks}"));
    }
    if !item.url.trim().is_empty() {
        sections.push(format!("URL: {}", item.url));
    }
    if !item.body.trim().is_empty() {
        sections.push(format!("Description:\n{}", item.body.trim()));
    }
    sections.join("\n\n")
}

fn build_pr_diff_review_prompt(item: &InboxItem) -> String {
    let pr_num = item.key.trim().trim_start_matches('#');
    let diff_cmd = if !pr_num.is_empty() && pr_num.chars().all(|c| c.is_ascii_digit()) {
        format!("gh pr diff {pr_num}")
    } else if let Some(branch) = item.branch.as_deref() {
        format!("git diff main...{}", shell_quote_single(branch))
    } else {
        "git diff".to_string()
    };

    let mut sections = vec![format!(
        "Perform a focused code review of the diff for GitHub PR {} ({}). Run `{diff_cmd}` to inspect every changed hunk, flag correctness bugs, security/edge-case risks, missing tests, and suggest minimal concrete patches.",
        item.key, item.title
    )];
    if let Some(branch) = &item.branch {
        sections.push(format!("Head Branch: {branch}"));
    }
    if let Some(author) = &item.author {
        sections.push(format!("Author: @{author}"));
    }
    if let Some(checks) = &item.checks_summary {
        sections.push(format!("CI Checks: {checks}"));
    }
    if !item.url.trim().is_empty() {
        sections.push(format!("URL: {}", item.url));
    }
    sections.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pr(id: &str, key: &str, unread: bool, branch: Option<&str>) -> InboxItem {
        InboxItem {
            id: id.to_string(),
            source: InboxSource::GitHubPr,
            key: key.to_string(),
            title: format!("PR {key}"),
            author: Some("alice".to_string()),
            state: "OPEN".to_string(),
            url: format!(
                "https://github.com/acme/repo/pull/{}",
                key.trim_start_matches('#')
            ),
            body: String::new(),
            checks_summary: Some("3/3 passed".to_string()),
            branch: branch.map(ToString::to_string),
            updated_at: None,
            updated_ms: Some(1_700_000_000_000),
            labels: vec!["ux".to_string()],
            unread,
            pane_id: None,
            space_id: None,
            task_id: None,
            is_urgent: false,
        }
    }

    #[test]
    fn url_guard_allows_only_clean_http_and_https() {
        assert!(is_safe_http_url("https://github.com/acme/repo/pull/42"));
        assert!(is_safe_http_url("http://localhost:3000/issues/1"));
        assert!(!is_safe_http_url(""));
        assert!(!is_safe_http_url("javascript:alert(1)"));
        assert!(!is_safe_http_url("file:///etc/passwd"));
        assert!(!is_safe_http_url("-a Calculator https://example.com"));
        assert!(!is_safe_http_url("https://example.com/\nnewline"));
    }

    #[test]
    fn search_and_filter_match_metadata_and_multibyte_truncation_is_safe() {
        let item = InboxItem {
            id: "gh-pr-9".to_string(),
            source: InboxSource::GitHubPr,
            key: "#9".to_string(),
            title: "Polish Work Inbox".to_string(),
            author: Some("alice".to_string()),
            state: "OPEN".to_string(),
            url: "https://github.com/acme/repo/pull/9".to_string(),
            body: String::new(),
            checks_summary: None,
            branch: Some("feat/inbox-triage".to_string()),
            updated_at: None,
            updated_ms: None,
            labels: vec!["ux".to_string()],
            unread: true,
            pane_id: None,
            space_id: None,
            task_id: None,
            is_urgent: false,
        };

        assert!(matches_filter(&item, InboxFilter::All));
        assert!(matches_filter(&item, InboxFilter::Prs));
        assert!(!matches_filter(&item, InboxFilter::Tasks));
        assert!(!matches_filter(&item, InboxFilter::Agents));
        assert!(!matches_filter(&item, InboxFilter::Todos));
        assert!(!matches_filter(&item, InboxFilter::Notifications));
        assert!(matches_filter(&item, InboxFilter::Unread));

        assert!(matches_search_query(&item, "alice"));
        assert!(matches_search_query(&item, "inbox-triage"));
        assert!(matches_search_query(&item, "UX"));
        assert!(!matches_search_query(&item, "nonexistent"));

        assert_eq!(truncate_chars("🚀✨🔥🌈", 2), "🚀✨…");
        assert_eq!(truncate_chars("short", 10), "short");
    }

    #[test]
    fn sort_orders_urgent_unread_first_then_unread_then_newest() {
        let mut normal_new = sample_pr("p1", "#1", true, None);
        normal_new.updated_ms = Some(5_000);

        let mut urgent_older = sample_pr("p2", "#2", true, None);
        urgent_older.is_urgent = true;
        urgent_older.updated_ms = Some(1_000);

        let mut read_urgent = sample_pr("p3", "#3", false, None);
        read_urgent.is_urgent = true;
        read_urgent.updated_ms = Some(9_000);

        let mut items = vec![read_urgent, normal_new, urgent_older];
        sort_inbox_items(&mut items);
        assert_eq!(items[0].id, "p2");
        assert_eq!(items[1].id, "p1");
        assert_eq!(items[2].id, "p3");
    }

    #[test]
    fn read_state_defers_save_until_loaded_and_coalesces_in_flight_writes() {
        let mut read_ids = HashSet::new();
        let mut user_marked_unread = HashSet::new();
        let mut read_ids_loaded = false;
        let mut read_save_in_flight = false;
        let mut read_save_pending = false;

        read_ids.insert("gh-pr-1".to_string());
        assert!(begin_read_save(
            &read_ids,
            read_ids_loaded,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .is_none());
        assert!(!read_save_in_flight);
        assert!(read_save_pending);

        user_marked_unread.insert("gh-pr-2".to_string());
        assert!(begin_read_save(
            &read_ids,
            read_ids_loaded,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .is_none());

        let disk_loaded: HashSet<String> = ["gh-pr-2", "gh-pr-3"]
            .into_iter()
            .map(ToString::to_string)
            .collect();
        merge_persisted_read_ids(&mut read_ids, &user_marked_unread, disk_loaded);
        read_ids_loaded = true;

        assert!(read_ids.contains("gh-pr-1"));
        assert!(!read_ids.contains("gh-pr-2"));
        assert!(read_ids.contains("gh-pr-3"));

        let first_snapshot = begin_read_save(
            &read_ids,
            read_ids_loaded,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .expect("flush deferred save after load");
        assert!(read_save_in_flight);
        assert!(!read_save_pending);
        assert_eq!(first_snapshot, read_ids);

        read_ids.insert("gh-pr-4".to_string());
        assert!(begin_read_save(
            &read_ids,
            read_ids_loaded,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .is_none());
        read_ids.insert("gh-pr-5".to_string());
        assert!(begin_read_save(
            &read_ids,
            read_ids_loaded,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .is_none());
        assert!(read_save_in_flight);
        assert!(read_save_pending);

        let second_snapshot = finish_read_save_step(
            &read_ids,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .expect("coalesced follow-up save");
        assert!(read_save_in_flight);
        assert!(!read_save_pending);
        assert!(second_snapshot.contains("gh-pr-4"));
        assert!(second_snapshot.contains("gh-pr-5"));

        assert!(finish_read_save_step(
            &read_ids,
            &mut read_save_in_flight,
            &mut read_save_pending,
        )
        .is_none());
        assert!(!read_save_in_flight);
        assert!(!read_save_pending);
    }

    #[test]
    fn archive_filtering_and_selection_advance_work_cleanly() {
        let items = vec![
            sample_pr("gh-pr-1", "#1", true, Some("feat/one")),
            sample_pr("gh-pr-2", "#2", true, Some("feat/two")),
            sample_pr("gh-pr-3", "#3", false, Some("feat/three")),
        ];
        let mut archived = HashSet::new();
        archived.insert("gh-pr-2".to_string());

        let visible = filter_inbox_items(&items, &archived, InboxFilter::All, "");
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].id, "gh-pr-1");
        assert_eq!(visible[1].id, "gh-pr-3");

        let ids: Vec<String> = items.iter().map(|i| i.id.clone()).collect();
        assert_eq!(
            next_selection_after_removal(&ids, "gh-pr-1"),
            Some("gh-pr-2".to_string())
        );
        assert_eq!(
            next_selection_after_removal(&ids, "gh-pr-3"),
            Some("gh-pr-2".to_string())
        );
        assert_eq!(
            next_selection_after_removal(&["only".to_string()], "only"),
            None
        );
    }

    #[test]
    fn bulk_read_respects_search_source_and_archive() {
        let mut items = vec![
            sample_pr("visible", "#1", true, Some("feat/one")),
            sample_pr("hidden", "#2", true, Some("fix/two")),
            sample_pr("archived", "#3", true, Some("feat/three")),
            sample_pr("agent", "#4", true, Some("feat/four")),
        ];
        items[3].source = InboxSource::Agent;
        let archived = HashSet::from(["archived".to_string()]);
        let mut read = HashSet::new();
        let mut unread = HashSet::from(["hidden".to_string()]);
        assert_eq!(mark_matching_read(
            &mut items, &mut read, &mut unread, &archived, InboxFilter::Prs, "FEAT/",
        ), 1);
        assert_eq!(read, HashSet::from(["visible".to_string()]));
        assert!(unread.contains("hidden"));
        let only_archived = filter_inbox_items(&items, &archived, InboxFilter::Archived, "");
        assert_eq!(only_archived.len(), 1);
        assert_eq!(only_archived[0].id, "archived");
        assert!(only_archived[0].unread);
    }

    #[test]
    fn mark_all_read_and_filter_shortcuts_cover_everything_triage_workflow() {
        let mut items = vec![
            sample_pr("gh-pr-1", "#1", true, Some("feat/a")),
            sample_pr("gh-pr-2", "#2", false, Some("feat/b")),
            sample_pr("gh-pr-3", "#3", true, Some("feat/c")),
        ];
        let mut read_ids = HashSet::new();
        let mut marked_unread = HashSet::from(["gh-pr-1".to_string()]);

        let changed = mark_matching_read(
            &mut items, &mut read_ids, &mut marked_unread, &HashSet::new(), InboxFilter::All, "",
        );
        assert_eq!(changed, 2);
        assert!(items.iter().all(|i| !i.unread));
        assert!(read_ids.contains("gh-pr-1"));
        assert!(read_ids.contains("gh-pr-3"));
        assert!(!marked_unread.contains("gh-pr-1"));

        assert_eq!(InboxFilter::from_shortcut_key("1"), Some(InboxFilter::All));
        assert_eq!(
            InboxFilter::from_shortcut_key("2"),
            Some(InboxFilter::Unread)
        );
        assert_eq!(
            InboxFilter::from_shortcut_key("3"),
            Some(InboxFilter::Agents)
        );
        assert_eq!(
            InboxFilter::from_shortcut_key("4"),
            Some(InboxFilter::Tasks)
        );
        assert_eq!(
            InboxFilter::from_shortcut_key("5"),
            Some(InboxFilter::Todos)
        );
        assert_eq!(
            InboxFilter::from_shortcut_key("6"),
            Some(InboxFilter::Notifications)
        );
        assert_eq!(InboxFilter::from_shortcut_key("7"), Some(InboxFilter::Prs));
        assert_eq!(InboxFilter::from_shortcut_key("8"), Some(InboxFilter::Archived));
    }

    #[test]
    fn pr_checkout_command_and_diff_prompt_handle_branches_safely() {
        let pr = sample_pr("gh-pr-42", "#42", true, Some("feat/bezel-inbox"));
        assert_eq!(
            build_pr_checkout_command(&pr),
            Some("gh pr checkout 42".to_string())
        );

        let diff_prompt = build_pr_diff_review_prompt(&pr);
        assert!(diff_prompt.contains("gh pr diff 42"));
        assert!(diff_prompt.contains("feat/bezel-inbox"));

        let mut custom_key_pr = sample_pr("gh-pr-x", "PR-custom", true, Some("feat/a b"));
        assert_eq!(
            build_pr_checkout_command(&custom_key_pr),
            Some("git fetch origin 'feat/a b' && git checkout 'feat/a b'".to_string())
        );
        custom_key_pr.branch = None;
        assert_eq!(build_pr_checkout_command(&custom_key_pr), None);
    }
}
