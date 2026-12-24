use crate::components::{SubmitMode, TextArea, TextAreaEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use crate::worktree_view::{WorktreeView, WorktreeViewEvent};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{ControlSize, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::loaders;
use bezel::ui::menu::Item;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, Status as _,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, point,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use term_core::{
    GitScmStatus, PaneId, ScmFileEntry, collect_scm_status, git_commit, git_discard_file, git_pull,
    git_push, git_stage_all, git_stage_file, git_unstage_all, git_unstage_file,
    suggest_commit_message,
};

#[derive(Debug, Clone)]
pub enum ScmViewEvent {
    UntrackedCollapsed(PathBuf, bool),
    Focused(PaneId),
    OpenDiff(PathBuf),
    OpenFileDiff {
        repo_root: PathBuf,
        file_path: String,
        staged: bool,
    },
    StatusChanged,
    Worktree(WorktreeViewEvent),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScmSection {
    Staged,
    Changes,
    Untracked,
}

impl ScmSection {
    fn id_prefix(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Changes => "changes",
            Self::Untracked => "untracked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeTone {
    Success,
    Warning,
    Danger,
}

type Notice = (NoticeTone, String);

#[derive(Default, PartialEq, Eq)]
struct CommitDraft {
    message: String,
    amend: bool,
}

impl CommitDraft {
    fn matches(&self, message: &str, amend: bool) -> bool {
        self.message == message && self.amend == amend
    }
}

#[derive(Default)]
struct WorktreeState {
    // The active draft is in the composer. Park it here while inspecting another worktree.
    draft: CommitDraft,
    pending_notice: Option<Notice>,
    op_task: Option<Task<()>>,
}

#[derive(Default)]
struct WorktreeStates(HashMap<PathBuf, WorktreeState>);

impl WorktreeStates {
    fn park_draft(&mut self, root: PathBuf, draft: CommitDraft) {
        if !draft.message.is_empty() || draft.amend {
            self.0.entry(root).or_default().draft = draft;
        }
    }

    fn resume(&mut self, root: &Path) -> (CommitDraft, Option<Notice>) {
        self.0
            .get_mut(root)
            .map(|state| (std::mem::take(&mut state.draft), state.pending_notice.take()))
            .unwrap_or_default()
    }

    fn finish_inactive(
        &mut self,
        root: &Path,
        committed: Option<&CommitDraft>,
        notice: Option<Notice>,
    ) {
        let state = self.0.get_mut(root).expect("Git operation started for this root");
        if committed == Some(&state.draft) {
            state.draft = CommitDraft::default();
        }
        if notice.is_some() {
            state.pending_notice = notice;
        }
    }
}

enum GitOpOutcome {
    Silent,
    Notice(NoticeTone, String),
    Committed {
        submitted: CommitDraft,
        notice_tone: NoticeTone,
        notice: String,
    },
}

#[derive(Debug, Clone)]
enum ScmContextAction {
    OpenDiff {
        path: String,
        staged: bool,
    },
    OpenInEditor {
        path: String,
    },
    ToggleStage {
        path: String,
        staged: bool,
    },
    ArmDiscard {
        path: String,
    },
    CopyPath {
        path: String,
    },
}

/// Classification of the first (subject) line of a Git commit message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitSubjectStatus {
    Empty,
    Ideal,
    Long,
    TooLong,
}

/// Counts Unicode characters on the commit subject line and classifies against
/// the standard 50 / 72 character Git convention.
pub fn classify_commit_subject(message: &str) -> (usize, CommitSubjectStatus) {
    let first_line = message
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches('\r');
    let len = first_line.chars().count();
    let status = if len == 0 {
        CommitSubjectStatus::Empty
    } else if len <= 50 {
        CommitSubjectStatus::Ideal
    } else if len <= 72 {
        CommitSubjectStatus::Long
    } else {
        CommitSubjectStatus::TooLong
    };
    (len, status)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VisibleScmRow {
    section: ScmSection,
    path: String,
    staged: bool,
    untracked: bool,
}

/// Source Control inspector pane built on Bezel:
/// click-to-diff & keyboard-navigable file rows, hover-revealed stage/discard actions,
/// right-click context menu, multiline commit composer (`⌘↩`) with live subject counter,
/// two-step inline discard confirmation, and focus-aware background auto-refresh.
pub struct ScmView {
    pub pane_id: PaneId,
    /// The worktree currently inspected by the status and commit controls.
    pub repo_root: PathBuf,
    worktrees: Entity<WorktreeView>,
    target_generation: u64,
    worktree_states: WorktreeStates,
    status: GitScmStatus,
    status_loading: bool,
    commit_input: Entity<TextArea>,
    amend_mode: bool,
    selected_path: Option<String>,
    selected_section: Option<ScmSection>,
    pending_discard: Option<String>,
    staged_collapsed: bool,
    changes_collapsed: bool,
    untracked_collapsed: bool,
    banner: Option<Notice>,
    scroll_handle: ScrollHandle,
    context_menu: ContextMenu<Self>,
    pub focus_handle: FocusHandle,
    refresh_task: Option<Task<()>>,
    _auto_poll_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

fn untracked_collapsed_for(root: &Path, settings: &term_core::AppSettings) -> bool {
    settings
        .scm_untracked_by_root
        .get(root)
        .copied()
        .unwrap_or(settings.scm_collapse_untracked)
}

impl EventEmitter<ScmViewEvent> for ScmView {}

impl Focusable for ScmView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ScmView {
    pub fn new(
        pane_id: PaneId,
        repo_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let worktrees = cx.new(|cx| WorktreeView::new(pane_id, repo_root.clone(), window, cx));
        let worktree_sub = cx.subscribe_in(&worktrees, window, |this, _, event, _, cx| {
            match event {
                WorktreeViewEvent::Inspect(root) => this.inspect_worktree(root.clone(), cx),
                event => cx.emit(ScmViewEvent::Worktree(event.clone())),
            }
        });
        let commit_input = cx.new(|cx| {
            TextArea::new("Commit message (⌘↩ to commit)", cx)
                .with_font_size(px(12.0))
                .submit_mode(SubmitMode::CmdEnter)
                .min_height(px(54.0))
                .max_height(px(130.0))
        });
        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            this.untracked_collapsed = untracked_collapsed_for(
                &this.repo_root, &cx.global::<AppThemeState>().settings,
            );
            cx.notify();
        });
        let input_sub =
            cx.subscribe_in(&commit_input, window, |this, _, event, _, cx| match event {
                TextAreaEvent::Submit => this.commit_changes(false, cx),
                TextAreaEvent::Cancel => {
                    if this.pending_discard.take().is_some() {
                        cx.notify();
                    }
                }
                TextAreaEvent::Changed => {
                    // Keep the live subject-line character counter synchronized on every keystroke.
                    cx.notify();
                }
                _ => {}
            });
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(ScmViewEvent::Focused(this.pane_id));
            this.refresh_async_if_changed(cx);
        });

        // Lightweight 4s background poll that skips redundant redraws when status is unchanged.
        let auto_poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(4))
                    .await;
                let res = this.update(cx, |view, cx| view.refresh_async_if_changed(cx));
                if res.is_err() {
                    break;
                }
            }
        });

        let untracked_collapsed =
            untracked_collapsed_for(&repo_root, &cx.global::<AppThemeState>().settings);
        let mut view = Self {
            pane_id,
            repo_root,
            worktrees,
            target_generation: 0,
            worktree_states: WorktreeStates::default(),
            status: GitScmStatus::default(),
            status_loading: true,
            commit_input,
            amend_mode: false,
            selected_path: None,
            selected_section: None,
            pending_discard: None,
            staged_collapsed: false,
            changes_collapsed: false,
            untracked_collapsed,
            banner: None,
            scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            focus_handle,
            refresh_task: None,
            _auto_poll_task: auto_poll_task,
            _subscriptions: vec![theme_sub, input_sub, focus_in_sub, worktree_sub],
        };
        view.refresh_async(cx);
        view
    }

    pub fn focus_worktrees(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.worktrees.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn inspect_worktree(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.repo_root == root {
            return;
        }

        self.untracked_collapsed =
            untracked_collapsed_for(&root, &cx.global::<AppThemeState>().settings);
        let (restored, notice) = self.worktree_states.resume(&root);
        let old_root = std::mem::replace(&mut self.repo_root, root);
        self.worktree_states.park_draft(old_root, CommitDraft {
            message: self.commit_input.read(cx).value().to_owned(),
            amend: self.amend_mode,
        });
        self.commit_input.update(cx, |input, cx| input.set_value(restored.message, cx));
        self.amend_mode = restored.amend;
        self.banner = notice;

        self.target_generation += 1;
        self.refresh_task = None;
        self.status = GitScmStatus::default();
        self.status_loading = true;
        self.selected_path = None;
        self.selected_section = None;
        self.pending_discard = None;
        ContextMenu::close(self, |view| &mut view.context_menu, cx);
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        self.refresh_async(cx);
        cx.emit(ScmViewEvent::StatusChanged);
        cx.notify();
    }

    fn is_busy(&self) -> bool {
        self.worktree_states
            .0
            .get(&self.repo_root)
            .is_some_and(|state| state.op_task.is_some())
    }

    fn status_ready(&self) -> bool {
        !self.status_loading && !self.status.branch.is_empty()
    }

    fn can_commit(&self) -> bool {
        self.status_ready()
            && !self.is_busy()
            && (self.status.total_changed_files() > 0 || self.amend_mode)
    }

    // A handler from the previous frame must not apply its paths or commands to the new root.
    fn target_listener<E: ?Sized, F>(
        &self,
        cx: &Context<Self>,
        listener: F,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static + use<E, F>
    where
        F: Fn(&mut Self, &E, &mut Window, &mut Context<Self>) + 'static,
    {
        let generation = self.target_generation;
        let view = cx.entity().downgrade();
        move |event, window, cx| {
            let _ = view.update(cx, |this, cx| {
                if this.target_generation == generation {
                    listener(this, event, window, cx);
                }
            });
        }
    }

    pub fn display_title(&self) -> SharedString {
        let count = self.status.total_changed_files();
        if count > 0 {
            SharedString::from(format!("Git ({count})"))
        } else {
            SharedString::from("Git")
        }
    }

    pub fn refresh_async(&mut self, cx: &mut Context<Self>) {
        self.spawn_refresh(true, cx);
    }

    fn refresh_async_if_changed(&mut self, cx: &mut Context<Self>) {
        self.spawn_refresh(false, cx);
    }

    fn spawn_refresh(&mut self, force_notify: bool, cx: &mut Context<Self>) {
        if self.is_busy() || self.refresh_task.is_some() {
            return;
        }
        let root = self.repo_root.clone();
        let generation = self.target_generation;
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { collect_scm_status(&root) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.target_generation != generation {
                    return;
                }
                view.refresh_task = None;
                view.apply_status(status, force_notify, cx);
            });
        }));
    }

    fn apply_status(&mut self, status: GitScmStatus, force_notify: bool, cx: &mut Context<Self>) {
        let was_loading = std::mem::take(&mut self.status_loading);
        let changed = self.status != status;
        if changed {
            self.status = status;
            self.reconcile_selection_and_discard();
            cx.emit(ScmViewEvent::StatusChanged);
        }
        if was_loading || changed || force_notify {
            cx.notify();
        }
    }

    fn reconcile_selection_and_discard(&mut self) {
        if let Some(target) = &self.pending_discard {
            let still_present = self
                .status
                .unstaged
                .iter()
                .chain(self.status.untracked.iter())
                .any(|entry| entry.path == *target);
            if !still_present {
                self.pending_discard = None;
            }
        }

        if let Some(selected) = &self.selected_path {
            let visible = self.visible_rows();
            let exact = visible.iter().find(|r| {
                r.path == *selected
                    && self.selected_section.is_none_or(|sec| r.section == sec)
            });
            if exact.is_none() {
                if let Some(fallback) = visible.iter().find(|r| r.path == *selected) {
                    self.selected_section = Some(fallback.section);
                } else {
                    self.selected_path = None;
                    self.selected_section = None;
                }
            }
        }
    }

    fn visible_rows(&self) -> Vec<VisibleScmRow> {
        let mut rows = Vec::with_capacity(self.status.total_changed_files());
        if !self.staged_collapsed {
            for e in &self.status.staged {
                rows.push(VisibleScmRow {
                    section: ScmSection::Staged,
                    path: e.path.clone(),
                    staged: e.staged,
                    untracked: e.untracked,
                });
            }
        }
        if !self.changes_collapsed {
            for e in &self.status.unstaged {
                rows.push(VisibleScmRow {
                    section: ScmSection::Changes,
                    path: e.path.clone(),
                    staged: e.staged,
                    untracked: e.untracked,
                });
            }
        }
        if !self.untracked_collapsed {
            for e in &self.status.untracked {
                rows.push(VisibleScmRow {
                    section: ScmSection::Untracked,
                    path: e.path.clone(),
                    staged: e.staged,
                    untracked: e.untracked,
                });
            }
        }
        rows
    }

    fn selected_visible_row(&self) -> Option<VisibleScmRow> {
        let path = self.selected_path.as_deref()?;
        let rows = self.visible_rows();
        rows.iter()
            .find(|r| {
                r.path == path && self.selected_section.is_none_or(|sec| r.section == sec)
            })
            .or_else(|| rows.iter().find(|r| r.path == path))
            .cloned()
    }

    fn is_row_selected(&self, section: ScmSection, path: &str) -> bool {
        self.selected_path.as_deref() == Some(path)
            && self.selected_section.is_none_or(|sec| sec == section)
    }

    fn select_row(&mut self, section: ScmSection, path: String, cx: &mut Context<Self>) {
        self.selected_path = Some(path);
        self.selected_section = Some(section);
        cx.notify();
    }

    fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return;
        }
        let current_idx = self.selected_path.as_deref().and_then(|path| {
            rows.iter()
                .position(|r| {
                    r.path == path && self.selected_section.is_none_or(|sec| r.section == sec)
                })
                .or_else(|| rows.iter().position(|r| r.path == path))
        });
        let next_idx = match current_idx {
            Some(idx) => {
                if delta >= 0 {
                    (idx + delta as usize).min(rows.len() - 1)
                } else {
                    idx.saturating_sub(delta.unsigned_abs())
                }
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    rows.len() - 1
                }
            }
        };
        if let Some(target) = rows.get(next_idx) {
            self.selected_path = Some(target.path.clone());
            self.selected_section = Some(target.section);
            cx.notify();
        }
    }

    fn toggle_stage_file(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        self.run_git_op(
            move |root| {
                if staged {
                    git_unstage_file(root, &path)?;
                } else {
                    git_stage_file(root, &path)?;
                }
                Ok(GitOpOutcome::Silent)
            },
            cx,
        );
    }

    fn open_path_in_system_editor(&mut self, rel_path: String, cx: &mut Context<Self>) {
        let abs = self.repo_root.join(&rel_path);
        let generation = self.target_generation;
        cx.spawn(async move |this, cx| {
            let err_msg = cx
                .background_executor()
                .spawn(async move {
                    #[cfg(target_os = "macos")]
                    let res = std::process::Command::new("open").arg(&abs).spawn();
                    #[cfg(not(target_os = "macos"))]
                    let res = std::process::Command::new("xdg-open").arg(&abs).spawn();
                    res.err().map(|e| format!("Could not open {rel_path}: {e}"))
                })
                .await;
            if let Some(msg) = err_msg {
                let _ = this.update(cx, |view, cx| {
                    if view.target_generation != generation {
                        return;
                    }
                    view.banner = Some((NoticeTone::Danger, msg));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_row_context_menu(
        &mut self,
        section: ScmSection,
        entry: &ScmFileEntry,
        position: Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_path = Some(entry.path.clone());
        self.selected_section = Some(section);

        let path = entry.path.clone();
        let staged = entry.staged;
        let untracked = entry.untracked;

        let mut items = Vec::new();
        let mut actions: Vec<Option<ScmContextAction>> = Vec::new();

        items.push(Item::action("Open Diff").with_icon(glyph::FileDiff));
        actions.push(Some(ScmContextAction::OpenDiff {
            path: path.clone(),
            staged,
        }));

        items.push(Item::action("Open in Editor").with_icon(glyph::Code));
        actions.push(Some(ScmContextAction::OpenInEditor {
            path: path.clone(),
        }));

        items.push(Item::Separator);
        actions.push(None);

        items.push(
            Item::action(if staged { "Unstage File" } else { "Stage File" })
                .with_icon(if staged { glyph::Minus } else { glyph::Plus })
                .with_keystroke("Space"),
        );
        actions.push(Some(ScmContextAction::ToggleStage {
            path: path.clone(),
            staged,
        }));

        if !staged {
            items.push(
                Item::action(if untracked {
                    "Delete Untracked File…"
                } else {
                    "Discard Changes…"
                })
                .with_icon(if untracked {
                    glyph::Trash
                } else {
                    glyph::RotateCcw
                }),
            );
            actions.push(Some(ScmContextAction::ArmDiscard {
                path: path.clone(),
            }));
        }

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("Copy Path").with_icon(glyph::Copy));
        actions.push(Some(ScmContextAction::CopyPath { path }));
        let generation = self.target_generation;

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, menu_path, window, cx| {
                if view.target_generation != generation {
                    return;
                }
                let Some(&idx) = menu_path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    ScmContextAction::OpenDiff { path, staged } => {
                        cx.emit(ScmViewEvent::OpenFileDiff {
                            repo_root: view.repo_root.clone(),
                            file_path: path,
                            staged,
                        });
                    }
                    ScmContextAction::OpenInEditor { path } => {
                        view.open_path_in_system_editor(path, cx);
                    }
                    ScmContextAction::ToggleStage { path, staged } => {
                        view.toggle_stage_file(path, staged, cx);
                    }
                    ScmContextAction::ArmDiscard { path } => {
                        view.pending_discard = Some(path);
                        window.focus(&view.focus_handle, cx);
                        cx.notify();
                    }
                    ScmContextAction::CopyPath { path } => {
                        cx.write_to_clipboard(ClipboardItem::new_string(path));
                    }
                }
            },
            window,
            cx,
        );
    }

    fn run_git_op(
        &mut self,
        op: impl FnOnce(&Path) -> anyhow::Result<GitOpOutcome> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_busy() || !self.status_ready() {
            return;
        }
        // A refresh started before this operation must not replace its post-operation status.
        self.refresh_task = None;
        let root = self.repo_root.clone();
        let task = cx.spawn(async move |this, cx| {
            let op_root = root.clone();
            let (result, fresh_status) = cx
                .background_executor()
                .spawn(async move {
                    let result = op(&op_root);
                    let status = collect_scm_status(&op_root);
                    (result, status)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.worktree_states.0.get_mut(&root)
                    .expect("Git operation started for this root").op_task = None;
                let (committed, notice) = match result {
                    Ok(GitOpOutcome::Committed { submitted, notice_tone, notice }) => {
                        (Some(submitted), Some((notice_tone, notice)))
                    }
                    Ok(GitOpOutcome::Notice(tone, msg)) => (None, Some((tone, msg))),
                    Ok(GitOpOutcome::Silent) => (None, None),
                    Err(err) => (None, Some((NoticeTone::Danger, err.to_string()))),
                };

                if view.repo_root != root {
                    view.worktree_states.finish_inactive(&root, committed.as_ref(), notice);
                    return;
                }
                if let Some(submitted) = committed
                    && submitted.matches(view.commit_input.read(cx).value(), view.amend_mode)
                {
                    view.commit_input.update(cx, |input, cx| input.clear(cx));
                    view.amend_mode = false;
                }
                if notice.is_some() {
                    view.banner = notice;
                }
                view.apply_status(fresh_status, true, cx);
            });
        });
        self.worktree_states.0.entry(self.repo_root.clone()).or_default().op_task = Some(task);
        cx.notify();
    }

    fn fill_suggested_message(&mut self, cx: &mut Context<Self>) {
        if !self.status_ready() {
            return;
        }
        let msg = suggest_commit_message(&self.status);
        self.commit_input
            .update(cx, |input, cx| input.set_value(msg, cx));
        cx.notify();
    }

    fn primary_commit_label(&self) -> &'static str {
        if self.amend_mode {
            if self.status.staged.is_empty() {
                "Amend"
            } else {
                "Amend Staged"
            }
        } else if self.status.staged.is_empty() {
            "Stage & Commit"
        } else {
            "Commit"
        }
    }

    fn commit_changes(&mut self, also_push: bool, cx: &mut Context<Self>) {
        if !self.can_commit() {
            return;
        }
        let message = self.commit_input.read(cx).value();
        if message.trim().is_empty() {
            self.banner = Some((
                NoticeTone::Warning,
                "Enter a commit message first.".to_string(),
            ));
            cx.notify();
            return;
        }
        let submitted = CommitDraft {
            message: message.to_owned(),
            amend: self.amend_mode,
        };
        let auto_stage = self.status.staged.is_empty() && !submitted.amend;

        self.run_git_op(
            move |root| {
                if auto_stage {
                    git_stage_all(root)?;
                }
                git_commit(root, submitted.message.trim(), submitted.amend)?;
                let (notice_tone, notice) = if also_push {
                    match git_push(root) {
                        Ok(_) => (NoticeTone::Success, "Committed and pushed to remote.".to_string()),
                        Err(err) => (
                            NoticeTone::Warning,
                            format!("Committed locally, but push failed: {err}"),
                        ),
                    }
                } else if submitted.amend {
                    (NoticeTone::Success, "Amended previous commit.".to_string())
                } else {
                    (NoticeTone::Success, "Committed changes cleanly.".to_string())
                };
                Ok(GitOpOutcome::Committed { submitted, notice_tone, notice })
            },
            cx,
        );
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_menu.is_open() {
            return;
        }

        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if self.pending_discard.take().is_some() {
                cx.stop_propagation();
                cx.notify();
            } else if self.selected_path.take().is_some() {
                self.selected_section = None;
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }

        // Never hijack typing inside the commit message composer.
        if self.commit_input.read(cx).is_focused(window) {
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
                self.step_selection(1, cx);
                cx.stop_propagation();
            }
            "up" => {
                self.step_selection(-1, cx);
                cx.stop_propagation();
            }
            "space" => {
                if let Some(row) = self.selected_visible_row() {
                    self.toggle_stage_file(row.path, row.staged, cx);
                    cx.stop_propagation();
                }
            }
            "enter" => {
                if let Some(row) = self.selected_visible_row() {
                    cx.emit(ScmViewEvent::OpenFileDiff {
                        repo_root: self.repo_root.clone(),
                        file_path: row.path,
                        staged: row.staged,
                    });
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn is_section_collapsed(&self, section: ScmSection) -> bool {
        match section {
            ScmSection::Staged => self.staged_collapsed,
            ScmSection::Changes => self.changes_collapsed,
            ScmSection::Untracked => self.untracked_collapsed,
        }
    }

    fn render_section_header(
        &self,
        section: ScmSection,
        title: String,
        trailing: AnyElement,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let expanded = !self.is_section_collapsed(section);
        let hover_bg = bt.element_hover;

        div()
            .w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_x(px(6.0))
            .child(
                bt.collapsible_header(title, expanded)
                    .id(SharedString::from(format!(
                        "scm-sec-toggle-{pane_key}-{}",
                        section.id_prefix()
                    )))
                    .flex_auto()
                    .min_w_0()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(self.target_listener(cx, move |this, _, _, cx| {
                        match section {
                            ScmSection::Staged => this.staged_collapsed = !this.staged_collapsed,
                            ScmSection::Changes => this.changes_collapsed = !this.changes_collapsed,
                            ScmSection::Untracked => {
                                this.untracked_collapsed = !this.untracked_collapsed;
                                cx.emit(ScmViewEvent::UntrackedCollapsed(
                                    this.repo_root.clone(),
                                    this.untracked_collapsed,
                                ));
                            }
                        }
                        cx.notify();
                    })),
            )
            .child(div().ml_auto().flex_shrink_0().child(trailing))
            .into_any_element()
    }

    fn render_file_row(
        &self,
        section: ScmSection,
        entry: &ScmFileEntry,
        idx: usize,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let sec_id = section.id_prefix();
        let row_group: SharedString = format!("scm-row-grp-{pane_key}-{sec_id}-{idx}").into();
        let path_select = entry.path.clone();
        let path_action = entry.path.clone();
        let path_discard_arm = entry.path.clone();
        let path_discard_confirm = entry.path.clone();
        let entry_for_menu = entry.clone();
        let staged = entry.staged;
        let untracked = entry.untracked;
        let is_selected = self.is_row_selected(section, &entry.path);
        let is_confirming_discard =
            !staged && self.pending_discard.as_deref() == Some(entry.path.as_str());

        let file_name = std::path::Path::new(&entry.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&entry.path)
            .to_string();
        let dir_part = std::path::Path::new(&entry.path)
            .parent()
            .and_then(|p| p.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let status_color = scm_status_color(&entry.status_code, bt);
        let hover_bg = bt.element_hover;
        let selection_bg = bt.selection.opacity(0.32);
        let selection_border = bt.selection.opacity(0.75);
        let danger_hover_bg = bt.danger.opacity(0.14);

        let action_bg = if is_selected {
            bt.bg.blend(selection_bg)
        } else if is_confirming_discard {
            bt.bg.blend(bt.element_active)
        } else {
            bt.bg.blend(hover_bg)
        };

        let row = div()
            .id(SharedString::from(format!(
                "scm-row-{pane_key}-{sec_id}-{idx}"
            )))
            .relative()
            .group(row_group.clone())
            .w_full()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(BezelTheme::control_radius()))
            .border_1()
            .border_color(if is_selected {
                selection_border
            } else {
                gpui::transparent_black()
            })
            .when(is_selected, |el| el.bg(selection_bg))
            .when(!is_selected && is_confirming_discard, |el| {
                el.bg(bt.element_active)
            })
            .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(self.target_listener(cx, move |this, _, window, cx| {
                this.select_row(section, path_select.clone(), cx);
                window.focus(&this.focus_handle, cx);
                cx.emit(ScmViewEvent::OpenFileDiff {
                    repo_root: this.repo_root.clone(),
                    file_path: path_select.clone(),
                    staged,
                });
            }))
            .on_secondary_press(self.target_listener(cx, move |this, position, window, cx| {
                cx.stop_propagation();
                this.open_row_context_menu(section, &entry_for_menu, *position, window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex_none()
                            .size(px(18.0))
                            .rounded(px(4.0))
                            .bg(status_color.opacity(0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(ui_font_mono(bt))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status_color)
                            .child(entry.status_code.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_style(TextStyle::Callout)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(file_name),
                            )
                            .when_some(dir_part, |el, dir| {
                                el.child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_dim)
                                        .truncate()
                                        .child(dir),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .right(px(6.0))
                    .top_0()
                    .bottom_0()
                    .my_auto()
                    .h(px(24.0))
                    .px(px(2.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(action_bg)
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .when(!is_confirming_discard, |el| {
                        el.opacity(0.0).group_hover(row_group, |s| s.opacity(1.0))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "scm-stage-{pane_key}-{sec_id}-{idx}"
                            )))
                            .size(px(22.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    if staged { "Unstage file" } else { "Stage file" },
                                    window,
                                    cx,
                                )
                            })
                            .on_click(self.target_listener(cx, move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_stage_file(path_action.clone(), staged, cx);
                            }))
                            .child(
                                bicons::icon(if staged { glyph::Minus } else { glyph::Plus })
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .when(!staged, |el| {
                        let discard_icon = if untracked {
                            glyph::Trash
                        } else {
                            glyph::RotateCcw
                        };
                        let discard_tip = if untracked {
                            "Delete untracked file…"
                        } else {
                            "Discard changes…"
                        };
                        let discard_tint = if is_confirming_discard {
                            bt.danger
                        } else {
                            bt.text_muted
                        };
                        el.child(
                            div()
                                .id(SharedString::from(format!(
                                    "scm-discard-{pane_key}-{sec_id}-{idx}"
                                )))
                                .size(px(22.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(is_confirming_discard, |b| b.bg(danger_hover_bg))
                                .when(!is_confirming_discard, |b| {
                                    b.hover(move |s| s.bg(danger_hover_bg))
                                })
                                .tooltip(move |window, cx| Tooltip::text(discard_tip, window, cx))
                                .on_click(self.target_listener(cx, move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if this.pending_discard.as_deref()
                                        == Some(path_discard_arm.as_str())
                                    {
                                        this.pending_discard = None;
                                    } else {
                                        this.pending_discard = Some(path_discard_arm.clone());
                                        window.focus(&this.focus_handle, cx);
                                    }
                                    cx.notify();
                                }))
                                .child(bicons::icon(discard_icon).size(px(11.5)).text_color(discard_tint)),
                        )
                    }),
            );

        if !is_confirming_discard {
            return row.into_any_element();
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(row)
            .child(
                div()
                    .id(SharedString::from(format!(
                        "scm-discard-confirm-bar-{pane_key}-{sec_id}-{idx}"
                    )))
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(BezelTheme::surface_radius()))
                    .bg(bt.danger.opacity(0.08))
                    .border_1()
                    .border_color(bt.danger.opacity(0.32))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::TriangleAlert)
                                    .size(px(13.0))
                                    .text_color(bt.danger),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.danger_muted)
                                    .child(if untracked {
                                        "Delete untracked file?"
                                    } else {
                                        "Discard local changes?"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                bt.button("Cancel", ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "scm-cancel-discard-{pane_key}-{sec_id}-{idx}"
                                    )))
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(self.target_listener(cx, |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.pending_discard = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                bt.button("Discard", ButtonStyle::Destructive, None)
                                    .control_size(ControlSize::Small)
                                    .id(SharedString::from(format!(
                                        "scm-confirm-discard-{pane_key}-{sec_id}-{idx}"
                                    )))
                                    .when(self.is_busy(), |b| b.opacity(0.45).cursor_default())
                                    .on_click(self.target_listener(cx, move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.is_busy()
                                            || this.pending_discard.as_deref()
                                                != Some(path_discard_confirm.as_str())
                                        {
                                            return;
                                        }
                                        this.pending_discard = None;
                                        let target = path_discard_confirm.clone();
                                        this.run_git_op(
                                            move |root| {
                                                git_discard_file(root, &target, untracked)?;
                                                Ok(GitOpOutcome::Notice(
                                                    NoticeTone::Success,
                                                    format!("Discarded {target}"),
                                                ))
                                            },
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_banner(
        &self,
        tone: NoticeTone,
        msg: String,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let dismiss_btn = div()
            .id(("scm-dismiss-banner", pane_key))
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
            .on_click(self.target_listener(cx, |this, _, _, cx| {
                this.banner = None;
                cx.notify();
            }))
            .child(bicons::icon(glyph::X).size(px(12.0)).text_color(bt.text_muted));

        let strip = match tone {
            NoticeTone::Danger => bt.error_strip(msg).mt(px(0.0)).items_center().child(dismiss_btn),
            NoticeTone::Warning => bt
                .warning_strip(msg)
                .mt(px(0.0))
                .items_center()
                .child(dismiss_btn),
            NoticeTone::Success => div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(BezelTheme::surface_radius()))
                .border_1()
                .border_color(bt.success.opacity(0.25))
                .bg(bt.success.opacity(0.08))
                .text_style(TextStyle::Callout)
                .text_color(bt.success_muted)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::Check)
                        .size(px(14.0))
                        .text_color(bt.success),
                )
                .child(div().flex_1().min_w_0().child(msg))
                .child(dismiss_btn),
        };

        div()
            .w_full()
            .flex_shrink_0()
            .px(px(10.0))
            .pt(px(8.0))
            .child(strip)
            .into_any_element()
    }
}

impl Render for ScmView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;

        let target = worktree_label(&self.repo_root);
        let target_path = self.repo_root.display().to_string();
        let branch = self.status.branch.clone();
        let busy = self.is_busy();
        let git_disabled = busy || !self.status_ready();
        let show_sync_badge = self.status.ahead > 0 || self.status.behind > 0;
        let sync_label = format_ahead_behind(self.status.ahead, self.status.behind);

        let header_actions = bt
            .control_group()
            .items_center()
            .child(
                bt.icon_button(glyph::ArrowDown, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("scm-pull", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Pull (git pull --ff-only)", window, cx))
                    .when(git_disabled, |el| el.opacity(0.45).cursor_default())
                    .on_click(self.target_listener(cx, |this, _, _, cx| {
                        this.run_git_op(
                            |root| {
                                git_pull(root)?;
                                Ok(GitOpOutcome::Notice(
                                    NoticeTone::Success,
                                    "Pulled latest commits.".to_string(),
                                ))
                            },
                            cx,
                        );
                    })),
            )
            .child(
                bt.icon_button(glyph::ArrowUp, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("scm-push", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Push (git push)", window, cx))
                    .when(git_disabled, |el| el.opacity(0.45).cursor_default())
                    .on_click(self.target_listener(cx, |this, _, _, cx| {
                        this.run_git_op(
                            |root| {
                                git_push(root)?;
                                Ok(GitOpOutcome::Notice(
                                    NoticeTone::Success,
                                    "Pushed commits to remote.".to_string(),
                                ))
                            },
                            cx,
                        );
                    })),
            )
            .child(
                bt.icon_button(glyph::FileDiff, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("scm-diff-open", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Open Unified Diff", window, cx))
                    .on_click(self.target_listener(cx, |this, _, _, cx| {
                        cx.emit(ScmViewEvent::OpenDiff(this.repo_root.clone()));
                    })),
            )
            .child(
                bt.icon_button(glyph::RefreshCw, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("scm-refresh", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Refresh git status", window, cx))
                    .on_click(self.target_listener(cx, |this, _, _, cx| this.refresh_async(cx))),
            );

        let header = div()
            .h(px(44.0))
            .w_full()
            .px(px(10.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .flex_shrink_0()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::GitBranch)
                            .size(px(14.0))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .id(("scm-target", pane_key))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .tooltip(move |window, cx| Tooltip::text(target_path.clone(), window, cx))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child(target),
                            )
                            .when(!branch.is_empty(), |el| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .child(branch),
                                )
                            }),
                    )
                    .when(show_sync_badge, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(bt.accent.opacity(0.14))
                                .border_1()
                                .border_color(bt.accent.opacity(0.28))
                                .font_family(ui_font_mono(&bt))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.accent)
                                .child(sync_label),
                        )
                    })
                    .when(busy || self.status_loading, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .pl(px(2.0))
                                .child(loaders::mini_gradient_spinner(
                                    format!("scm-busy-{pane_key}"),
                                    2.0,
                                    Painter::of(cx),
                                    cx,
                                )),
                        )
                    }),
            )
            .child(div().flex_none().child(header_actions));

        let primary_label = self.primary_commit_label();
        let can_commit = self.can_commit();

        let (subject_len, subject_status) = classify_commit_subject(self.commit_input.read(cx).value());
        let subject_counter_color = match subject_status {
            CommitSubjectStatus::Empty | CommitSubjectStatus::Ideal => bt.text_muted,
            CommitSubjectStatus::Long => bt.warning,
            CommitSubjectStatus::TooLong => bt.danger,
        };

        let commit_box = div()
            .w_full()
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .bg(bt.surface)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(self.commit_input.clone())
                    .child(
                        div()
                            .absolute()
                            .right(px(5.0))
                            .bottom(px(5.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface.blend(bt.input_bg))
                            .child(
                                bt.icon_button(glyph::Sparkles, ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("scm-suggest", pane_key))
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::text(
                                            "Suggest conventional commit message",
                                            window,
                                            cx,
                                        )
                                    })
                                    .when(!self.status_ready(), |el| el.opacity(0.45).cursor_default())
                                    .on_click(self.target_listener(cx, |this, _, _, cx| {
                                        this.fill_suggested_message(cx);
                                    })),
                            ),
                    ),
            )
            // Compact metadata row: Amend checkbox + live subject counter + diff stats
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(("scm-amend-toggle", pane_key))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(3.0))
                            .py(px(2.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(self.target_listener(cx, |this, _, _, cx| {
                                this.amend_mode = !this.amend_mode;
                                cx.notify();
                            }))
                            .child(bt.checkbox(self.amend_mode))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(if self.amend_mode {
                                        bt.text
                                    } else {
                                        bt.text_muted
                                    })
                                    .child("Amend"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(
                                self.status.total_additions > 0 || self.status.total_deletions > 0,
                                |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .font_family(ui_font_mono(&bt))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(
                                                div()
                                                    .text_color(bt.diff_add)
                                                    .child(format!(
                                                        "+{}",
                                                        self.status.total_additions
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_color(bt.diff_del)
                                                    .child(format!(
                                                        "-{}",
                                                        self.status.total_deletions
                                                    )),
                                            ),
                                    )
                                },
                            )
                            .child(
                                div()
                                    .font_family(ui_font_mono(&bt))
                                    .text_size(px(10.5))
                                    .font_weight(if subject_len > 50 {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(subject_counter_color)
                                    .child(format!("{subject_len}/50")),
                            ),
                    ),
            )
            // Primary Commit + Secondary Commit & Push row (wraps cleanly in narrow panes)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bt.button(primary_label, ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("scm-commit-btn", pane_key))
                            .flex_1()
                            .min_w(px(96.0))
                            .justify_center()
                            .gap(px(5.0))
                            .when(!can_commit, |b| b.opacity(0.45).cursor_default())
                            .on_click(self.target_listener(cx, |this, _, _, cx| {
                                this.commit_changes(false, cx);
                            })),
                    )
                    .child(
                        bt.button("Commit & Push", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("scm-commit-push-btn", pane_key))
                            .flex_none()
                            .justify_center()
                            .when(!can_commit, |b| b.opacity(0.45).cursor_default())
                            .on_click(self.target_listener(cx, |this, _, _, cx| {
                                this.commit_changes(true, cx);
                            })),
                    ),
            );

        let unstaged_paths: Vec<String> = self
            .status
            .unstaged
            .iter()
            .map(|e| e.path.clone())
            .collect();
        let untracked_paths: Vec<String> = self
            .status
            .untracked
            .iter()
            .map(|e| e.path.clone())
            .collect();

        let lists_inner = div()
            .id(("scm-scroll", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .when(self.status.total_changed_files() == 0, |el| {
                let (icon, title, description) = if self.status_loading {
                    (glyph::RefreshCw, "Loading Git status", "Checking the selected worktree.")
                } else if self.status_ready() {
                    (glyph::Check, "Working tree clean", "All changes are committed.")
                } else {
                    (glyph::TriangleAlert, "Git status unavailable", "Refresh status or select another worktree.")
                };
                el.child(bt.empty_state(icon, title, description))
            })
            .when(!self.status.staged.is_empty(), |el| {
                let staged_header = self.render_section_header(
                    ScmSection::Staged,
                    format!("Staged ({})", self.status.staged.len()),
                    bt.button("Unstage All", ButtonStyle::Ghost, None)
                        .control_size(ControlSize::Small)
                        .id(("scm-unstage-all", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .when(busy, |b| b.opacity(0.45).cursor_default())
                        .on_click(self.target_listener(cx, |this, _, _, cx| {
                            cx.stop_propagation();
                            this.run_git_op(
                                |root| {
                                    git_unstage_all(root)?;
                                    Ok(GitOpOutcome::Silent)
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                    &bt,
                    cx,
                );
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(staged_header)
                        .when(!self.staged_collapsed, |el| {
                            el.children(self.status.staged.iter().enumerate().map(|(i, e)| {
                                self.render_file_row(ScmSection::Staged, e, i, &bt, cx)
                            }))
                        }),
                )
            })
            .when(!self.status.unstaged.is_empty(), |el| {
                let paths = unstaged_paths.clone();
                let changes_header = self.render_section_header(
                    ScmSection::Changes,
                    format!("Changes ({})", self.status.unstaged.len()),
                    bt.button("Stage All", ButtonStyle::Ghost, None)
                        .control_size(ControlSize::Small)
                        .id(("scm-stage-changes", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .when(busy, |b| b.opacity(0.45).cursor_default())
                        .on_click(self.target_listener(cx, move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.is_busy() {
                                return;
                            }
                            let targets = paths.clone();
                            this.run_git_op(
                                move |root| {
                                    for p in &targets {
                                        git_stage_file(root, p)?;
                                    }
                                    Ok(GitOpOutcome::Silent)
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                    &bt,
                    cx,
                );
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(changes_header)
                        .when(!self.changes_collapsed, |el| {
                            el.children(self.status.unstaged.iter().enumerate().map(|(i, e)| {
                                self.render_file_row(ScmSection::Changes, e, i, &bt, cx)
                            }))
                        }),
                )
            })
            .when(!self.status.untracked.is_empty(), |el| {
                let paths = untracked_paths.clone();
                let untracked_header = self.render_section_header(
                    ScmSection::Untracked,
                    format!("Untracked ({})", self.status.untracked.len()),
                    bt.button("Stage All", ButtonStyle::Ghost, None)
                        .control_size(ControlSize::Small)
                        .id(("scm-stage-untracked", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .when(busy, |b| b.opacity(0.45).cursor_default())
                        .on_click(self.target_listener(cx, move |this, _, _, cx| {
                            cx.stop_propagation();
                            if this.is_busy() {
                                return;
                            }
                            let targets = paths.clone();
                            this.run_git_op(
                                move |root| {
                                    for p in &targets {
                                        git_stage_file(root, p)?;
                                    }
                                    Ok(GitOpOutcome::Silent)
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                    &bt,
                    cx,
                );
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(untracked_header)
                        .when(!self.untracked_collapsed, |el| {
                            el.children(self.status.untracked.iter().enumerate().map(|(i, e)| {
                                self.render_file_row(ScmSection::Untracked, e, i, &bt, cx)
                            }))
                        }),
                )
            });

        let context_menu_el = self.context_menu.render(
            format!("scm-context-menu-{pane_key}"),
            |view| &mut view.context_menu,
            window,
            cx,
        );

        let worktrees = self.worktrees.clone();
        div()
            .on_children_prepainted(move |bounds, _, cx| {
                // Measure both flex siblings so resizing the selector doesn't feed back
                // into the available height, even in vertically split panes.
                if let [selector, status] = bounds.as_slice() {
                    let height = f32::from(selector.size.height + status.size.height);
                    WorktreeView::observe_pane_height(&worktrees, height, cx);
                }
            })
            .id(("scm-view", pane_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(ui_font_sans(&bt))
            .child(div().w_full().flex_shrink_0().child(self.worktrees.clone()))
            .child(
                div()
                    .id(("scm-status", self.target_generation))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .track_focus(&self.focus_handle)
                    .on_key_down(self.target_listener(cx, Self::handle_key_down))
                    .on_mouse_down(
                        MouseButton::Left,
                        self.target_listener(cx, move |this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            cx.emit(ScmViewEvent::Focused(pane_id));
                        }),
                    )
                    .child(header)
                    .child(commit_box)
                    .when_some(self.banner.clone(), |el, (tone, msg)| {
                        el.child(self.render_banner(tone, msg, pane_key, &bt, cx))
                    })
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("scm-scroll-vp-{pane_key}")),
                            lists_inner,
                            Axis::Vertical,
                        )
                        .fill()
                        .track_scroll(&self.scroll_handle),
                    )
                    .children(context_menu_el),
            )
    }
}

fn worktree_label(root: &Path) -> String {
    let Some(name) = root.file_name() else {
        return root.display().to_string();
    };
    let Some(parent) = root.parent().and_then(Path::file_name) else {
        return name.to_string_lossy().into_owned();
    };
    format!("{}/{}", parent.to_string_lossy(), name.to_string_lossy())
}

fn scm_status_color(code: &str, bt: &BezelTheme) -> Hsla {
    match code {
        "A" | "U" | "?" => bt.diff_add,
        "D" => bt.diff_del,
        "R" => bt.accent,
        _ => bt.warning,
    }
}

fn format_ahead_behind(ahead: usize, behind: usize) -> String {
    match (ahead > 0, behind > 0) {
        (true, true) => format!("↑{ahead} ↓{behind}"),
        (true, false) => format!("↑{ahead}"),
        (false, true) => format!("↓{behind}"),
        (false, false) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untracked_disclosure_is_scoped_to_the_inspected_root() {
        let settings = term_core::AppSettings {
            scm_collapse_untracked: true,
            scm_untracked_by_root: [(PathBuf::from("/repo"), false)].into(),
            ..Default::default()
        };
        assert!(!untracked_collapsed_for(Path::new("/repo"), &settings));
        assert!(untracked_collapsed_for(Path::new("/other"), &settings));
    }

    #[test]
    fn commit_subject_length_classification_follows_git_conventions() {
        assert_eq!(classify_commit_subject(""), (0, CommitSubjectStatus::Empty));
        assert_eq!(
            classify_commit_subject("feat: add bezel scm"),
            (19, CommitSubjectStatus::Ideal)
        );
        let exact_50 = "a".repeat(50);
        assert_eq!(
            classify_commit_subject(&exact_50),
            (50, CommitSubjectStatus::Ideal)
        );
        let len_51 = "a".repeat(51);
        assert_eq!(
            classify_commit_subject(&len_51),
            (51, CommitSubjectStatus::Long)
        );
        let exact_72 = "a".repeat(72);
        assert_eq!(
            classify_commit_subject(&exact_72),
            (72, CommitSubjectStatus::Long)
        );
        let len_73 = "a".repeat(73);
        assert_eq!(
            classify_commit_subject(&len_73),
            (73, CommitSubjectStatus::TooLong)
        );
        // Only the first line counts toward subject length; body lines do not inflate it.
        assert_eq!(
            classify_commit_subject("fix: café ☕\n\nThis body line is intentionally much longer than seventy two characters."),
            (11, CommitSubjectStatus::Ideal)
        );
    }

    #[test]
    fn ahead_behind_formatter_omits_zeroes() {
        assert_eq!(format_ahead_behind(0, 0), "");
        assert_eq!(format_ahead_behind(2, 0), "↑2");
        assert_eq!(format_ahead_behind(0, 3), "↓3");
        assert_eq!(format_ahead_behind(4, 1), "↑4 ↓1");
    }

    #[test]
    fn completing_a_commit_while_away_clears_only_its_submitted_draft() {
        let a = PathBuf::from("/project/worktrees/a");
        let b = PathBuf::from("/project/worktrees/b");
        let mut states = WorktreeStates::default();
        states.park_draft(a.clone(), CommitDraft { message: "first commit".into(), amend: true });
        states.park_draft(b.clone(), CommitDraft { message: "unrelated draft".into(), amend: false });

        let submitted = CommitDraft { message: "first commit".into(), amend: true };
        states.finish_inactive(&a, Some(&submitted), Some((NoticeTone::Success, "Committed.".into())));

        let (draft, notice) = states.resume(&b);
        assert!(draft.matches("unrelated draft", false));
        assert_eq!(notice, None);
        let (draft, notice) = states.resume(&a);
        assert!(draft.matches("", false));
        assert_eq!(notice, Some((NoticeTone::Success, "Committed.".into())));
    }

    #[test]
    fn switching_away_during_commit_keeps_newer_edits_and_reports_failure() {
        let root = PathBuf::from("/project/worktrees/a");
        let mut states = WorktreeStates::default();
        let submitted = CommitDraft { message: "submitted".into(), amend: false };
        states.park_draft(root.clone(), CommitDraft { message: "new draft".into(), amend: true });
        states.finish_inactive(&root, Some(&submitted), None);
        states.finish_inactive(&root, None, Some((NoticeTone::Danger, "Commit failed.".into())));

        let (draft, notice) = states.resume(&root);
        assert!(draft.matches("new draft", true));
        assert_eq!(notice, Some((NoticeTone::Danger, "Commit failed.".into())));
    }

    #[test]
    fn header_labels_distinguish_worktrees_with_the_same_directory_name() {
        assert_eq!(worktree_label(Path::new("/project/testing/topic")), "testing/topic");
        assert_eq!(worktree_label(Path::new("/project/release/topic")), "release/topic");
        assert_eq!(worktree_label(Path::new("/")), "/");
    }
}
