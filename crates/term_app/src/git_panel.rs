use crate::file_preview_pane::language_icon_and_color;
use crate::theme::{AppThemeState, ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, CursorStyle, Entity, EventEmitter, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use term_core::{
    AgentKind, AppSettings, GitBranchInfo, GitChangeEntry, GitChangeGroup, GitCommitSummary,
    GitDiffScope, GitFileStatus, GitRepoSnapshot, GitStashEntry, GitWorktreeInfo,
    SessionCheckpointStore, build_ai_commit_prompt, git_add_worktree, git_checkout_branch,
    git_commit, git_create_branch, git_delete_branch, git_discard_path, git_fetch,
    git_list_branches, git_list_commits, git_list_stashes, git_list_worktrees, git_prune_worktrees,
    git_pull, git_push, git_remove_worktree, git_repo_root, git_stage_all, git_stage_paths,
    git_stash_pop, git_stash_push, git_unstage_all, git_unstage_paths, global_git_service,
    resolve_agent_binary, resolve_omp_binary,
};

const POLL_INTERVAL: Duration = Duration::from_secs(8);
const COMMIT_LIST_LIMIT: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitPanelTab {
    #[default]
    Changes,
    History,
    Branches,
    Worktrees,
    Stashes,
}

impl GitPanelTab {
    fn label(self) -> &'static str {
        match self {
            Self::Changes => "Changes",
            Self::History => "History",
            Self::Branches => "Branches",
            Self::Worktrees => "Worktrees",
            Self::Stashes => "Stashes",
        }
    }
}

#[derive(Debug, Clone)]
pub enum GitPanelEvent {
    OpenFileDiff {
        repo_root: PathBuf,
        path: String,
        staged: bool,
    },
    OpenWorkingDiff {
        repo_root: PathBuf,
        scope: GitDiffScope,
    },
    OpenCommitDiff {
        repo_root: PathBuf,
        sha: String,
    },
    OpenFile {
        path: PathBuf,
    },
    OpenAgentInWorktree {
        worktree_path: PathBuf,
        branch: Option<String>,
    },
    OpenTerminalInWorktree {
        worktree_path: PathBuf,
    },
    RepoMutated {
        repo_root: PathBuf,
    },
}

struct RefreshPayload {
    repo_root: Option<PathBuf>,
    snapshot: Option<GitRepoSnapshot>,
    commits: Option<Vec<GitCommitSummary>>,
    branches: Option<Vec<GitBranchInfo>>,
    worktrees: Option<Vec<GitWorktreeInfo>>,
    stashes: Option<Vec<GitStashEntry>>,
}

pub struct GitPanelView {
    cwd: PathBuf,
    repo_root: Option<PathBuf>,
    settings: Arc<AppSettings>,
    active_tab: GitPanelTab,
    visible: bool,
    window_active: bool,
    snapshot: Option<GitRepoSnapshot>,
    commits: Vec<GitCommitSummary>,
    branches: Vec<GitBranchInfo>,
    worktrees: Vec<GitWorktreeInfo>,
    stashes: Vec<GitStashEntry>,
    amend: bool,
    collapsed_groups: [bool; 4],
    pending_discard: Option<(String, bool)>,
    busy: bool,
    ai_generating: bool,
    status_banner: Option<(String, bool)>,
    refresh_rev: u64,
    commit_msg_input: Entity<TextareaState>,
    filter_input: Entity<InputState>,
    history_search_input: Entity<InputState>,
    new_branch_input: Entity<InputState>,
    new_worktree_branch_input: Entity<InputState>,
    stash_msg_input: Entity<InputState>,
    _refresh_task: Option<Task<()>>,
    _poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<GitPanelEvent> for GitPanelView {}

impl GitPanelView {
    pub fn new(
        cwd: PathBuf,
        settings: Arc<AppSettings>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let commit_msg_input = cx.new(|cx| {
            let mut st = TextareaState::new(window, cx)
                .placeholder("Commit message…")
                .soft_wrap(true);
            st.set_auto_grow(2, 4, cx);
            st
        });
        let filter_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter changed files…"));
        let history_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search commits…"));
        let new_branch_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("New branch name…"));
        let new_worktree_branch_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Worktree branch name…"));
        let stash_msg_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional stash message…"));

        let mut subs = Vec::new();
        subs.push(cx.subscribe(&commit_msg_input, |_this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&filter_input, |_this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&history_search_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. })
                && this.active_tab == GitPanelTab::History
            {
                this.refresh(cx);
            }
        }));
        subs.push(cx.subscribe_in(
            &new_branch_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.create_branch(window, cx);
                } else if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &new_worktree_branch_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.create_worktree_and_launch_agent(window, cx);
                } else if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &stash_msg_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.push_stash(window, cx);
                } else if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));

        let view = Self {
            cwd,
            repo_root: None,
            settings,
            active_tab: GitPanelTab::Changes,
            visible: false,
            window_active: true,
            snapshot: None,
            commits: Vec::new(),
            branches: Vec::new(),
            worktrees: Vec::new(),
            stashes: Vec::new(),
            amend: false,
            collapsed_groups: [false; 4],
            pending_discard: None,
            busy: false,
            ai_generating: false,
            status_banner: None,
            refresh_rev: 0,
            commit_msg_input,
            filter_input,
            history_search_input,
            new_branch_input,
            new_worktree_branch_input,
            stash_msg_input,
            _refresh_task: None,
            _poll_task: None,
            _subscriptions: subs,
        };
        view
    }

    pub fn set_root_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.cwd == dir {
            return;
        }
        self.cwd = dir;
        self.pending_discard = None;
        self.status_banner = None;
        if self.visible && self.window_active {
            self.refresh(cx);
        } else {
            // Cancel any in-flight refresh and clear stale previous-repo counts/snapshot.
            self.refresh_rev = self.refresh_rev.wrapping_add(1);
            self._refresh_task = None;
            self.repo_root = None;
            self.snapshot = None;
            self.commits.clear();
            self.branches.clear();
            self.worktrees.clear();
            self.stashes.clear();
            cx.notify();
        }
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.window_active == active {
            return;
        }
        self.window_active = active;
        if active && self.visible {
            self.refresh(cx);
            self.ensure_poll_task(cx);
        } else if !active {
            self._poll_task = None;
        }
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let was_visible = self.visible;
        self.visible = visible;
        if visible {
            if !was_visible {
                self.refresh(cx);
            }
            self.ensure_poll_task(cx);
        } else {
            self._poll_task = None;
        }
    }

    fn ensure_poll_task(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !self.window_active {
            self._poll_task = None;
            return;
        }
        if self._poll_task.is_some() {
            return;
        }
        self._poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let keep_polling = this
                    .update(cx, |view, cx| {
                        if !view.visible || !view.window_active {
                            view._poll_task = None;
                            return false;
                        }
                        if !view.busy && !global_git_service().should_skip_poll(&view.cwd) {
                            view.refresh_with_force(false, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        }));
    }

    pub fn update_settings(&mut self, settings: Arc<AppSettings>, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_with_force(true, cx);
    }

    fn refresh_with_force(&mut self, force: bool, cx: &mut Context<Self>) {
        self.refresh_rev = self.refresh_rev.wrapping_add(1);
        let rev = self.refresh_rev;
        let cwd = self.cwd.clone();
        let active_tab = self.active_tab;
        let history_query = self
            .history_search_input
            .read(cx)
            .value()
            .trim()
            .to_string();

        let bg = cx.background_executor().clone();
        self._refresh_task = Some(cx.spawn(async move |this, cx| {
            let payload = bg
                .spawn(async move {
                    let root = git_repo_root(&cwd);
                    let Some(repo_root) = root else {
                        return RefreshPayload {
                            repo_root: None,
                            snapshot: None,
                            commits: None,
                            branches: None,
                            worktrees: None,
                            stashes: None,
                        };
                    };

                    let svc = global_git_service();
                    let _ = svc.watch_repo(&repo_root);
                    if force {
                        svc.invalidate(&repo_root);
                    }
                    let snapshot = svc
                        .get_or_refresh_snapshot(&repo_root, force)
                        .ok()
                        .map(|s| s.snapshot);
                    let commits = if active_tab == GitPanelTab::History {
                        let q = (!history_query.is_empty()).then_some(history_query.as_str());
                        git_list_commits(&repo_root, COMMIT_LIST_LIMIT, q).ok()
                    } else {
                        None
                    };
                    let branches = if active_tab == GitPanelTab::Branches {
                        git_list_branches(&repo_root).ok()
                    } else {
                        None
                    };
                    let worktrees = if active_tab == GitPanelTab::Worktrees {
                        git_list_worktrees(&repo_root).ok()
                    } else {
                        None
                    };
                    let stashes = if active_tab == GitPanelTab::Stashes {
                        git_list_stashes(&repo_root).ok()
                    } else {
                        None
                    };

                    RefreshPayload {
                        repo_root: Some(repo_root),
                        snapshot,
                        commits,
                        branches,
                        worktrees,
                        stashes,
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.refresh_rev != rev {
                    return;
                }
                let root_changed = view.repo_root != payload.repo_root;
                let mut changed = root_changed || view.snapshot != payload.snapshot;
                view.repo_root = payload.repo_root;
                view.snapshot = payload.snapshot;
                if root_changed {
                    view.commits.clear();
                    view.branches.clear();
                    view.worktrees.clear();
                    view.stashes.clear();
                    view.pending_discard = None;
                }
                if let Some(commits) = payload.commits
                    && view.commits != commits
                {
                    view.commits = commits;
                    changed = true;
                }
                if let Some(branches) = payload.branches
                    && view.branches != branches
                {
                    view.branches = branches;
                    changed = true;
                }
                if let Some(worktrees) = payload.worktrees
                    && view.worktrees != worktrees
                {
                    view.worktrees = worktrees;
                    changed = true;
                }
                if let Some(stashes) = payload.stashes
                    && view.stashes != stashes
                {
                    view.stashes = stashes;
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    pub fn dirty_count(&self) -> usize {
        self.snapshot.as_ref().map_or(0, |s| s.changes.len())
    }

    #[allow(dead_code)]
    pub fn current_branch(&self) -> Option<&str> {
        self.snapshot.as_ref().and_then(|s| s.branch.as_deref())
    }

    #[allow(dead_code)]
    pub fn repo_root(&self) -> Option<&PathBuf> {
        self.repo_root.as_ref()
    }

    fn group_idx(group: GitChangeGroup) -> usize {
        match group {
            GitChangeGroup::Conflicted => 0,
            GitChangeGroup::Staged => 1,
            GitChangeGroup::Unstaged => 2,
            GitChangeGroup::Untracked => 3,
        }
    }

    fn is_group_collapsed(&self, group: GitChangeGroup) -> bool {
        self.collapsed_groups[Self::group_idx(group)]
    }

    fn toggle_group(&mut self, group: GitChangeGroup, cx: &mut Context<Self>) {
        let idx = Self::group_idx(group);
        self.collapsed_groups[idx] = !self.collapsed_groups[idx];
        cx.notify();
    }

    fn select_tab(&mut self, tab: GitPanelTab, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        self.pending_discard = None;
        self.refresh(cx);
        cx.notify();
    }

    fn set_banner(&mut self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.status_banner = Some((message.into(), is_error));
        cx.notify();
    }

    fn run_repo_action<F>(
        &mut self,
        success_label: &'static str,
        emit_mutated: bool,
        op: F,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(PathBuf) -> Result<Option<String>, String> + Send + 'static,
    {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        let root_for_op = root.clone();
        cx.spawn(async move |this, cx| {
            let res = bg.spawn(async move { op(root_for_op) }).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match res {
                    Ok(detail) => {
                        let msg = detail
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| success_label.to_string());
                        if !msg.is_empty() {
                            view.status_banner = Some((msg, false));
                        }
                        if emit_mutated {
                            cx.emit(GitPanelEvent::RepoMutated {
                                repo_root: root.clone(),
                            });
                        }
                        view.refresh(cx);
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stage_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.pending_discard = None;
        self.run_repo_action(
            "",
            true,
            move |root| {
                git_stage_paths(&root, &paths)?;
                Ok(None)
            },
            cx,
        );
    }

    fn unstage_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.pending_discard = None;
        self.run_repo_action(
            "",
            true,
            move |root| {
                git_unstage_paths(&root, &paths)?;
                Ok(None)
            },
            cx,
        );
    }

    fn stage_all(&mut self, cx: &mut Context<Self>) {
        self.pending_discard = None;
        self.run_repo_action(
            "Staged all changes",
            true,
            |root| {
                git_stage_all(&root)?;
                Ok(None)
            },
            cx,
        );
    }

    fn unstage_all(&mut self, cx: &mut Context<Self>) {
        self.pending_discard = None;
        self.run_repo_action(
            "Unstaged all changes",
            true,
            |root| {
                git_unstage_all(&root)?;
                Ok(None)
            },
            cx,
        );
    }

    fn confirm_discard(&mut self, path: String, is_untracked: bool, cx: &mut Context<Self>) {
        self.pending_discard = None;
        let display_name = path.clone();
        self.run_repo_action(
            "Discarded changes",
            true,
            move |root| {
                let full_path = root.join(&path);
                if let Ok(content) = fs::read_to_string(&full_path) {
                    let mut store =
                        SessionCheckpointStore::load_or_new("git-discard-backups", root.clone());
                    store.record_discard_backup(
                        &format!("Git discard {path}"),
                        PathBuf::from(&path),
                        Some(content),
                    );
                    let _ = store.save();
                }
                git_discard_path(&root, &path, is_untracked)?;
                Ok(Some(format!("Discarded {display_name}")))
            },
            cx,
        );
    }

    fn submit_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let message = self.commit_msg_input.read(cx).value().trim().to_string();
        if message.is_empty() {
            self.set_banner("Enter a commit message first.", true, cx);
            return;
        }
        let amend = self.amend;
        if !amend {
            let has_staged = self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.changes.iter().any(|c| c.group == GitChangeGroup::Staged));
            if !has_staged {
                self.set_banner("Stage at least one file before committing.", true, cx);
                return;
            }
        }

        self.busy = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        let root_for_op = root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bg
                .spawn(async move { git_commit(&root_for_op, &message, amend) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match res {
                    Ok(sha) => {
                        view.commit_msg_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                        view.amend = false;
                        let verb = if amend { "Amended" } else { "Committed" };
                        let label = if sha.is_empty() {
                            format!("{verb} changes")
                        } else {
                            format!("{verb} {sha}")
                        };
                        view.status_banner = Some((label, false));
                        cx.emit(GitPanelEvent::RepoMutated {
                            repo_root: root.clone(),
                        });
                        view.refresh(cx);
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn generate_ai_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.ai_generating {
            return;
        }

        let staged_entries: Vec<GitChangeEntry> = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.changes
                    .iter()
                    .filter(|c| c.group == GitChangeGroup::Staged)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        if staged_entries.is_empty() {
            self.set_banner(
                "Stage changes first to generate a commit message.",
                true,
                cx,
            );
            return;
        }

        let emu_override = self.settings.agent_emu_binary.clone();
        let omp_override = self.settings.agent_omp_binary.clone();
        self.ai_generating = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = bg
                .spawn(async move {
                    let prompt = build_ai_commit_prompt(&root)?;
                    if let Some(emu_bin) =
                        resolve_agent_binary(AgentKind::Emu, emu_override.as_deref())
                        && let Ok(output) = Command::new(&emu_bin)
                            .args(["ask", "--role", "smol", "--no-tools", "--no-session", &prompt])
                            .current_dir(&root)
                            .output()
                        && output.status.success()
                    {
                        let raw = String::from_utf8_lossy(&output.stdout);
                        if let Some(cleaned) = clean_generated_commit_subject(&raw) {
                            return Ok((cleaned, false));
                        }
                    }
                    if let Some(omp_bin) = resolve_omp_binary(omp_override.as_deref())
                        && let Ok(output) = Command::new(&omp_bin)
                            .args(["--print", "--no-session", &prompt])
                            .current_dir(&root)
                            .output()
                        && output.status.success()
                    {
                        let raw = String::from_utf8_lossy(&output.stdout);
                        if let Some(cleaned) = clean_generated_commit_subject(&raw) {
                            return Ok((cleaned, false));
                        }
                    }
                    let fallback = deterministic_commit_subject(&staged_entries);
                    Ok::<(String, bool), String>((fallback, true))
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                view.ai_generating = false;
                match outcome {
                    Ok((subject, used_fallback)) => {
                        view.commit_msg_input
                            .update(cx, |st, cx| st.set_value(subject, window, cx));
                        let msg = if used_fallback {
                            "Drafted commit message from staged files"
                        } else {
                            "Generated commit message with AI"
                        };
                        view.status_banner = Some((msg.to_string(), false));
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let branch = self.new_branch_input.read(cx).value().trim().to_string();
        if branch.is_empty() {
            return;
        }
        self.busy = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        let root_for_op = root.clone();
        let branch_for_op = branch.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bg
                .spawn(async move { git_create_branch(&root_for_op, &branch_for_op, None) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match res {
                    Ok(()) => {
                        view.new_branch_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                        view.status_banner =
                            Some((format!("Switched to new branch {branch}"), false));
                        cx.emit(GitPanelEvent::RepoMutated {
                            repo_root: root.clone(),
                        });
                        view.refresh(cx);
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn checkout_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let display = branch.clone();
        self.run_repo_action(
            "Switched branch",
            true,
            move |root| {
                git_checkout_branch(&root, &branch)?;
                Ok(Some(format!("Checked out {display}")))
            },
            cx,
        );
    }

    fn delete_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let display = branch.clone();
        self.run_repo_action(
            "Deleted branch",
            true,
            move |root| {
                git_delete_branch(&root, &branch, false)?;
                Ok(Some(format!("Deleted branch {display}")))
            },
            cx,
        );
    }

    fn create_worktree_and_launch_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let branch = self
            .new_worktree_branch_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if branch.is_empty() {
            self.set_banner("Enter a branch name for the new worktree.", true, cx);
            return;
        }

        let target_dir = match compute_worktree_target_dir(&root, &branch) {
            Ok(p) => p,
            Err(err) => {
                self.set_banner(err, true, cx);
                return;
            }
        };

        self.busy = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        let root_for_op = root.clone();
        let branch_for_op = branch.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bg
                .spawn(async move {
                    if let Some(parent) = target_dir.parent() {
                        fs::create_dir_all(parent).map_err(|e| {
                            format!(
                                "Failed to create worktrees folder {}: {e}",
                                parent.display()
                            )
                        })?;
                    }
                    git_add_worktree(&root_for_op, &target_dir, Some(&branch_for_op), None)
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match res {
                    Ok(worktree_path) => {
                        view.new_worktree_branch_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                        view.status_banner =
                            Some((format!("Created worktree for {branch}"), false));
                        cx.emit(GitPanelEvent::RepoMutated {
                            repo_root: root.clone(),
                        });
                        cx.emit(GitPanelEvent::OpenAgentInWorktree {
                            worktree_path,
                            branch: Some(branch),
                        });
                        view.refresh(cx);
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_worktree(&mut self, worktree_path: PathBuf, cx: &mut Context<Self>) {
        let display = worktree_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("worktree")
            .to_string();
        self.run_repo_action(
            "Removed worktree",
            true,
            move |root| {
                git_remove_worktree(&root, &worktree_path, false)?;
                Ok(Some(format!("Removed worktree {display}")))
            },
            cx,
        );
    }

    fn prune_worktrees(&mut self, cx: &mut Context<Self>) {
        self.run_repo_action(
            "Pruned stale worktrees",
            true,
            |root| {
                git_prune_worktrees(&root)?;
                Ok(None)
            },
            cx,
        );
    }

    fn push_stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        let message = self.stash_msg_input.read(cx).value().trim().to_string();
        self.busy = true;
        self.status_banner = None;
        cx.notify();

        let bg = cx.background_executor().clone();
        let root_for_op = root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = bg
                .spawn(async move {
                    let msg = (!message.is_empty()).then_some(message.as_str());
                    git_stash_push(&root_for_op, msg)
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                match res {
                    Ok(out) => {
                        view.stash_msg_input
                            .update(cx, |st, cx| st.set_value("", window, cx));
                        let summary = out
                            .lines()
                            .next()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Saved changes to stash")
                            .to_string();
                        view.status_banner = Some((summary, false));
                        cx.emit(GitPanelEvent::RepoMutated {
                            repo_root: root.clone(),
                        });
                        view.refresh(cx);
                    }
                    Err(err) => {
                        view.status_banner = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pop_stash(&mut self, index: usize, cx: &mut Context<Self>) {
        self.run_repo_action(
            "Applied and popped stash",
            true,
            move |root| {
                git_stash_pop(&root, index)?;
                Ok(Some(format!("Popped stash@{{{index}}}")))
            },
            cx,
        );
    }

    fn render_repo_header(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let branch_label = self
            .snapshot
            .as_ref()
            .and_then(|s| s.branch.as_deref())
            .unwrap_or("detached HEAD")
            .to_string();
        let ahead = self.snapshot.as_ref().map_or(0, |s| s.ahead);
        let behind = self.snapshot.as_ref().map_or(0, |s| s.behind);
        let is_merging = self.snapshot.as_ref().is_some_and(|s| s.is_merging);
        let is_rebasing = self.snapshot.as_ref().is_some_and(|s| s.is_rebasing);
        let repo_root = self.repo_root.clone();
        let hover_bg = tokens.hover_bg;

        div()
            .w_full()
            .h(px(28.0))
            .px(px(10.0))
            .flex_none()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .min_w_0()
                            .px(px(7.0))
                            .py(px(2.5))
                            .rounded_full()
                            .bg(tokens.accent.opacity(if tokens.is_dark { 0.14 } else { 0.11 }))
                            .border_1()
                            .border_color(tokens.accent.opacity(0.28))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(
                                Icon::new(IconName::GitBranch)
                                    .size(px(11.0))
                                    .flex_none()
                                    .text_color(tokens.accent),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .child(branch_label),
                            )
                            .when(ahead > 0, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.5))
                                        .text_color(tokens.success)
                                        .child(format!("↑{ahead}")),
                                )
                            })
                            .when(behind > 0, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.5))
                                        .text_color(tokens.warning)
                                        .child(format!("↓{behind}")),
                                )
                            }),
                    )
                    .when(is_merging || is_rebasing, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(5.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(tokens.danger.opacity(0.18))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.danger)
                                .child(if is_merging { "MERGING" } else { "REBASING" }),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(header_icon_btn(
                        "git-hdr-fetch",
                        IconName::CloudDownload,
                        "Fetch all (--prune)",
                        self.busy,
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(|this, _, _, cx| {
                            this.run_repo_action(
                                "Fetched remote updates",
                                false,
                                |root| {
                                    git_fetch(&root)?;
                                    Ok(None)
                                },
                                cx,
                            );
                        }),
                    ))
                    .child(header_icon_btn(
                        "git-hdr-pull",
                        IconName::Download,
                        "Pull",
                        self.busy,
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(|this, _, _, cx| {
                            this.run_repo_action(
                                "Pulled latest changes",
                                true,
                                |root| {
                                    let out = git_pull(&root)?;
                                    let first = out.lines().next().map(str::trim).unwrap_or("");
                                    Ok(Some(if first.is_empty() {
                                        "Pulled latest changes".to_string()
                                    } else {
                                        first.to_string()
                                    }))
                                },
                                cx,
                            );
                        }),
                    ))
                    .child(header_icon_btn(
                        "git-hdr-push",
                        IconName::Upload,
                        "Push",
                        self.busy,
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(|this, _, _, cx| {
                            this.run_repo_action(
                                "Pushed commits",
                                false,
                                |root| {
                                    git_push(&root)?;
                                    Ok(None)
                                },
                                cx,
                            );
                        }),
                    ))
                    .child(header_icon_btn(
                        "git-hdr-full-diff",
                        IconName::FileDiff,
                        "Open full working tree diff",
                        false,
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |_this, _, _, cx| {
                            if let Some(root) = repo_root.clone() {
                                cx.emit(GitPanelEvent::OpenWorkingDiff {
                                    repo_root: root,
                                    scope: GitDiffScope::WorkingTree,
                                });
                            }
                        }),
                    ))
                    .child(header_icon_btn(
                        "git-hdr-refresh",
                        IconName::RefreshCw,
                        "Refresh Git status",
                        false,
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(|this, _, _, cx| {
                            this.refresh(cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_sub_tabs(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let dirty = self.dirty_count();
        let hover_bg = tokens.hover_bg;
        let tabs = [
            GitPanelTab::Changes,
            GitPanelTab::History,
            GitPanelTab::Branches,
            GitPanelTab::Worktrees,
            GitPanelTab::Stashes,
        ];

        div()
            .w_full()
            .h(px(26.0))
            .px(px(10.0))
            .flex_none()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(10.0))
            .children(tabs.into_iter().map(|tab| {
                let active = self.active_tab == tab;
                let count_badge = (tab == GitPanelTab::Changes && dirty > 0).then_some(dirty);
                div()
                    .id(SharedString::from(format!("git-subtab-{:?}", tab)))
                    .relative()
                    .h_full()
                    .min_w_0()
                    .cursor(CursorStyle::PointingHand)
                    .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.5))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_tab(tab, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                tokens.text.opacity(0.92)
                            } else {
                                tokens.text_muted
                            })
                            .child(tab.label()),
                    )
                    .when_some(count_badge, |d, count| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if active {
                                    tokens.accent
                                } else {
                                    tokens.text_faint
                                })
                                .child(count.to_string()),
                        )
                    })
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(1.5))
                                .bg(tokens.accent),
                        )
                    })
            }))
            .into_any_element()
    }

    fn render_status_banner(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (msg, is_error) = self.status_banner.as_ref()?;
        let tone = if *is_error {
            tokens.danger
        } else {
            tokens.success
        };
        let hover_bg = tokens.hover_bg;

        Some(
            div()
                .mx(px(8.0))
                .mt(px(6.0))
                .px(px(8.0))
                .py(px(5.0))
                .flex_none()
                .rounded(px(6.0))
                .bg(tone.opacity(if tokens.is_dark { 0.14 } else { 0.11 }))
                .border_1()
                .border_color(tone.opacity(0.32))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(10.5))
                        .text_color(if *is_error { tone } else { tokens.text })
                        .child(msg.clone()),
                )
                .child(
                    div()
                        .id("git-banner-dismiss")
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(4.0))
                        .flex_none()
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status_banner = None;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::X).size(px(10.0)).text_color(tokens.text_muted)),
                )
                .into_any_element(),
        )
    }

    fn render_changes_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let changes = self
            .snapshot
            .as_ref()
            .map(|s| s.changes.as_slice())
            .unwrap_or(&[]);
        let staged_count = changes
            .iter()
            .filter(|c| c.group == GitChangeGroup::Staged)
            .count();
        let commit_msg_empty = self.commit_msg_input.read(cx).value().trim().is_empty();
        let filter_query = self.filter_input.read(cx).value().trim().to_ascii_lowercase();
        let filter_non_empty = !filter_query.is_empty();

        let filtered: Vec<GitChangeEntry> = changes
            .iter()
            .filter(|c| {
                filter_query.is_empty() || c.path.to_ascii_lowercase().contains(&filter_query)
            })
            .cloned()
            .collect();

        let conflicted: Vec<GitChangeEntry> = filtered
            .iter()
            .filter(|c| c.group == GitChangeGroup::Conflicted)
            .cloned()
            .collect();
        let staged: Vec<GitChangeEntry> = filtered
            .iter()
            .filter(|c| c.group == GitChangeGroup::Staged)
            .cloned()
            .collect();
        let unstaged: Vec<GitChangeEntry> = filtered
            .iter()
            .filter(|c| c.group == GitChangeGroup::Unstaged)
            .cloned()
            .collect();
        let untracked: Vec<GitChangeEntry> = filtered
            .iter()
            .filter(|c| c.group == GitChangeGroup::Untracked)
            .cloned()
            .collect();

        let hover_bg = tokens.hover_bg;
        let can_commit = !self.busy && !commit_msg_empty && (self.amend || staged_count > 0);

        let glass = glass_fill(tokens);
        let composer = div()
            .mx(px(8.0))
            .mt(px(7.0))
            .p(px(7.0))
            .flex_none()
            .rounded(px(7.0))
            .bg(glass)
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .child(Textarea::new(&self.commit_msg_input).appearance(false)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new("git-ai-commit-msg")
                                    .icon(IconName::Sparkles)
                                    .xsmall()
                                    .ghost()
                                    .loading(self.ai_generating)
                                    .disabled(self.ai_generating || self.busy || staged_count == 0)
                                    .tooltip("Generate commit message from staged changes")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.generate_ai_commit_message(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("git-amend-toggle")
                                    .px(px(7.0))
                                    .h(px(21.0))
                                    .rounded(px(5.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .bg(if self.amend {
                                        tokens.accent.opacity(0.18)
                                    } else {
                                        glass
                                    })
                                    .border_1()
                                    .border_color(if self.amend {
                                        tokens.accent.opacity(0.45)
                                    } else {
                                        tokens.border_subtle
                                    })
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.5))
                                    .font_weight(if self.amend {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if self.amend {
                                        tokens.accent
                                    } else {
                                        tokens.text_muted
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.amend = !this.amend;
                                        cx.notify();
                                    }))
                                    .child("Amend"),
                            ),
                    )
                    .child(
                        Button::new("git-commit-submit")
                            .label(if self.amend { "Amend" } else { "Commit" })
                            .xsmall()
                            .primary()
                            .disabled(!can_commit)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_commit(window, cx);
                            })),
                    ),
            );

        let has_unstaged_any = changes.iter().any(|c| c.group != GitChangeGroup::Staged);
        let filter_bar = div()
            .mx(px(8.0))
            .mt(px(6.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(7.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .bg(glass)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(11.5))
                            .flex_none()
                            .text_color(tokens.text_faint),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.filter_input).appearance(false)),
                    )
                    .when(filter_non_empty, |d| {
                        d.child(
                            div()
                                .id("git-filter-clear")
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded(px(4.0))
                                .flex_none()
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.filter_input
                                        .update(cx, |st, cx| st.set_value("", window, cx));
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(10.0))
                                        .text_color(tokens.text_muted),
                                ),
                        )
                    }),
            )
            .when(has_unstaged_any, |d| {
                d.child(header_icon_btn(
                    "git-stage-all-btn",
                    IconName::Plus,
                    "Stage all changes",
                    self.busy,
                    hover_bg,
                    tokens.text_muted,
                    cx.listener(|this, _, _, cx| {
                        this.stage_all(cx);
                    }),
                ))
            });

        let mut list_content = div()
            .id("git-changes-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(4.0));

        if filtered.is_empty() {
            let empty_msg = if changes.is_empty() {
                "Working tree clean"
            } else {
                "No changed files match filter"
            };
            list_content = list_content.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(16.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        Icon::new(IconName::Check)
                            .size(px(16.0))
                            .text_color(tokens.success),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child(empty_msg),
                    ),
            );
        } else {
            if !conflicted.is_empty() {
                list_content = list_content.child(self.render_change_section(
                    GitChangeGroup::Conflicted,
                    "Conflicted",
                    &conflicted,
                    tokens,
                    cx,
                ));
            }
            if !staged.is_empty() {
                list_content = list_content.child(self.render_change_section(
                    GitChangeGroup::Staged,
                    "Staged Changes",
                    &staged,
                    tokens,
                    cx,
                ));
            }
            if !unstaged.is_empty() {
                list_content = list_content.child(self.render_change_section(
                    GitChangeGroup::Unstaged,
                    "Changes",
                    &unstaged,
                    tokens,
                    cx,
                ));
            }
            if !untracked.is_empty() {
                list_content = list_content.child(self.render_change_section(
                    GitChangeGroup::Untracked,
                    "Untracked",
                    &untracked,
                    tokens,
                    cx,
                ));
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(composer)
            .child(filter_bar)
            .child(list_content)
            .into_any_element()
    }

    fn render_change_section(
        &self,
        group: GitChangeGroup,
        title: &'static str,
        entries: &[GitChangeEntry],
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let collapsed = self.is_group_collapsed(group);
        let hover_bg = tokens.hover_bg;
        let is_staged = group == GitChangeGroup::Staged;
        let section_paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
        let count = entries.len();

        let header = div()
            .id(SharedString::from(format!("git-sec-hdr-{:?}", group)))
            .w_full()
            .h(px(24.0))
            .px(px(10.0))
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_group(group, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(11.0))
                        .flex_none()
                        .text_color(tokens.text_faint),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if group == GitChangeGroup::Conflicted {
                                tokens.danger
                            } else {
                                tokens.text.opacity(0.68)
                            })
                            .child(title.to_ascii_uppercase()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(9.5))
                            .text_color(tokens.text_faint)
                            .child(count.to_string()),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("git-sec-bulk-{:?}", group)))
                    .px(px(5.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .flex_none()
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .tooltip(move |w, cx| {
                        let tip = if is_staged {
                            "Unstage all"
                        } else {
                            "Stage all"
                        };
                        Tooltip::new(tip).build(w, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if is_staged {
                            if this.filter_input.read(cx).value().trim().is_empty() {
                                this.unstage_all(cx);
                            } else {
                                this.unstage_paths(section_paths.clone(), cx);
                            }
                        } else {
                            this.stage_paths(section_paths.clone(), cx);
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        Icon::new(if is_staged {
                            IconName::Minus
                        } else {
                            IconName::Plus
                        })
                        .size(px(10.5))
                        .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(tokens.text_muted)
                            .child(if is_staged { "Unstage" } else { "Stage" }),
                    ),
            );

        let mut container = div().w_full().flex().flex_col().child(header);
        if !collapsed {
            for (idx, entry) in entries.iter().enumerate() {
                container = container.child(self.render_change_row(entry, idx, tokens, cx));
            }
        }
        container.into_any_element()
    }

    fn render_change_row(
        &self,
        entry: &GitChangeEntry,
        idx: usize,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_staged = entry.group == GitChangeGroup::Staged;
        let is_untracked = entry.group == GitChangeGroup::Untracked;
        let is_conflicted = entry.group == GitChangeGroup::Conflicted;
        let (file_name, parent_dir) = split_display_path(&entry.path);
        let (badge_str, badge_color) = change_status_badge(entry.group, entry.status, tokens);
        let (file_icon, file_icon_color) = language_icon_and_color(&file_name, tokens);
        let hover_bg = tokens.hover_bg;

        let is_confirming_discard = self
            .pending_discard
            .as_ref()
            .is_some_and(|(p, u)| p == &entry.path && *u == is_untracked);

        let path_for_diff = entry.path.clone();
        let path_for_stage = entry.path.clone();
        let path_for_discard = entry.path.clone();
        let path_for_open = entry.path.clone();
        let repo_root_for_diff = self.repo_root.clone();
        let repo_root_for_open = self.repo_root.clone();

        let row_height = (tokens.row_height - px(4.0)).max(px(21.0));
        let row = div()
            .id(SharedString::from(format!(
                "git-file-{:?}-{idx}-{}",
                entry.group, entry.path
            )))
            .w_full()
            .h(row_height)
            .px(px(10.0))
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(5.0))
            .on_click(cx.listener(move |_this, _, _, cx| {
                if let Some(root) = repo_root_for_diff.clone() {
                    cx.emit(GitPanelEvent::OpenFileDiff {
                        repo_root: root,
                        path: path_for_diff.clone(),
                        staged: is_staged,
                    });
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w(px(14.0))
                            .flex_none()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(badge_color)
                            .child(badge_str),
                    )
                    .child(
                        Icon::new(file_icon)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(file_icon_color),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_conflicted {
                                tokens.danger
                            } else {
                                tokens.text
                            })
                            .child(file_name),
                    )
                    .when(!parent_dir.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child(parent_dir),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .when(entry.additions > 0, |d| {
                        d.child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.5))
                                .text_color(tokens.diff_add_fg)
                                .child(format!("+{}", entry.additions)),
                        )
                    })
                    .when(entry.deletions > 0, |d| {
                        d.child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.5))
                                .text_color(tokens.diff_del_fg)
                                .child(format!("−{}", entry.deletions)),
                        )
                    })
                    .child(row_action_btn(
                        SharedString::from(format!("git-stage-{:?}-{idx}", entry.group)),
                        if is_staged {
                            IconName::Minus
                        } else {
                            IconName::Plus
                        },
                        if is_staged { "Unstage file" } else { "Stage file" },
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, _, cx| {
                            if is_staged {
                                this.unstage_paths(vec![path_for_stage.clone()], cx);
                            } else {
                                this.stage_paths(vec![path_for_stage.clone()], cx);
                            }
                            cx.stop_propagation();
                        }),
                    ))
                    .when(!is_staged, |d| {
                        d.child(row_action_btn(
                            SharedString::from(format!("git-discard-{:?}-{idx}", entry.group)),
                            IconName::RotateCcw,
                            "Discard changes",
                            hover_bg,
                            tokens.danger,
                            cx.listener(move |this, _, _, cx| {
                                this.pending_discard =
                                    Some((path_for_discard.clone(), is_untracked));
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ))
                    })
                    .child(row_action_btn(
                        SharedString::from(format!("git-open-{:?}-{idx}", entry.group)),
                        IconName::ExternalLink,
                        "Open file",
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |_this, _, _, cx| {
                            if let Some(root) = repo_root_for_open.clone() {
                                cx.emit(GitPanelEvent::OpenFile {
                                    path: root.join(&path_for_open),
                                });
                            }
                            cx.stop_propagation();
                        }),
                    )),
            );

        if !is_confirming_discard {
            return row.into_any_element();
        }

        let confirm_path = entry.path.clone();
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(row)
            .child(
                div()
                    .mx(px(12.0))
                    .mb(px(4.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(tokens.diff_del_bg)
                    .border_1()
                    .border_color(tokens.danger.opacity(0.35))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.danger)
                            .child("Confirm discard?"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new(SharedString::from(format!(
                                    "git-discard-cancel-{idx}"
                                )))
                                .label("Cancel")
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pending_discard = None;
                                    cx.notify();
                                })),
                            )
                            .child(
                                Button::new(SharedString::from(format!(
                                    "git-discard-ok-{idx}"
                                )))
                                .label("Discard")
                                .xsmall()
                                .danger()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm_discard(
                                        confirm_path.clone(),
                                        is_untracked,
                                        cx,
                                    );
                                })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_history_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let repo_root = self.repo_root.clone();
        let search_non_empty = !self.history_search_input.read(cx).value().trim().is_empty();

        let search_bar = div()
            .mx(px(8.0))
            .mt(px(7.0))
            .px(px(7.0))
            .h(px(26.0))
            .flex_none()
            .rounded(px(6.0))
            .bg(glass_fill(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                Icon::new(IconName::Search)
                    .size(px(11.5))
                    .flex_none()
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.history_search_input).appearance(false)),
            )
            .when(search_non_empty, |d| {
                d.child(
                    div()
                        .id("git-history-search-clear")
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(4.0))
                        .flex_none()
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.history_search_input
                                .update(cx, |st, cx| st.set_value("", window, cx));
                            this.refresh(cx);
                        }))
                        .child(Icon::new(IconName::X).size(px(10.0)).text_color(tokens.text_muted)),
                )
            });

        let list = div()
            .id("git-history-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .when(self.commits.is_empty(), |d| {
                d.child(render_empty_card(
                    IconName::GitCommitHorizontal,
                    "No commits found",
                    tokens,
                ))
            })
            .children(self.commits.iter().enumerate().map(|(idx, commit)| {
                let sha = commit.sha.clone();
                let root = repo_root.clone();
                div()
                    .id(SharedString::from(format!("git-commit-{idx}-{}", commit.short_sha)))
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .on_click(cx.listener(move |_this, _, _, cx| {
                        if let Some(repo_root) = root.clone() {
                            cx.emit(GitPanelEvent::OpenCommitDiff {
                                repo_root,
                                sha: sha.clone(),
                            });
                        }
                    }))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .child(commit.subject.clone()),
                            )
                            .children(commit.refs.iter().take(2).map(|r| {
                                div()
                                    .flex_none()
                                    .px(px(4.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(tokens.accent.opacity(0.16))
                                    .border_1()
                                    .border_color(tokens.accent.opacity(0.28))
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.accent)
                                    .child(r.clone())
                            })),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.accent.opacity(0.9))
                                    .child(commit.short_sha.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_muted)
                                    .child(commit.author.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(commit.relative_time.clone()),
                            ),
                    )
            }));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(search_bar)
            .child(list)
            .into_any_element()
    }

    fn render_branches_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let can_create = !self.busy && !self.new_branch_input.read(cx).value().trim().is_empty();

        let create_bar = div()
            .mx(px(8.0))
            .mt(px(7.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(glass_fill(tokens))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .child(Input::new(&self.new_branch_input).appearance(false)),
            )
            .child(
                Button::new("git-create-branch-btn")
                    .icon(IconName::Plus)
                    .label("Create")
                    .xsmall()
                    .primary()
                    .disabled(!can_create)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_branch(window, cx);
                    })),
            );

        let list = div()
            .id("git-branches-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .when(self.branches.is_empty(), |d| {
                d.child(render_empty_card(
                    IconName::GitBranch,
                    "No local branches",
                    tokens,
                ))
            })
            .children(self.branches.iter().enumerate().map(|(idx, branch)| {
                let is_current = branch.is_current;
                let name_for_checkout = branch.name.clone();
                let name_for_delete = branch.name.clone();
                div()
                    .id(SharedString::from(format!("git-branch-{idx}-{}", branch.name)))
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .cursor(if is_current {
                        CursorStyle::Arrow
                    } else {
                        CursorStyle::PointingHand
                    })
                    .when(is_current, |d| d.bg(tokens.active_bg))
                    .when(!is_current, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !is_current {
                            this.checkout_branch(name_for_checkout.clone(), cx);
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Icon::new(if is_current {
                                            IconName::Check
                                        } else {
                                            IconName::GitBranch
                                        })
                                        .size(px(11.5))
                                        .flex_none()
                                        .text_color(if is_current {
                                            tokens.success
                                        } else {
                                            tokens.text_faint
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_weight(if is_current {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(tokens.text)
                                            .child(branch.name.clone()),
                                    )
                                    .when(branch.ahead > 0, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(tokens.success)
                                                .child(format!("↑{}", branch.ahead)),
                                        )
                                    })
                                    .when(branch.behind > 0, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(tokens.warning)
                                                .child(format!("↓{}", branch.behind)),
                                        )
                                    }),
                            )
                            .when(!branch.last_commit_subject.is_empty(), |d| {
                                d.child(
                                    div()
                                        .pl(px(16.5))
                                        .truncate()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(branch.last_commit_subject.clone()),
                                )
                            }),
                    )
                    .when(!is_current, |d| {
                        d.child(row_action_btn(
                            SharedString::from(format!("git-branch-del-{idx}")),
                            IconName::Trash,
                            "Delete branch",
                            hover_bg,
                            tokens.danger,
                            cx.listener(move |this, _, _, cx| {
                                this.delete_branch(name_for_delete.clone(), cx);
                                cx.stop_propagation();
                            }),
                        ))
                    })
            }));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(create_bar)
            .child(list)
            .into_any_element()
    }

    fn render_worktrees_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let can_create = !self.busy
            && !self
                .new_worktree_branch_input
                .read(cx)
                .value()
                .trim()
                .is_empty();

        let create_card = div()
            .mx(px(8.0))
            .mt(px(7.0))
            .p(px(8.0))
            .flex_none()
            .rounded(px(7.0))
            .bg(glass_fill(tokens))
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_muted)
                            .child("New Isolated Worktree"),
                    )
                    .child(
                        Button::new("git-worktrees-prune")
                            .icon(IconName::Trash)
                            .label("Prune")
                            .xsmall()
                            .ghost()
                            .disabled(self.busy)
                            .tooltip("Prune stale worktree metadata")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prune_worktrees(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .child(Input::new(&self.new_worktree_branch_input).appearance(false)),
            )
            .child(
                Button::new("git-worktree-create-agent")
                    .icon(IconName::Sparkles)
                    .label("Create & Launch Agent")
                    .xsmall()
                    .primary()
                    .disabled(!can_create)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_worktree_and_launch_agent(window, cx);
                    })),
            );

        let list = div()
            .id("git-worktrees-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py(px(4.0))
            .flex()
            .flex_col()
            .when(self.worktrees.is_empty(), |d| {
                d.child(render_empty_card(
                    IconName::FolderGit2,
                    "No Git worktrees found",
                    tokens,
                ))
            })
            .children(self.worktrees.iter().enumerate().map(|(idx, wt)| {
                let short_sha: String = wt.head_sha.chars().take(7).collect();
                let title = wt
                    .branch
                    .clone()
                    .unwrap_or_else(|| format!("detached @ {short_sha}"));
                let wt_path_display = wt.path.display().to_string();
                let path_for_agent = wt.path.clone();
                let branch_for_agent = wt.branch.clone();
                let path_for_term = wt.path.clone();
                let path_for_remove = wt.path.clone();

                div()
                    .id(SharedString::from(format!("git-wt-{idx}")))
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Icon::new(IconName::FolderGit2)
                                            .size(px(12.0))
                                            .flex_none()
                                            .text_color(tokens.accent),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .when(wt.is_main, |d| {
                                        d.child(
                                            div()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(tokens.diff_add_bg)
                                                .text_size(px(9.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.diff_add_fg)
                                                .child("main"),
                                        )
                                    })
                                    .when(wt.is_locked, |d| {
                                        d.child(
                                            div()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(tokens.warning.opacity(0.16))
                                                .text_size(px(9.0))
                                                .text_color(tokens.warning)
                                                .child("locked"),
                                        )
                                    })
                                    .when(wt.is_prunable, |d| {
                                        d.child(
                                            div()
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(tokens.diff_del_bg)
                                                .text_size(px(9.0))
                                                .text_color(tokens.diff_del_fg)
                                                .child("prunable"),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(9.5))
                            .text_color(tokens.text_faint)
                            .child(wt_path_display),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "git-wt-agent-{idx}"
                                        )))
                                        .icon(IconName::Sparkles)
                                        .label("New Agent")
                                        .xsmall()
                                        .outline()
                                        .on_click(cx.listener(move |_this, _, _, cx| {
                                            cx.emit(GitPanelEvent::OpenAgentInWorktree {
                                                worktree_path: path_for_agent.clone(),
                                                branch: branch_for_agent.clone(),
                                            });
                                        })),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "git-wt-term-{idx}"
                                        )))
                                        .icon(IconName::Terminal)
                                        .label("Terminal")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(move |_this, _, _, cx| {
                                            cx.emit(GitPanelEvent::OpenTerminalInWorktree {
                                                worktree_path: path_for_term.clone(),
                                            });
                                        })),
                                    ),
                            )
                            .when(!wt.is_main, |d| {
                                d.child(row_action_btn(
                                    SharedString::from(format!("git-wt-rm-{idx}")),
                                    IconName::Trash,
                                    "Remove worktree",
                                    hover_bg,
                                    tokens.danger,
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_worktree(path_for_remove.clone(), cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                            }),
                    )
            }));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(create_card)
            .child(list)
            .into_any_element()
    }

    fn render_stashes_tab(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let repo_root = self.repo_root.clone();

        let create_bar = div()
            .mx(px(8.0))
            .mt(px(7.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(glass_fill(tokens))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .child(Input::new(&self.stash_msg_input).appearance(false)),
            )
            .child(
                Button::new("git-stash-push-btn")
                    .icon(IconName::Archive)
                    .label("Stash")
                    .xsmall()
                    .primary()
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.push_stash(window, cx);
                    })),
            );

        let list = div()
            .id("git-stashes-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .py(px(4.0))
            .flex()
            .flex_col()
            .when(self.stashes.is_empty(), |d| {
                d.child(render_empty_card(
                    IconName::Archive,
                    "No stashes saved",
                    tokens,
                ))
            })
            .children(self.stashes.iter().map(|entry| {
                let stash_index = entry.index;
                let root_for_diff = repo_root.clone();
                div()
                    .id(SharedString::from(format!("git-stash-{stash_index}")))
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.accent)
                                            .child(format!("stash@{{{stash_index}}}")),
                                    )
                                    .when(!entry.branch.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .px(px(4.5))
                                                .py(px(0.5))
                                                .rounded(px(4.0))
                                                .bg(glass_fill(tokens))
                                                .text_size(px(9.5))
                                                .text_color(tokens.text_muted)
                                                .child(entry.branch.clone()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(row_action_btn(
                                        SharedString::from(format!(
                                            "git-stash-diff-{stash_index}"
                                        )),
                                        IconName::Eye,
                                        "Inspect stash diff",
                                        hover_bg,
                                        tokens.text_muted,
                                        cx.listener(move |_this, _, _, cx| {
                                            if let Some(root) = root_for_diff.clone() {
                                                cx.emit(GitPanelEvent::OpenWorkingDiff {
                                                    repo_root: root,
                                                    scope: GitDiffScope::Stash(stash_index),
                                                });
                                            }
                                            cx.stop_propagation();
                                        }),
                                    ))
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "git-stash-pop-{stash_index}"
                                        )))
                                        .icon(IconName::ArchiveRestore)
                                        .label("Pop")
                                        .xsmall()
                                        .outline()
                                        .disabled(self.busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.pop_stash(stash_index, cx);
                                        })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(tokens.text)
                            .child(entry.message.clone()),
                    )
            }));

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(create_bar)
            .child(list)
            .into_any_element()
    }
}

impl Render for GitPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();

        if self.repo_root.is_none() {
            return div()
                .w_full()
                .flex_1()
                .min_h_0()
                .p(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(34.0))
                        .h(px(34.0))
                        .rounded_full()
                        .bg(glass_fill(&tokens))
                        .border_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::GitBranch)
                                .size(px(16.0))
                                .text_color(tokens.text_faint),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child("Not inside a Git repository"),
                )
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint)
                        .child(self.cwd.display().to_string()),
                );
        }

        let body = match self.active_tab {
            GitPanelTab::Changes => self.render_changes_tab(&tokens, cx),
            GitPanelTab::History => self.render_history_tab(&tokens, cx),
            GitPanelTab::Branches => self.render_branches_tab(&tokens, cx),
            GitPanelTab::Worktrees => self.render_worktrees_tab(&tokens, cx),
            GitPanelTab::Stashes => self.render_stashes_tab(&tokens, cx),
        };

        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_repo_header(&tokens, cx))
            .child(self.render_sub_tabs(&tokens, cx))
            .when_some(self.render_status_banner(&tokens, cx), |d, banner| {
                d.child(banner)
            })
            .child(body)
    }
}

fn glass_fill(tokens: &ThemeTokens) -> Hsla {
    tokens.surface_raised.opacity(if tokens.is_dark { 0.65 } else { 0.80 })
}

fn header_icon_btn(
    id: &'static str,
    icon: IconName,
    tip: &'static str,
    disabled: bool,
    hover_bg: Hsla,
    color: Hsla,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .w(px(20.0))
        .h(px(20.0))
        .rounded(px(4.0))
        .flex_none()
        .cursor(if disabled {
            CursorStyle::Arrow
        } else {
            CursorStyle::PointingHand
        })
        .when(!disabled, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!disabled, |d| d.on_click(on_click))
        .child(
            Icon::new(icon)
                .size(px(11.0))
                .text_color(if disabled { color.opacity(0.4) } else { color }),
        )
        .into_any_element()
}

fn row_action_btn(
    id: SharedString,
    icon: IconName,
    tip: &'static str,
    hover_bg: Hsla,
    color: Hsla,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .w(px(19.0))
        .h(px(19.0))
        .rounded(px(4.0))
        .flex_none()
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
        .child(Icon::new(icon).size(px(10.5)).text_color(color))
        .into_any_element()
}

fn render_empty_card(icon: IconName, label: &'static str, tokens: &ThemeTokens) -> AnyElement {
    div()
        .w_full()
        .px(px(10.0))
        .py(px(16.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.0))
        .child(Icon::new(icon).size(px(15.0)).text_color(tokens.text_faint))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(tokens.text_muted)
                .child(label),
        )
        .into_any_element()
}

fn change_status_badge(
    group: GitChangeGroup,
    status: GitFileStatus,
    tokens: &ThemeTokens,
) -> (&'static str, Hsla) {
    if group == GitChangeGroup::Conflicted {
        return ("!", tokens.danger);
    }
    match status {
        GitFileStatus::Added => ("A", tokens.success),
        GitFileStatus::Modified => ("M", tokens.warning),
        GitFileStatus::Deleted => ("D", tokens.danger),
        GitFileStatus::Renamed => ("R", tokens.info),
        GitFileStatus::Untracked => ("?", tokens.success),
    }
}

fn split_display_path(rel_path: &str) -> (String, String) {
    let p = Path::new(rel_path);
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(rel_path)
        .to_string();
    let parent = p
        .parent()
        .and_then(|d| d.to_str())
        .filter(|d| !d.is_empty() && *d != ".")
        .unwrap_or("")
        .to_string();
    (file_name, parent)
}

fn sanitize_worktree_segment(branch: &str) -> String {
    let mut out = String::with_capacity(branch.len());
    let mut prev_dash = false;
    for ch in branch.chars() {
        let valid = ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-';
        if valid {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches(['-', '.']).to_string()
}

fn compute_worktree_target_dir(repo_root: &Path, branch: &str) -> Result<PathBuf, String> {
    let sanitized = sanitize_worktree_segment(branch);
    if sanitized.is_empty() {
        return Err("Invalid worktree branch name.".to_string());
    }
    let repo_name = repo_root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("repo");
    let parent = repo_root
        .parent()
        .ok_or_else(|| "Cannot determine parent directory for worktree.".to_string())?;
    Ok(parent
        .join(format!("{repo_name}-worktrees"))
        .join(sanitized))
}

fn clean_generated_commit_subject(raw: &str) -> Option<String> {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("```"))?;
    let stripped = line
        .trim_matches(|c| c == '"' || c == '\'' || c == '`')
        .trim();
    if stripped.is_empty() {
        return None;
    }
    let truncated: String = stripped.chars().take(72).collect();
    Some(truncated)
}

fn deterministic_commit_subject(staged: &[GitChangeEntry]) -> String {
    if staged.is_empty() {
        return "chore: update repository".to_string();
    }

    let all_docs = staged.iter().all(|e| {
        let lower = e.path.to_ascii_lowercase();
        lower.ends_with(".md") || lower.ends_with(".txt") || lower.starts_with("docs/")
    });
    let all_tests = staged.iter().all(|e| {
        let lower = e.path.to_ascii_lowercase();
        lower.contains("test") || lower.contains("spec")
    });
    let all_added = staged
        .iter()
        .all(|e| matches!(e.status, GitFileStatus::Added | GitFileStatus::Untracked));
    let all_deleted = staged
        .iter()
        .all(|e| matches!(e.status, GitFileStatus::Deleted));

    let kind = if all_docs {
        "docs"
    } else if all_tests {
        "test"
    } else if all_added {
        "feat"
    } else {
        "chore"
    };

    let verb = if all_added {
        "add"
    } else if all_deleted {
        "remove"
    } else {
        "update"
    };

    let names: Vec<String> = staged
        .iter()
        .map(|e| split_display_path(&e.path).0)
        .collect();

    let summary = match names.len() {
        1 => format!("{kind}: {verb} {}", names[0]),
        2 => format!("{kind}: {verb} {} and {}", names[0], names[1]),
        n => format!("{kind}: {verb} {} and {} more files", names[0], n - 1),
    };
    summary.chars().take(72).collect()
}
