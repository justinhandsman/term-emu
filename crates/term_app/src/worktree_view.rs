use crate::checkout_view::CheckoutView;
use crate::components::{TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{ControlSize, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::loaders;
use bezel::ui::menu::Item;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{ButtonStyle, Buttons as _, Controls as _, Status as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, ClickEvent, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use term_core::{
    GitWorktreeInfo, PaneId, create_git_worktree, list_worktrees, remove_git_worktree,
};

const WORKTREE_HEADER_HEIGHT: f32 = 30.0;
const FILTER_HEIGHT: f32 = 32.0;

// Leave room for the commit composer and status while keeping at least two rows usable.
fn selector_body_height(pane_height: f32) -> f32 {
    (pane_height * 0.32 - WORKTREE_HEADER_HEIGHT)
        .round()
        .clamp(104.0, 360.0)
}

// The scroll viewport's first child holds the form and notices.
const FIRST_WORKTREE_SCROLL_ITEM: usize = 1;

#[derive(Debug, Clone)]
pub enum WorktreeViewEvent {
    Focused(PaneId),
    Inspect(PathBuf),
    ReviewCheckout(term_core::checkout::Checkout),
    OpenSpace {
        path: PathBuf,
        name: String,
    },
    LaunchAgentInDir(PathBuf),
    OpenDiffInDir(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
struct WorktreeRow {
    info: GitWorktreeInfo,
    is_current: bool,
}

impl WorktreeRow {
    fn is_selected(&self, inspected: Option<&Path>) -> bool {
        inspected.map_or(self.is_current, |path| self.info.path == path)
    }

    fn can_remove(&self) -> bool {
        !self.info.is_main && !self.is_current
    }

    fn matches(&self, query: &str) -> bool {
        let contains = |text: &str| {
            text.as_bytes()
                .windows(query.len())
                .any(|part| part.eq_ignore_ascii_case(query.as_bytes()))
        };
        query.is_empty()
            || self.info.branch.as_deref().is_some_and(contains)
            || contains(&self.info.head)
            || contains(&self.info.path.to_string_lossy())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedbackTone {
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionFeedback {
    tone: FeedbackTone,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum ConfirmRemoveState {
    #[default]
    None,
    Standard {
        path: PathBuf,
    },
    Force {
        path: PathBuf,
    },
}

impl ConfirmRemoveState {
    fn target(&self) -> Option<(&Path, bool)> {
        match self {
            Self::None => None,
            Self::Standard { path } => Some((path, false)),
            Self::Force { path } => Some((path, true)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorktreeMenuKey {
    Row(PathBuf),
    BaseBranch,
}

#[derive(Clone, Copy)]
enum WorktreeContextAction {
    OpenSpace,
    LaunchAgent,
    OpenDiff,
    CopyPath,
    BeginRemove,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectorMode {
    Worktrees,
    Checkouts,
}

pub struct WorktreeView {
    pane_id: PaneId,
    repo_root: PathBuf,
    mode: SelectorMode,
    checkout: Option<(Entity<CheckoutView>, Subscription)>,
    body_max_height: f32,
    worktrees: Vec<WorktreeRow>,
    local_branches: Vec<String>,
    base_branch: String,
    // None means that SCM is inspecting the original space, even if its path
    // is spelled differently in `git worktree list`.
    selected_path: Option<PathBuf>,
    load_error: Option<String>,
    action_feedback: Option<ActionFeedback>,
    confirm_remove: ConfirmRemoveState,
    creating: bool,
    loading: bool,
    busy: bool,
    branch_input: Entity<TextInput>,
    filter_input: Entity<TextInput>,
    scroll_handle: ScrollHandle,
    context_menu: ContextMenu<Self, WorktreeMenuKey>,
    focus_handle: FocusHandle,
    refresh_task: Option<Task<()>>,
    refresh_needed: bool,
    branches_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    _auto_poll_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WorktreeViewEvent> for WorktreeView {}

impl Focusable for WorktreeView {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        match (self.mode, &self.checkout) {
            (SelectorMode::Checkouts, Some((view, _))) => view.read(cx).focus_handle(cx),
            _ => self.focus_handle.clone(),
        }
    }
}

impl WorktreeView {
    pub(super) fn observe_pane_height(view: &Entity<Self>, height: f32, cx: &mut gpui::App) {
        let limit = selector_body_height(height);
        if view.read(cx).body_max_height == limit {
            return;
        }
        let view = view.downgrade();
        cx.defer(move |cx| {
            let _ = view.update(cx, |this, cx| {
                this.body_max_height = limit;
                if let Some((checkout, _)) = &this.checkout {
                    checkout.update(cx, |view, cx| view.set_body_max_height(limit, cx));
                }
                cx.notify();
            });
        });
    }

    pub fn new(
        pane_id: PaneId,
        repo_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let branch_input = cx.new(|cx| {
            TextInput::new("New branch name", cx).with_font_size(px(12.0))
        });
        let filter_input = cx.new(|cx| {
            TextInput::new("Filter worktrees…", cx).with_font_size(px(11.5))
        });
        let theme_sub = cx.observe_global::<AppThemeState>(|_, cx| cx.notify());
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            if this.mode == SelectorMode::Worktrees {
                cx.emit(WorktreeViewEvent::Focused(this.pane_id));
            }
        });
        let branch_sub =
            cx.subscribe_in(&branch_input, window, |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.submit_create_worktree(window, cx),
                TextInputEvent::Cancel => {
                    this.creating = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Changed => {
                    cx.notify();
                }
                _ => {}
            });
        let filter_sub =
            cx.subscribe_in(&filter_input, window, |this, _, event, window, cx| match event {
                TextInputEvent::Cancel => {
                    this.filter_input.update(cx, |i, cx| i.clear(cx));
                    window.focus(&this.focus_handle, cx);
                }
                TextInputEvent::Changed => {
                    this.scroll_handle.set_offset(Point::default());
                    cx.notify();
                }
                TextInputEvent::MoveUp => this.step_selection(false, cx),
                TextInputEvent::MoveDown => this.step_selection(true, cx),
                TextInputEvent::Submit => window.focus(&this.focus_handle, cx),
                _ => {}
            });

        let auto_poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(5))
                    .await;
                let res = this.update(cx, |view, cx| view.refresh_internal(false, cx));
                if res.is_err() {
                    break;
                }
            }
        });

        let mut view = Self {
            pane_id,
            repo_root,
            mode: SelectorMode::Worktrees,
            checkout: None,
            body_max_height: selector_body_height(f32::from(window.viewport_size().height)),
            worktrees: Vec::new(),
            local_branches: vec!["HEAD".to_string()],
            base_branch: "HEAD".to_string(),
            selected_path: None,
            load_error: None,
            action_feedback: None,
            confirm_remove: ConfirmRemoveState::None,
            creating: false,
            loading: true,
            busy: false,
            branch_input,
            filter_input,
            scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            focus_handle,
            refresh_task: None,
            refresh_needed: false,
            branches_task: None,
            action_task: None,
            _auto_poll_task: auto_poll_task,
            _subscriptions: vec![theme_sub, focus_in_sub, branch_sub, filter_sub],
        };
        view.refresh_internal(true, cx);
        view
    }

    fn set_mode(&mut self, mode: SelectorMode, window: &mut Window, cx: &mut Context<Self>) {
        if mode == self.mode {
            return;
        }
        if self.context_menu.is_open() {
            ContextMenu::close(self, |view| &mut view.context_menu, cx);
        }
        self.mode = mode;
        match mode {
            SelectorMode::Worktrees => {
                self.emit_inspection(cx);
                self.refresh_internal(false, cx);
                window.focus(&self.focus_handle, cx);
            }
            SelectorMode::Checkouts => {
                let (view, _) = self.checkout.get_or_insert_with(|| {
                    let view = cx.new(|cx| {
                        CheckoutView::new(
                            self.pane_id,
                            self.repo_root.clone(),
                            self.body_max_height,
                            window,
                            cx,
                        )
                    });
                    let subscription = cx.subscribe_in(&view, window, |this, _, event, _, cx| {
                        if this.mode == SelectorMode::Checkouts {
                            cx.emit(event.clone());
                        }
                    });
                    (view, subscription)
                });
                view.update(cx, |view, cx| view.activate(cx));
                window.focus(&view.read(cx).focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    fn refresh_internal(&mut self, show_loading: bool, cx: &mut Context<Self>) {
        if self.mode != SelectorMode::Worktrees || self.busy {
            return;
        }
        if show_loading && !self.loading {
            self.loading = true;
            cx.notify();
        }
        if self.refresh_task.is_some() {
            return;
        }
        self.refresh_needed = false;

        let root = self.repo_root.clone();
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { collect_worktree_rows(&root) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.refresh_task = None;
                if view.refresh_needed {
                    // A mutation finished after this query began. Refresh once
                    // more instead of applying a pre-mutation snapshot.
                    view.refresh_internal(false, cx);
                    return;
                }

                let mut changed = std::mem::take(&mut view.loading);
                match result {
                    Ok(rows) => {
                        if view.worktrees != rows {
                            view.worktrees = rows;
                            view.reconcile_removed_rows(cx);
                            changed = true;
                        }
                        changed |= view.load_error.take().is_some();
                    }
                    Err(err) if view.load_error.as_deref() != Some(err.as_str()) => {
                        view.load_error = Some(err);
                        changed = true;
                    }
                    Err(_) => {}
                }
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    fn refresh_local_branches(&mut self, cx: &mut Context<Self>) {
        if self.branches_task.is_some() {
            return;
        }
        let root = self.repo_root.clone();
        self.branches_task = Some(cx.spawn(async move |this, cx| {
            let branches = cx
                .background_spawn(async move { list_local_branches(&root) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.branches_task = None;
                if !branches.contains(&view.base_branch) {
                    view.base_branch = "HEAD".to_string();
                }
                view.local_branches = branches;
                if view.creating {
                    cx.notify();
                }
            });
        }));
    }

    fn finish_action(&mut self, changed: bool, cx: &mut Context<Self>) {
        self.busy = false;
        self.refresh_needed |= changed;
        if self.refresh_needed {
            self.refresh_internal(false, cx);
        }
        cx.notify();
    }

    fn reconcile_removed_rows(&mut self, cx: &mut Context<Self>) {
        if self.selected_path.as_ref().is_some_and(|path| {
            !self.worktrees.iter().any(|row| &row.info.path == path)
        }) {
            self.inspect(None, cx);
        }
        if self.confirm_remove.target().is_some_and(|(path, _)| {
            !self.worktrees.iter().any(|row| row.info.path == path && row.can_remove())
        }) {
            self.confirm_remove = ConfirmRemoveState::None;
        }
    }

    fn main_worktree_root(&self) -> &Path {
        self.worktrees
            .iter()
            .find(|row| row.info.is_main)
            .map(|row| row.info.path.as_path())
            .unwrap_or(self.repo_root.as_path())
    }

    fn inspect(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.selected_path != path {
            self.selected_path = path;
            if self.mode == SelectorMode::Worktrees {
                self.emit_inspection(cx);
                cx.notify();
            }
        }
    }

    fn emit_inspection(&self, cx: &mut Context<Self>) {
        cx.emit(WorktreeViewEvent::Inspect(
            self.selected_path.as_ref().unwrap_or(&self.repo_root).clone(),
        ));
    }

    fn inspect_row(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(row) = self.worktrees.iter().find(|row| row.info.path == path)
            && !row.is_selected(self.selected_path.as_deref())
        {
            self.inspect((!row.is_current).then(|| path.to_path_buf()), cx);
        }
    }

    fn toggle_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.creating = !self.creating;
        self.confirm_remove = ConfirmRemoveState::None;
        if self.creating {
            self.refresh_local_branches(cx);
            self.scroll_handle.scroll_to_top_of_item(0);
            self.branch_input.update(cx, |input, cx| {
                input.clear(cx);
                input.focus(window, cx);
            });
        } else {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn cancel_inline_states(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        if self.confirm_remove != ConfirmRemoveState::None {
            self.confirm_remove = ConfirmRemoveState::None;
            changed = true;
        }
        if self.creating {
            self.creating = false;
            window.focus(&self.focus_handle, cx);
            changed = true;
        }
        if changed {
            cx.notify();
        }
        changed
    }

    fn step_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let query = self.filter_input.read(cx).value().trim();
        let Some((position, row)) =
            step_worktree(&self.worktrees, self.selected_path.as_deref(), query, forward)
        else {
            return;
        };
        let selected = self.selected_path.as_deref();
        self.scroll_handle.scroll_to_item(position + FIRST_WORKTREE_SCROLL_ITEM);
        if !row.is_selected(selected) {
            self.inspect((!row.is_current).then(|| row.info.path.clone()), cx);
        } else {
            cx.notify();
        }
    }

    fn selected_visible_row(&self, cx: &Context<Self>) -> Option<&WorktreeRow> {
        let query = self.filter_input.read(cx).value().trim();
        self.worktrees
            .iter()
            .find(|row| row.is_selected(self.selected_path.as_deref()) && row.matches(query))
    }

    fn open_space(&self, row: &WorktreeRow, cx: &mut Context<Self>) {
        let path = if row.is_current {
            &self.repo_root
        } else {
            &row.info.path
        };
        cx.emit(WorktreeViewEvent::OpenSpace {
            path: path.clone(),
            name: worktree_space_name(&row.info),
        });
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode != SelectorMode::Worktrees || self.context_menu.is_open() {
            return;
        }

        let key = event.keystroke.key.as_str();
        if key == "escape" && self.cancel_inline_states(window, cx) {
            cx.stop_propagation();
            return;
        }

        if self
            .branch_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            return;
        }

        if event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
        {
            return;
        }

        match key {
            "down" => {
                self.step_selection(true, cx);
                cx.stop_propagation();
            }
            "up" => {
                self.step_selection(false, cx);
                cx.stop_propagation();
            }
            "enter" => {
                if let Some(row) = self.selected_visible_row(cx) {
                    self.open_space(row, cx);
                    cx.stop_propagation();
                }
            }
            "f10" if event.keystroke.modifiers.shift => {
                if let Some(row) = self.selected_visible_row(cx) {
                    let path = row.info.path.clone();
                    let position = self.scroll_handle.bounds().origin;
                    self.open_row_context_menu(&path, position, window, cx);
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn run_prune(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let repo_root = self.repo_root.clone();
        self.busy = true;
        self.action_feedback = None;
        self.scroll_handle.scroll_to_top_of_item(0);
        cx.notify();

        self.action_task = Some(cx.spawn(async move |this, cx| {
            let res = smol::unblock(move || run_git_worktree_prune(&repo_root)).await;
            let _ = this.update(cx, |view, cx| {
                let changed = res.is_ok();
                match res {
                    Ok(output) => {
                        let msg = if output.is_empty() {
                            "Pruned stale worktree metadata.".to_string()
                        } else {
                            format!("Pruned worktrees: {output}")
                        };
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Success,
                            message: msg,
                        });
                    }
                    Err(err) => {
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Danger,
                            message: format!("Failed to prune worktrees: {err}"),
                        });
                    }
                }
                view.finish_action(changed, cx);
            });
        }));
    }

    fn submit_create_worktree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.loading || self.branches_task.is_some() {
            return;
        }
        let branch = self.branch_input.read(cx).value().trim().to_string();
        if branch.is_empty() {
            self.action_feedback = Some(ActionFeedback {
                tone: FeedbackTone::Warning,
                message: "Enter a Git branch name to create a worktree.".to_string(),
            });
            cx.notify();
            return;
        }
        let sanitized = sanitize_branch_segment(&branch);
        if sanitized.is_empty() {
            self.action_feedback = Some(ActionFeedback {
                tone: FeedbackTone::Warning,
                message: "Branch name must contain at least one letter or digit.".to_string(),
            });
            cx.notify();
            return;
        }

        let repo_root = self.repo_root.clone();
        let base_root = self.main_worktree_root().to_path_buf();
        let wt_path = target_worktree_path(&base_root, &sanitized);
        let base_branch = self.base_branch.clone();
        let branch_display = branch.clone();
        let preview_display = format!(".worktrees/{sanitized}");

        self.busy = true;
        self.action_feedback = None;
        self.confirm_remove = ConfirmRemoveState::None;
        cx.notify();

        self.action_task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    create_git_worktree_with_base(&repo_root, &branch, &wt_path, &base_branch)
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                let changed = res.is_ok();
                match res {
                    Ok(_) => {
                        view.creating = false;
                        if view.mode == SelectorMode::Worktrees
                            && view.branch_input.read(cx).focus_handle(cx).is_focused(window)
                        {
                            window.focus(&view.focus_handle, cx);
                        }
                        view.branch_input.update(cx, |input, cx| input.clear(cx));
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Success,
                            message: format!(
                                "Created worktree for '{branch_display}' at {preview_display}."
                            ),
                        });
                    }
                    Err(err) => {
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Danger,
                            message: format!("Failed to create worktree '{branch_display}': {err}"),
                        });
                    }
                }
                view.finish_action(changed, cx);
            });
        }));
    }

    fn begin_remove_confirm(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.removable_row(path).is_none() {
            return;
        }
        self.creating = false;
        self.confirm_remove = ConfirmRemoveState::Standard {
            path: path.to_path_buf(),
        };
        self.scroll_handle.scroll_to_top_of_item(0);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn removable_row(&self, path: &Path) -> Option<&WorktreeRow> {
        self.worktrees.iter().find(|row| row.info.path == path && row.can_remove())
    }

    fn execute_remove_worktree(&mut self, cx: &mut Context<Self>) {
        let Some((path, force)) = self.confirm_remove.target() else {
            return;
        };
        if self.busy {
            return;
        }
        let Some(row) = self.removable_row(path) else {
            return;
        };
        let path = row.info.path.clone();
        let label = worktree_space_name(&row.info);
        let repo_root = self.repo_root.clone();
        let path_for_task = path.clone();
        self.busy = true;
        self.confirm_remove = ConfirmRemoveState::None;
        self.action_feedback = None;
        cx.notify();

        self.action_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    remove_git_worktree(&repo_root, &path_for_task, force)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let changed = res.is_ok();
                match res {
                    Ok(()) => {
                        view.worktrees.retain(|row| row.info.path != path);
                        view.reconcile_removed_rows(cx);
                        let verb = if force { "Force-removed" } else { "Removed" };
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Success,
                            message: format!("{verb} worktree '{label}'."),
                        });
                    }
                    Err(err) if !force && is_dirty_remove_error(&err) => {
                        view.confirm_remove = ConfirmRemoveState::Force { path };
                        view.scroll_handle.scroll_to_top_of_item(0);
                    }
                    Err(err) => {
                        view.action_feedback = Some(ActionFeedback {
                            tone: FeedbackTone::Danger,
                            message: format!("Failed to remove worktree '{label}': {err}"),
                        });
                    }
                }
                view.finish_action(changed, cx);
            });
        }));
    }

    fn open_row_context_menu(
        &mut self,
        path: &Path,
        position: Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use WorktreeContextAction::*;
        let Some(row) = self.worktrees.iter().find(|row| row.info.path == path) else {
            return;
        };
        let can_remove = row.can_remove() && !self.busy;
        self.inspect_row(path, cx);
        window.focus(&self.focus_handle, cx);

        let mut items = vec![
            (Some(OpenSpace), Item::action("Open Terminal Space").with_icon(glyph::Terminal)),
            (Some(LaunchAgent), Item::action("Launch Coding Agent").with_icon(glyph::Bot)),
            (Some(OpenDiff), Item::action("Open Diff").with_icon(glyph::FileDiff)),
            (None, Item::Separator),
            (Some(CopyPath), Item::action("Copy Path").with_icon(glyph::Copy)),
        ];
        if can_remove {
            items.push((None, Item::Separator));
            items.push((Some(BeginRemove), Item::action("Remove Worktree…").with_icon(glyph::Trash)));
        }

        let (actions, items): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let path = path.to_path_buf();
        self.context_menu.open(
            WorktreeMenuKey::Row(path.clone()),
            Place::At(position),
            items,
            move |view, picked, window, cx| {
                let Some(row) = view.worktrees.iter().find(|row| row.info.path == path) else {
                    return;
                };
                let action = picked.first().and_then(|&idx| actions.get(idx)).copied().flatten();
                match action {
                    Some(OpenSpace) => view.open_space(row, cx),
                    Some(LaunchAgent) => cx.emit(WorktreeViewEvent::LaunchAgentInDir(path.clone())),
                    Some(OpenDiff) => cx.emit(WorktreeViewEvent::OpenDiffInDir(path.clone())),
                    Some(CopyPath) => cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string())),
                    Some(BeginRemove) => view.begin_remove_confirm(&path, window, cx),
                    None => {}
                }
            },
            window,
            cx,
        );
    }

    fn toggle_base_branch_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.branches_task.is_some() {
            return;
        }
        ContextMenu::toggle(
            self,
            |v| &mut v.context_menu,
            WorktreeMenuKey::BaseBranch,
            Place::Below,
            |view, _, _| {
                let items = view.local_branches.iter().map(|branch| {
                    Item::action(branch.clone())
                        .with_icon(glyph::GitBranch)
                        .checked(*branch == view.base_branch)
                }).collect();
                (items, |view: &mut WorktreeView, path: &[usize], _, cx| {
                    if let Some(picked) = path.first().and_then(|&idx| view.local_branches.get(idx)) {
                        view.base_branch = picked.clone();
                        cx.notify();
                    }
                })
            },
            window,
            cx,
        );
    }

    fn render_feedback_strip(
        &self,
        fb: ActionFeedback,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let dismiss = div()
            .id(SharedString::from(format!("wt-feedback-dismiss-{pane_key}")))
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
                this.action_feedback = None;
                cx.notify();
            }))
            .child(bicons::icon(glyph::X).size(px(12.0)).text_color(bt.text_muted));

        let (icon, color) = match fb.tone {
            FeedbackTone::Danger => (glyph::TriangleAlert, bt.danger),
            FeedbackTone::Warning => (glyph::TriangleAlert, bt.warning),
            FeedbackTone::Success => (glyph::Check, bt.success),
        };
        div()
            .w_full()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(color.opacity(0.08))
            .text_style(TextStyle::Caption)
            .text_color(bt.text)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(bicons::icon(icon).size(px(12.0)).flex_none().text_color(color))
            .child(div().flex_1().min_w_0().child(fb.message))
            .child(dismiss)
            .into_any_element()
    }

    fn render_row(
        &self,
        row: &WorktreeRow,
        idx: usize,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = row.is_selected(self.selected_path.as_deref());
        let path = row.info.path.clone();
        let menu_path = path.clone();
        let more_path = path.clone();
        let path_label: SharedString = row.info.path.display().to_string().into();
        let branch_label = row.info.branch.clone().unwrap_or_else(|| {
            if row.info.head.is_empty() {
                "Detached HEAD".to_string()
            } else {
                format!("Detached · {}", row.info.head)
            }
        });
        let hover_bg = bt.element_hover;
        let dirty = row.info.dirty_files;
        let current_color = bt.accent;
        div()
            .id(SharedString::from(format!("wt-card-{pane_key}-{idx}")))
            .h(px(28.0))
            .w_full()
            .min_w_0()
            .flex_none()
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .items_center()
            .when(is_selected, |el| el.bg(bt.selection.opacity(0.35)))
            .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
            .on_secondary_press(cx.listener(move |this, position, window, cx| {
                cx.stop_propagation();
                this.open_row_context_menu(&menu_path, *position, window, cx);
            }))
            .child(
                div()
                    .id(SharedString::from(format!("wt-select-{pane_key}-{idx}")))
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .tooltip(move |window, cx| Tooltip::text(path_label.clone(), window, cx))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus_handle, cx);
                        this.inspect_row(&path, cx);
                        if matches!(event, ClickEvent::Mouse(mouse) if mouse.down.click_count == 2 || mouse.up.click_count == 2)
                            && let Some(row) = this.worktrees.iter().find(|row| row.info.path == path)
                        {
                            this.open_space(row, cx);
                        }
                    }))
                    .child(
                        bicons::icon(glyph::GitBranch)
                            .size(px(13.0))
                            .flex_none()
                            .text_color(if row.is_current { current_color } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_style(TextStyle::Callout)
                            .text_color(bt.text)
                            .when(is_selected, |el| el.font_weight(FontWeight::SEMIBOLD))
                            .child(branch_label),
                    )
                    .when(row.is_current, |el| {
                        el.child(div().flex_none().text_style(TextStyle::Caption).text_color(current_color).child("Current"))
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_style(TextStyle::Caption)
                            .text_color(if dirty == 0 { bt.text_muted } else { bt.warning })
                            .child(format!("{dirty} changed")),
                    ),
            )
            .child(
                bt.icon_button(glyph::Ellipsis, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(SharedString::from(format!("wt-more-{pane_key}-{idx}")))
                    .flex_none()
                    .tooltip(|window, cx| Tooltip::text("Worktree Actions", window, cx))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.open_row_context_menu(&more_path, event.position(), window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_create_form(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let branch = sanitize_branch_segment(self.branch_input.read(cx).value());
        let can_create =
            !branch.is_empty() && !self.busy && !self.loading && self.branches_task.is_none();
        let path: SharedString = if branch.is_empty() {
            ".worktrees/<branch-name>".into()
        } else {
            format!(".worktrees/{branch}").into()
        };
        let relative: &str = path.as_ref();
        let full_path: SharedString = self.main_worktree_root().join(relative).display().to_string().into();
        let hover_bg = bt.element_hover;
        let base_menu = self.context_menu.render_for(
            &WorktreeMenuKey::BaseBranch,
            format!("wt-base-branch-menu-{pane_key}"),
            |v| &mut v.context_menu,
            window,
            cx,
        );
        let base_trigger = ContextMenu::trigger(
            bt.select_trigger(self.base_branch.clone())
                .id(SharedString::from(format!("wt-base-picker-{pane_key}")))
                .w_full()
                .py(px(3.0))
                .when(self.branches_task.is_some(), |el| el.opacity(0.55))
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_base_branch_menu(window, cx))),
            |v| &mut v.context_menu,
            WorktreeMenuKey::BaseBranch,
            cx,
        );

        div()
            .id(SharedString::from(format!("wt-create-form-{pane_key}")))
            .w_full()
            .min_w_0()
            .border_1()
            .border_color(bt.border_faint)
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.surface)
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .min_w_0()
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(BezelTheme::button_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .child(self.branch_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_none().text_style(TextStyle::Caption).text_color(bt.text_muted).child("Base branch"))
                    .child(div().relative().flex_1().min_w_0().child(base_trigger).children(base_menu)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("wt-target-preview-{pane_key}")))
                    .min_w_0()
                    .truncate()
                    .font_family(ui_font_mono(bt))
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_muted)
                    .tooltip(move |window, cx| Tooltip::text(full_path.clone(), window, cx))
                    .child(path),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        bt.button("Cancel", ButtonStyle::Ghost, None)
                            .control_size(ControlSize::Small)
                            .id(SharedString::from(format!("wt-create-cancel-{pane_key}")))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_inline_states(window, cx);
                            })),
                    )
                    .child(
                        bt.button(
                            if self.busy { "Creating…" } else { "Create Worktree" },
                            ButtonStyle::Prominent,
                            None,
                        )
                        .control_size(ControlSize::Small)
                        .id(SharedString::from(format!("wt-create-confirm-{pane_key}")))
                        .when(!can_create, |el| el.opacity(0.45).cursor_default())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if can_create {
                                this.submit_create_worktree(window, cx);
                            }
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_remove_confirm(
        &self,
        row: &WorktreeRow,
        force: bool,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = worktree_space_name(&row.info);
        let prompt = if force {
            format!("Discard local changes and remove '{label}'?")
        } else {
            format!("Remove worktree '{label}'?")
        };
        div()
            .w_full()
            .min_w_0()
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.danger.opacity(0.08))
            .border_1()
            .border_color(bt.danger.opacity(0.32))
            .px(px(6.0))
            .py(px(4.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .child(div().w_full().text_style(TextStyle::Caption).text_color(bt.danger_muted).child(prompt))
            .child(
                bt.button("Cancel", ButtonStyle::Ghost, None)
                    .ml_auto()
                    .control_size(ControlSize::Small)
                    .id(SharedString::from(format!("wt-rm-cancel-{pane_key}")))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_remove = ConfirmRemoveState::None;
                        cx.notify();
                    })),
            )
            .child(
                bt.button(
                    if force { "Force Remove" } else { "Remove Worktree" },
                    ButtonStyle::Destructive,
                    None,
                )
                .control_size(ControlSize::Small)
                .id(SharedString::from(format!("wt-rm-confirm-{pane_key}")))
                .when(self.busy, |el| el.opacity(0.45).cursor_default())
                .on_click(cx.listener(|this, _, _, cx| this.execute_remove_worktree(cx))),
            )
            .into_any_element()
    }

    fn render_header(&self, pane_key: u64, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let modes = [
            ("Worktrees", SelectorMode::Worktrees),
            ("Checkouts", SelectorMode::Checkouts),
        ];
        let mode_picker = bt
            .toggle_group()
            .id(("wt-mode", pane_key))
            .flex_none()
            .children(modes.into_iter().map(|(label, mode)| {
                bt.toggle_group_item(label, self.mode == mode)
                    .id(label)
                    .px(px(3.0))
                    .text_size(px(11.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_mode(mode, window, cx);
                    }))
            }));
        div()
            .min_h(px(WORKTREE_HEADER_HEIGHT))
            .w_full()
            .px(px(4.0))
            .flex_wrap()
            .gap_x(px(4.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .flex_none()
            .child(mode_picker)
            .when(self.mode == SelectorMode::Worktrees && (self.loading || self.busy), |el| {
                el.child(loaders::mini_gradient_spinner(
                    format!("wt-spin-{pane_key}"),
                    2.0,
                    Painter::of(cx),
                    cx,
                ))
            })
            .when(self.mode == SelectorMode::Worktrees, |el| el.child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        bt.icon_button(glyph::Scissors, ButtonStyle::Ghost, None)
                            .control_size(ControlSize::Small)
                            .id(SharedString::from(format!("wt-prune-{pane_key}")))
                            .when(self.busy, |el| el.opacity(0.45).cursor_default())
                            .tooltip(|window, cx| Tooltip::text("Prune stale worktree metadata", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| this.run_prune(cx))),
                    )
                    .child(
                        bt.icon_button(glyph::RefreshCw, ButtonStyle::Ghost, None)
                            .control_size(ControlSize::Small)
                            .id(SharedString::from(format!("wt-refresh-{pane_key}")))
                            .when(self.busy || self.loading, |el| el.opacity(0.45).cursor_default())
                            .tooltip(|window, cx| Tooltip::text("Refresh Worktrees", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.busy && !this.loading {
                                    this.refresh_internal(true, cx);
                                }
                            })),
                    )
                    .child(
                        bt.button("New", if self.creating { ButtonStyle::Secondary } else { ButtonStyle::Prominent }, None)
                            .control_size(ControlSize::Small)
                            .id(SharedString::from(format!("wt-new-toggle-{pane_key}")))
                            .when(self.busy, |el| el.opacity(0.45).cursor_default())
                            .tooltip(|window, cx| Tooltip::text("New Worktree", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_create(window, cx))),
                    ),
            ))
            .into_any_element()
    }

    fn render_worktrees(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;

        let has_filter = !self.filter_input.read(cx).value().trim().is_empty();
        let controls = div()
            .flex_none()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .when(self.creating, |el| el.child(self.render_create_form(pane_key, bt, window, cx)))
            .when_some(self.action_feedback.clone(), |el, fb| {
                el.child(self.render_feedback_strip(fb, pane_key, bt, cx))
            })
            .when_some(self.load_error.clone(), |el, err| {
                el.child(bt.error_strip(err).mt(px(0.0)))
            })
            .when_some(self.confirm_remove.target().and_then(|(path, force)| {
                self.removable_row(path).map(|row| (row, force))
            }), |el, (row, force)| {
                el.child(self.render_remove_confirm(row, force, pane_key, bt, cx))
            });
        let filter = div()
            .w_full()
            .h(px(FILTER_HEIGHT))
            .px(px(7.0))
            .flex()
            .items_center()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(bicons::icon(glyph::Search).size(px(12.0)).text_color(bt.text_faint))
                    .child(div().flex_1().min_w_0().child(self.filter_input.clone()))
                    .when(has_filter, |bar| {
                        bar.child(
                            div()
                                .id(SharedString::from(format!("wt-clear-filter-{pane_key}")))
                                .size(px(16.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| Tooltip::text("Clear Worktree Filter", window, cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.filter_input.update(cx, |input, cx| input.clear(cx));
                                    this.scroll_handle.set_offset(Point::default());
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }))
                                .child(bicons::icon(glyph::X).size(px(11.0)).text_color(bt.text_muted)),
                        )
                    }),
            );
        let row_menu = if self.context_menu.showing(&WorktreeMenuKey::BaseBranch) {
            None
        } else {
            self.context_menu.render(format!("wt-row-context-menu-{pane_key}"), |v| &mut v.context_menu, window, cx)
        };
        let query = self.filter_input.read(cx).value().trim().to_owned();
        let mut rows = self.worktrees.iter().enumerate()
            .filter(|(_, row)| row.matches(&query))
            .peekable();
        let empty_message = if rows.peek().is_some() || self.load_error.is_some() {
            None
        } else if self.loading {
            Some("Loading worktrees…")
        } else if has_filter {
            Some("No matching worktrees")
        } else {
            Some("No Git worktrees found")
        };
        let list = div()
            .id(SharedString::from(format!("wt-list-scroll-{pane_key}")))
            .w_full()
            .min_w_0()
            .max_h(px(self.body_max_height - FILTER_HEIGHT))
            .px(px(7.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(controls)
            .children(rows.map(|(idx, row)| self.render_row(row, idx, pane_key, bt, cx)))
            .when_some(empty_message, |el, msg| {
                el.child(div().p(px(5.0)).text_style(TextStyle::Caption).text_color(bt.text_muted).child(msg))
            });

        div()
            .w_full()
            .min_w_0()
            .child(filter)
            .child(
                scroll::Viewport::new(format!("wt-list-vp-{pane_key}"), list, Axis::Vertical)
                    .track_scroll(&self.scroll_handle),
            )
            .children(row_menu)
            .into_any_element()
    }
}

impl Render for WorktreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let header = self.render_header(pane_key, &bt, cx);
        let body = match (self.mode, &self.checkout) {
            (SelectorMode::Checkouts, Some((view, _))) => view.clone().into_any_element(),
            _ => self.render_worktrees(pane_key, &bt, window, cx),
        };
        div()
            .id(SharedString::from(format!("worktree-view-{pane_key}")))
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .font_family(ui_font_sans(&bt))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(header)
            .child(body)
    }
}

fn worktree_space_name(wt: &GitWorktreeInfo) -> String {
    wt.branch.clone().unwrap_or_else(|| {
        wt.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("worktree")
            .to_string()
    })
}

fn step_worktree<'a>(
    rows: &'a [WorktreeRow],
    selected: Option<&Path>,
    query: &str,
    forward: bool,
) -> Option<(usize, &'a WorktreeRow)> {
    let mut visible = rows.iter().filter(|row| row.matches(query)).enumerate();
    let first = visible.next()?;
    if forward {
        let mut visible = std::iter::once(first).chain(visible);
        Some(
            visible.find(|(_, row)| row.is_selected(selected))
                .map_or(first, |current| visible.next().unwrap_or(current)),
        )
    } else {
        let mut previous = first;
        if !first.1.is_selected(selected) {
            for next in visible {
                if next.1.is_selected(selected) {
                    break;
                }
                previous = next;
            }
        }
        Some(previous)
    }
}

fn list_local_branches(repo_root: &Path) -> Vec<String> {
    let mut branches = vec!["HEAD".to_string()];
    let out = Command::new("git")
        .current_dir(repo_root)
        .args([
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads/",
        ])
        .output();

    if let Ok(out) = out
        && out.status.success()
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut detected: Vec<String> = stdout
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        // Promote `main` / `master` right after `HEAD` if present.
        if let Some(pos) = detected.iter().position(|b| b == "main") {
            let main = detected.remove(pos);
            branches.push(main);
        } else if let Some(pos) = detected.iter().position(|b| b == "master") {
            let master = detected.remove(pos);
            branches.push(master);
        }
        for b in detected {
            if !branches.contains(&b) {
                branches.push(b);
            }
        }
    }
    branches
}

fn run_git_worktree_prune(repo_root: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(["worktree", "prune", "-v"])
        .output()
        .map_err(|e| format!("failed to run git worktree prune: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Ok(if !stdout.is_empty() { stdout } else { stderr })
}

fn create_git_worktree_with_base(
    repo_root: &Path,
    branch: &str,
    wt_path: &Path,
    base_branch: &str,
) -> Result<PathBuf, String> {
    let base = base_branch.trim();
    if base.is_empty() || base == "HEAD" {
        return create_git_worktree(repo_root, branch, wt_path).map_err(|e| e.to_string());
    }
    let branch_trimmed = branch.trim();
    if branch_trimmed.is_empty() || branch_trimmed.starts_with('-') {
        return Err("Invalid branch name.".to_string());
    }
    if base.starts_with('-') {
        return Err("Invalid base branch name.".to_string());
    }

    // If the target branch already exists locally, delegate to `create_git_worktree`.
    let branch_exists = Command::new("git")
        .current_dir(repo_root)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch_trimmed}"),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if branch_exists {
        return create_git_worktree(repo_root, branch_trimmed, wt_path).map_err(|e| e.to_string());
    }

    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }

    let out = Command::new("git")
        .current_dir(repo_root)
        .arg("worktree")
        .arg("add")
        .arg("-b")
        .arg(branch_trimmed)
        .arg(wt_path)
        .arg(base)
        .output()
        .map_err(|e| format!("failed to run git worktree add: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(wt_path.to_path_buf())
}

fn collect_worktree_rows(repo_root: &Path) -> Result<Vec<WorktreeRow>, String> {
    let canonical_root = std::fs::canonicalize(repo_root).ok();
    let root = canonical_root.as_deref().unwrap_or(repo_root);
    let list = list_worktrees(repo_root).map_err(|e| e.to_string())?;
    let current_idx = current_worktree_index(
        root,
        list.iter().map(|wt| {
            std::fs::canonicalize(&wt.path)
                .map(std::borrow::Cow::Owned)
                .unwrap_or(std::borrow::Cow::Borrowed(wt.path.as_path()))
        }),
    );
    let mut rows: Vec<_> = list
        .into_iter()
        .enumerate()
        .map(|(idx, info)| WorktreeRow { info, is_current: current_idx == Some(idx) })
        .collect();
    if let Some(idx) = current_idx {
        rows[..=idx].rotate_right(1);
    }
    Ok(rows)
}

fn current_worktree_index<P: AsRef<Path>>(
    root: &Path,
    paths: impl IntoIterator<Item = P>,
) -> Option<usize> {
    let mut current = None;
    let mut max_depth = 0;
    for (idx, path) in paths.into_iter().enumerate() {
        let path = path.as_ref();
        if path == root {
            return Some(idx);
        }
        if root.starts_with(path) {
            let depth = path.components().count();
            if depth > max_depth {
                max_depth = depth;
                current = Some(idx);
            }
        }
    }
    current
}

fn sanitize_branch_segment(branch: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in branch.trim().chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            ch
        } else {
            '-'
        };
        if mapped == '-' {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(mapped);
            prev_dash = false;
        }
    }
    out.trim_matches(['-', '.']).to_string()
}

fn target_worktree_path(base_root: &Path, sanitized_branch: &str) -> PathBuf {
    base_root.join(".worktrees").join(sanitized_branch)
}

fn is_dirty_remove_error(err: &str) -> bool {
    err.contains(" contains modified or untracked files")
        || err.contains("working trees containing submodules cannot be moved or removed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_height_scales_with_pane_and_bounds_extremes() {
        assert_eq!(selector_body_height(200.0), 104.0);
        assert_eq!(selector_body_height(600.0), 162.0);
        assert_eq!(selector_body_height(900.0), 258.0);
        assert_eq!(selector_body_height(2000.0), 360.0);
    }

    #[test]
    fn branch_sanitization_stays_within_worktree_directory() {
        assert_eq!(sanitize_branch_segment("feat/worktree-ui"), "feat-worktree-ui");
        assert_eq!(sanitize_branch_segment("  --fix///a.b-- "), "fix-a.b");
        assert_eq!(sanitize_branch_segment("///"), "");
        assert_eq!(sanitize_branch_segment("../"), "");
    }

    #[test]
    fn only_git_data_loss_errors_offer_force_remove() {

        assert!(is_dirty_remove_error(
            "fatal: 'wt' contains modified or untracked files, use --force to delete it"
        ));
        assert!(is_dirty_remove_error(
            "fatal: working trees containing submodules cannot be moved or removed"
        ));
        assert!(!is_dirty_remove_error(
            "fatal: '/repo/.worktrees/dirty-submodule' is not a working tree"
        ));
        assert!(!is_dirty_remove_error(
            "fatal: cannot remove a locked working tree, lock reason: dirty"
        ));
    }

    #[test]
    fn current_space_uses_the_most_specific_worktree() {
        let candidates = ["/repo", "/repo/.worktrees/feature"];
        assert_eq!(current_worktree_index(Path::new("/repo"), candidates), Some(0));
        assert_eq!(
            current_worktree_index(Path::new("/repo/.worktrees/feature"), candidates),
            Some(1)
        );
        assert_eq!(
            current_worktree_index(Path::new("/repo/.worktrees/feature/crates"), candidates),
            Some(1)
        );
        assert_eq!(current_worktree_index(Path::new("/repo-other"), candidates), None);
    }

    #[test]
    fn keyboard_steps_only_through_filter_matches_without_wrapping() {
        let row = |path: &str, branch: Option<&str>, is_current| WorktreeRow {
            info: GitWorktreeInfo {
                path: path.into(),
                branch: branch.map(str::to_string),
                head: "abcdef0".into(),
                is_main: is_current,
                dirty_files: 0,
            },
            is_current,
        };
        let rows = [
            row("/repo", Some("main"), true),
            row("/trees/a", Some("Review/A"), false),
            row("/trees/detached", None, false),
            row("/trees/review-b", Some("staging"), false),
        ];
        let step = |selected, query, forward| {
            step_worktree(&rows, selected, query, forward)
                .map(|(pos, row)| (pos, row.info.path.as_path()))
        };
        let first = Some((0, Path::new("/trees/a")));
        let last = Some((1, Path::new("/trees/review-b")));
        assert_eq!(step(None, "REVIEW", true), first);
        assert_eq!(step(None, "review", false), last);
        assert_eq!(step(Some(Path::new("/trees/a")), "review", true), last);
        assert_eq!(step(Some(Path::new("/trees/review-b")), "review", true), last);
        assert_eq!(step(Some(Path::new("/trees/a")), "review", false), first);
        assert_eq!(step(None, "missing", true), None);
        assert_eq!(step(None, "DETACHED", true), Some((0, Path::new("/trees/detached"))));
        assert_eq!(step(Some(Path::new("/trees/a")), "", false), Some((0, Path::new("/repo"))));
    }
}
