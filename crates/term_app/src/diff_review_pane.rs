use crate::actions::{DiffKeepHunk, DiffNextHunk, DiffPrevHunk, DiffRejectHunk};
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffChangeIndicator, DiffEvent, DiffFile, DiffHoverHighlight,
    DiffHunkSeparator, DiffInlineUnit, DiffLinePosition, DiffLineRange, DiffMode, DiffSide,
    DiffState,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, SharedString, Styled, Subscription, Task,
    Window, div,
};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use term_core::{
    AgentCheckpointHandle, AgentDiffViewStyle, AppSettings, GitChangeGroup, GitDiffScope,
    GitRepoSnapshot,
    PaneId, ReviewHunk, UnifiedPatchHunk, extract_patch_hunks, git_discard_hunk, git_discard_path,
    git_stage_hunk, git_stage_paths, git_status_snapshot, git_unified_patch, git_unstage_hunk,
    git_unstage_paths,
};

const MAX_CONFLICT_FILE_BYTES: usize = 1024 * 1024;
const MAX_BACKUP_FILE_BYTES: usize = 512 * 1024;
const MAX_COMMENT_SNIPPET_LINES: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffReviewMode {
    Git(GitDiffScope),
    AgentReview { agent_pane_id: PaneId },
}

#[derive(Debug, Clone)]
pub enum DiffReviewEvent {
    Focused(PaneId),
    OpenFile {
        path: PathBuf,
    },
    SendReviewComments {
        agent_pane_id: Option<PaneId>,
        prompt: String,
    },
    GitChanged {
        repo_root: PathBuf,
    },
    AgentCheckpointsChanged {
        agent_pane_id: PaneId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDiffComment {
    pub id: String,
    pub path: SharedString,
    pub side: DiffSide,
    pub start_line: usize,
    pub end_line: usize,
    pub snippet: String,
    pub body: String,
}

/// Formats staged inline diff comments into a concise, grouped markdown prompt
/// suitable for sending directly to an agent thread.
pub fn format_diff_review_comments_prompt(comments: &[PendingDiffComment]) -> String {
    if comments.is_empty() {
        return String::new();
    }

    let mut grouped: Vec<(&str, Vec<&PendingDiffComment>)> = Vec::new();
    for comment in comments {
        let path = comment.path.as_ref();
        if let Some((_, items)) = grouped.iter_mut().find(|(p, _)| *p == path) {
            items.push(comment);
        } else {
            grouped.push((path, vec![comment]));
        }
    }

    let mut out = String::from("Please review and address these inline diff comments:\n");
    for (path, items) in grouped {
        let _ = writeln!(out, "\n### `{path}`");
        let lang = code_fence_lang_for_path(path);
        for comment in items {
            let start = comment.start_line.min(comment.end_line).max(1);
            let end = comment.start_line.max(comment.end_line).max(1);
            let line_ref = if start == end {
                format!("L{start}")
            } else {
                format!("L{start}-L{end}")
            };
            let side_suffix = match comment.side {
                DiffSide::Original => " (original)",
                DiffSide::Modified => "",
            };
            let body = comment.body.trim();
            let _ = writeln!(out, "\n- **{line_ref}**{side_suffix}: {body}");

            let snippet = comment.snippet.trim_matches('\n');
            if !snippet.trim().is_empty() {
                let fence = if snippet.contains("```") { "````" } else { "```" };
                let _ = writeln!(out, "  {fence}{lang}");
                for line in snippet.lines() {
                    let _ = writeln!(out, "  {line}");
                }
                let _ = writeln!(out, "  {fence}");
            }
        }
    }

    out.trim_end().to_string()
}

fn code_fence_lang_for_path(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("rs") => "rust",
        Some("ts") => "ts",
        Some("tsx") => "tsx",
        Some("js") | Some("mjs") | Some("cjs") => "js",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("go") => "go",
        Some("json") => "json",
        Some("toml") => "toml",
        Some("yaml") | Some("yml") => "yaml",
        Some("md") => "markdown",
        Some("sh") | Some("bash") | Some("zsh") => "sh",
        Some("sql") => "sql",
        Some("html") => "html",
        Some("css") => "css",
        Some("c") | Some("h") => "c",
        Some("cc") | Some("cpp") | Some("hpp") => "cpp",
        _ => "",
    }
}

fn normalize_rel_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    raw.strip_prefix("./").unwrap_or(&raw).to_string()
}

fn parse_patch_resilient(raw_patch: &str) -> Result<Vec<DiffFile>, String> {
    if raw_patch.trim().is_empty() {
        return Ok(Vec::new());
    }
    match DiffFile::parse(raw_patch) {
        Ok(files) => Ok(files),
        Err(first_err) => {
            // Fall back to parsing per-file sections so combined merge-conflict
            // blocks (`diff --cc` / `diff --combined`) do not break other files.
            let mut chunks: Vec<String> = Vec::new();
            let mut current = String::new();
            for line in raw_patch.lines() {
                if (line.starts_with("diff --git ")
                    || line.starts_with("diff --cc ")
                    || line.starts_with("diff --combined "))
                    && !current.is_empty()
                {
                    chunks.push(std::mem::take(&mut current));
                }
                current.push_str(line);
                current.push('\n');
            }
            if !current.is_empty() {
                chunks.push(current);
            }

            let mut parsed = Vec::new();
            for chunk in chunks {
                if chunk.starts_with("diff --cc ") || chunk.starts_with("diff --combined ") {
                    continue;
                }
                if let Ok(mut file_list) = DiffFile::parse(&chunk) {
                    parsed.append(&mut file_list);
                }
            }
            if !parsed.is_empty() {
                Ok(parsed)
            } else {
                Err(format!("Failed to parse diff patch: {first_err}"))
            }
        }
    }
}

fn merge_conflicted_files(
    repo_root: &Path,
    snapshot: &GitRepoSnapshot,
    scope: &GitDiffScope,
    files: &mut Vec<DiffFile>,
) {
    let include_conflicts = matches!(
        scope,
        GitDiffScope::WorkingTree | GitDiffScope::Unstaged | GitDiffScope::File { staged: false, .. }
    );
    if !include_conflicts {
        return;
    }

    for entry in &snapshot.changes {
        if entry.group != GitChangeGroup::Conflicted {
            continue;
        }
        if let GitDiffScope::File { path, .. } = scope
            && path != &entry.path
        {
            continue;
        }
        let disk_path = repo_root.join(&entry.path);
        let Ok(meta) = fs::metadata(&disk_path) else {
            continue;
        };
        if !meta.is_file() || meta.len() as usize > MAX_CONFLICT_FILE_BYTES {
            continue;
        }
        let Ok(text) = fs::read_to_string(&disk_path) else {
            continue;
        };
        if let Ok(conflict_file) = DiffFile::parse_conflicts(entry.path.clone(), &text) {
            if let Some(existing) = files.iter_mut().find(|f| f.path().as_ref() == entry.path) {
                *existing = conflict_file;
            } else {
                files.push(conflict_file);
            }
        }
    }
}

fn first_changed_line_for_git_hunk(hunk: &UnifiedPatchHunk) -> (Option<usize>, Option<usize>) {
    let mut old_line = hunk.old_start.max(1);
    let mut new_line = hunk.new_start.max(1);
    let mut first_new = None;
    let mut first_old = None;

    for line in &hunk.lines {
        if line.starts_with("\\ No newline") {
            continue;
        }
        if line.starts_with('+') {
            if first_new.is_none() {
                first_new = Some(new_line);
            }
            new_line += 1;
        } else if line.starts_with('-') {
            if first_old.is_none() {
                first_old = Some(old_line);
            }
            old_line += 1;
        } else {
            old_line += 1;
            new_line += 1;
        }
    }

    let fallback_new = (hunk.new_lines > 0).then_some(hunk.new_start.max(1));
    let fallback_old = (hunk.old_lines > 0).then_some(hunk.old_start.max(1));
    (first_new.or(fallback_new), first_old.or(fallback_old))
}

fn git_hunk_stats(hunk: &UnifiedPatchHunk) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    for line in &hunk.lines {
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

fn resolve_annotation_position(
    diff_state: &DiffState,
    path: &str,
    preferred_mod: Option<usize>,
    preferred_orig: Option<usize>,
) -> Option<DiffLinePosition> {
    if let Some(line) = preferred_mod {
        let pos = DiffLinePosition::new(path.to_string(), DiffSide::Modified, line.max(1));
        if diff_state.has_line(&pos) {
            return Some(pos);
        }
    }
    if let Some(line) = preferred_orig {
        let pos = DiffLinePosition::new(path.to_string(), DiffSide::Original, line.max(1));
        if diff_state.has_line(&pos) {
            return Some(pos);
        }
    }
    let file = diff_state
        .files()
        .iter()
        .find(|f| f.path().as_ref() == path)?;
    let target = preferred_mod.or(preferred_orig).unwrap_or(1);
    let mut fallback: Option<DiffLinePosition> = None;
    for (pos, _) in file.source_lines() {
        if fallback.is_none() {
            fallback = Some(pos.clone());
        }
        if pos.line() >= target {
            return Some(pos);
        }
    }
    fallback
}

fn extract_snippet_from_diff(files: &[DiffFile], range: &DiffLineRange) -> String {
    let Some(file) = files.iter().find(|f| f.path() == range.path()) else {
        return String::new();
    };
    let start = range.start().min(range.end());
    let end = range.start().max(range.end());
    let mut out = Vec::new();

    if range.side() == range.end_side() {
        for (pos, text) in file.source_lines() {
            if pos.side() == range.side() && pos.line() >= start && pos.line() <= end {
                out.push(text.as_ref());
                if out.len() >= MAX_COMMENT_SNIPPET_LINES {
                    break;
                }
            }
        }
    } else {
        let mut inside = false;
        for (pos, text) in file.source_lines() {
            let is_start = pos.side() == range.side() && pos.line() == range.start();
            let is_end = pos.side() == range.end_side() && pos.line() == range.end();
            if is_start || is_end {
                inside = true;
            }
            if inside {
                out.push(text.as_ref());
                if out.len() >= MAX_COMMENT_SNIPPET_LINES || (is_end && !is_start) {
                    break;
                }
            }
        }
    }

    out.join("\n")
}

fn read_text_for_backup(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() as usize > MAX_BACKUP_FILE_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn is_mutable_git_scope(scope: &GitDiffScope) -> bool {
    matches!(
        scope,
        GitDiffScope::WorkingTree
            | GitDiffScope::Staged
            | GitDiffScope::Unstaged
            | GitDiffScope::File { .. }
    )
}

fn file_git_action_flags(
    scope: &GitDiffScope,
    group: Option<GitChangeGroup>,
) -> (bool, bool, bool) {
    match scope {
        GitDiffScope::Staged | GitDiffScope::File { staged: true, .. } => (false, true, false),
        GitDiffScope::Unstaged | GitDiffScope::File { staged: false, .. } => (true, false, true),
        GitDiffScope::WorkingTree => match group {
            Some(GitChangeGroup::Staged) => (false, true, false),
            _ => (true, false, true),
        },
        GitDiffScope::Commit(_) | GitDiffScope::Stash(_) => (false, false, false),
    }
}

fn hunk_git_action_flags(scope: &GitDiffScope, group: Option<GitChangeGroup>) -> (bool, bool, bool) {
    // Untracked files do not exist in the index, so hunk-level git apply fails;
    // file-level Stage / Discard handles untracked files cleanly.
    if matches!(group, Some(GitChangeGroup::Untracked | GitChangeGroup::Conflicted)) {
        return (false, false, false);
    }
    file_git_action_flags(scope, group)
}

struct ActiveCommentDraft {
    range: DiffLineRange,
    input: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone)]
enum AnnotationPayload {
    GitHunk {
        hunk_idx: usize,
        hunk: UnifiedPatchHunk,
        can_stage: bool,
        can_unstage: bool,
        can_discard: bool,
    },
    AgentHunk {
        file_path: String,
        hunk_idx: usize,
        added: usize,
        removed: usize,
    },
    SavedComment(PendingDiffComment),
    DraftComment {
        range: DiffLineRange,
        input: Entity<InputState>,
    },
}

struct GitLoadOutput {
    snapshot: Option<GitRepoSnapshot>,
    files: Vec<DiffFile>,
    hunks_by_file: HashMap<String, Vec<UnifiedPatchHunk>>,
    status_by_path: HashMap<String, GitChangeGroup>,
    error: Option<String>,
}

pub struct DiffReviewPaneView {
    pub pane_id: PaneId,
    pub repo_root: PathBuf,
    pub mode: DiffReviewMode,
    focus_path: Option<String>,
    linked_agent_pane_id: Option<PaneId>,
    agent_session: Option<AgentCheckpointHandle>,
    settings: Arc<AppSettings>,
    focus_handle: FocusHandle,
    diff_state: Entity<DiffState>,
    _diff_subscription: Subscription,
    git_snapshot: Option<GitRepoSnapshot>,
    hunks_by_file: HashMap<String, Vec<UnifiedPatchHunk>>,
    status_by_path: HashMap<String, GitChangeGroup>,
    review_hunks_by_file: HashMap<String, Vec<ReviewHunk>>,
    review_path_by_norm: HashMap<String, PathBuf>,
    unreviewed_file_count: usize,
    unreviewed_hunk_count: usize,
    loading: bool,
    status_notice: Option<String>,
    status_error: Option<String>,
    load_generation: u64,
    _load_task: Task<()>,
    _action_task: Task<()>,
    pending_comments: Vec<PendingDiffComment>,
    active_comment_draft: Option<ActiveCommentDraft>,
    next_comment_seq: u64,
}

impl EventEmitter<DiffReviewEvent> for DiffReviewPaneView {}

impl Focusable for DiffReviewPaneView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DiffReviewPaneView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pane_id: PaneId,
        repo_root: PathBuf,
        mode: DiffReviewMode,
        focus_path: Option<String>,
        agent_session: Option<AgentCheckpointHandle>,
        settings: Arc<AppSettings>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle().tab_stop(true);
        let initial_diff_mode = match settings.agent_diff_style {
            AgentDiffViewStyle::Split => DiffMode::Split,
            AgentDiffViewStyle::Unified | AgentDiffViewStyle::Compact => DiffMode::Unified,
        };
        let diff_state = cx.new(|cx| {
            DiffState::new(Vec::<DiffFile>::new(), cx)
                .with_mode(initial_diff_mode)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });

        let diff_subscription = cx.subscribe(&diff_state, |this, _state, event, cx| {
            if let DiffEvent::ConflictResolved(path, _ix) = event {
                this.handle_conflict_resolved(path.clone(), cx);
            }
        });

        let linked_agent_pane_id = match &mode {
            DiffReviewMode::AgentReview { agent_pane_id } => Some(*agent_pane_id),
            DiffReviewMode::Git(_) => None,
        };

        let mut view = Self {
            pane_id,
            repo_root,
            mode,
            focus_path,
            linked_agent_pane_id,
            agent_session,
            settings,
            focus_handle,
            diff_state,
            _diff_subscription: diff_subscription,
            git_snapshot: None,
            hunks_by_file: HashMap::new(),
            status_by_path: HashMap::new(),
            review_hunks_by_file: HashMap::new(),
            review_path_by_norm: HashMap::new(),
            unreviewed_file_count: 0,
            unreviewed_hunk_count: 0,
            loading: false,
            status_notice: None,
            status_error: None,
            load_generation: 0,
            _load_task: Task::ready(()),
            _action_task: Task::ready(()),
            pending_comments: Vec::new(),
            active_comment_draft: None,
            next_comment_seq: 1,
        };

        view.refresh(cx);
        view
    }

    pub fn set_mode_and_focus(
        &mut self,
        repo_root: PathBuf,
        mode: DiffReviewMode,
        focus_path: Option<String>,
        agent_session: Option<AgentCheckpointHandle>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo_changed = self.repo_root != repo_root;
        self.repo_root = repo_root;
        self.mode = mode;
        self.focus_path = focus_path;
        if let Some(session) = agent_session {
            self.agent_session = Some(session);
        }
        if let DiffReviewMode::AgentReview { agent_pane_id } = &self.mode {
            self.linked_agent_pane_id = Some(*agent_pane_id);
        }
        if repo_changed {
            self.active_comment_draft = None;
            self.pending_comments.clear();
        }
        self.status_error = None;
        self.status_notice = None;
        self.refresh(cx);
    }

    pub fn update_settings(&mut self, settings: Arc<AppSettings>, cx: &mut Context<Self>) {
        if self.settings.agent_diff_style != settings.agent_diff_style {
            let next_mode = match settings.agent_diff_style {
                AgentDiffViewStyle::Split => DiffMode::Split,
                AgentDiffViewStyle::Unified | AgentDiffViewStyle::Compact => DiffMode::Unified,
            };
            self.diff_state.update(cx, |state, cx| {
                state.set_mode(next_mode, cx);
            });
        }
        self.settings = settings;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.sync_agent_unreviewed_counts();

        match self.mode.clone() {
            DiffReviewMode::Git(scope) => {
                let repo_root = self.repo_root.clone();
                self.loading = true;
                self.status_error = None;
                cx.notify();

                self._load_task = cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { load_git_diff_data(&repo_root, &scope) })
                        .await;

                    let _ = this.update(cx, |this, cx| {
                        if this.load_generation != generation {
                            return;
                        }
                        this.loading = false;
                        this.git_snapshot = result.snapshot;
                        this.hunks_by_file = result.hunks_by_file;
                        this.status_by_path = result.status_by_path;
                        this.status_error = result.error;

                        let focus_target = this.focus_path.take();
                        this.diff_state.update(cx, |state, cx| {
                            state.set_files(result.files, cx);
                            if let Some(fp) = focus_target.as_deref() {
                                state.scroll_to_file(fp, cx);
                            }
                        });
                        cx.notify();
                    });
                });
            }
            DiffReviewMode::AgentReview { .. } => {
                self.loading = false;
                self.status_error = None;
                self.hunks_by_file.clear();
                self.status_by_path.clear();
                self.review_hunks_by_file.clear();
                self.review_path_by_norm.clear();

                let mut raw_patch = String::new();
                if let Some(session) = &self.agent_session {
                    let cp = session.checkpoints_snapshot();
                    raw_patch = cp.to_unified_patch(None);
                    let mut total_hunks = 0usize;
                    for (rel_path, review) in &cp.reviews {
                        let norm = normalize_rel_path(rel_path);
                        let hunks = review.hunks();
                        total_hunks += hunks.len();
                        self.review_path_by_norm
                            .insert(norm.clone(), rel_path.clone());
                        self.review_hunks_by_file.insert(norm, hunks);
                    }
                    self.unreviewed_file_count = cp.reviews.len();
                    self.unreviewed_hunk_count = total_hunks;
                } else {
                    self.unreviewed_file_count = 0;
                    self.unreviewed_hunk_count = 0;
                }

                let files = match parse_patch_resilient(&raw_patch) {
                    Ok(files) => files,
                    Err(err) => {
                        self.status_error = Some(err);
                        Vec::new()
                    }
                };

                let focus_target = self.focus_path.take();
                self.diff_state.update(cx, |state, cx| {
                    state.set_files(files, cx);
                    if let Some(fp) = focus_target.as_deref() {
                        state.scroll_to_file(fp, cx);
                    }
                });
                cx.notify();
            }
        }
    }

    fn sync_agent_unreviewed_counts(&mut self) {
        if let Some(session) = &self.agent_session {
            let cp = session.checkpoints_snapshot();
            self.unreviewed_file_count = cp.reviews.len();
            self.unreviewed_hunk_count = cp.reviews.values().map(|r| r.hunks().len()).sum();
        } else {
            self.unreviewed_file_count = 0;
            self.unreviewed_hunk_count = 0;
        }
    }

    fn handle_conflict_resolved(&mut self, path: SharedString, cx: &mut Context<Self>) {
        let Some(resolved) = self.diff_state.read(cx).resolved_text(path.as_ref()) else {
            return;
        };
        let target_path = self.repo_root.join(path.as_ref());
        let repo_root = self.repo_root.clone();
        let path_owned = path.to_string();

        self._action_task = cx.spawn(async move |this, cx| {
            let write_res = cx
                .background_executor()
                .spawn(async move {
                    fs::write(&target_path, resolved)
                        .map_err(|e| format!("Failed to write resolved conflict {path_owned}: {e}"))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                match write_res {
                    Ok(()) => {
                        this.status_error = None;
                        this.status_notice = Some(format!("Resolved conflicts in {path}"));
                        cx.emit(DiffReviewEvent::GitChanged { repo_root });
                        this.refresh(cx);
                    }
                    Err(err) => {
                        this.status_error = Some(err);
                        cx.notify();
                    }
                }
            });
        });
    }

    fn switch_mode(&mut self, next_mode: DiffReviewMode, cx: &mut Context<Self>) {
        if self.mode == next_mode {
            return;
        }
        self.mode = next_mode;
        self.status_error = None;
        self.status_notice = None;
        self.refresh(cx);
    }

    fn toggle_diff_layout_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.diff_state.update(cx, |state, cx| {
            state.set_mode(mode, cx);
        });
        cx.notify();
    }

    fn record_pre_discard_backup(&self, rel_path: &str, label: &str) {
        let Some(session) = &self.agent_session else {
            return;
        };
        let content = read_text_for_backup(&self.repo_root.join(rel_path));
        session.with_checkpoints_mut(|cp, _| {
            cp.record_discard_backup(label, PathBuf::from(rel_path), content);
        });
    }

    fn stage_file(&mut self, path: String, cx: &mut Context<Self>) {
        let repo_root = self.repo_root.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let path_for_bg = path.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_stage_paths(&repo_for_bg, &[path_for_bg]) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Staged {path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn unstage_file(&mut self, path: String, cx: &mut Context<Self>) {
        let repo_root = self.repo_root.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let path_for_bg = path.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_unstage_paths(&repo_for_bg, &[path_for_bg]) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Unstaged {path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn discard_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.record_pre_discard_backup(&path, &format!("Pre-discard file {path}"));
        let is_untracked = matches!(
            self.status_by_path.get(&path),
            Some(GitChangeGroup::Untracked)
        );
        let repo_root = self.repo_root.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let path_for_bg = path.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_discard_path(&repo_for_bg, &path_for_bg, is_untracked) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Discarded {path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn stage_git_hunk(&mut self, hunk: UnifiedPatchHunk, cx: &mut Context<Self>) {
        let repo_root = self.repo_root.clone();
        let file_path = hunk.file_path.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_stage_hunk(&repo_for_bg, &hunk) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Staged hunk in {file_path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn unstage_git_hunk(&mut self, hunk: UnifiedPatchHunk, cx: &mut Context<Self>) {
        let repo_root = self.repo_root.clone();
        let file_path = hunk.file_path.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_unstage_hunk(&repo_for_bg, &hunk) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Unstaged hunk in {file_path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn discard_git_hunk(&mut self, hunk: UnifiedPatchHunk, cx: &mut Context<Self>) {
        self.record_pre_discard_backup(
            &hunk.file_path,
            &format!("Pre-discard hunk in {}", hunk.file_path),
        );
        let repo_root = self.repo_root.clone();
        let file_path = hunk.file_path.clone();
        self._action_task = cx.spawn(async move |this, cx| {
            let repo_for_bg = repo_root.clone();
            let res = cx
                .background_executor()
                .spawn(async move { git_discard_hunk(&repo_for_bg, &hunk) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    this.status_error = None;
                    this.status_notice = Some(format!("Discarded hunk in {file_path}"));
                    cx.emit(DiffReviewEvent::GitChanged { repo_root });
                    this.refresh(cx);
                }
                Err(err) => {
                    this.status_error = Some(err);
                    cx.notify();
                }
            });
        });
    }

    fn resolve_review_rel_path(&self, norm_path: &str) -> PathBuf {
        self.review_path_by_norm
            .get(norm_path)
            .cloned()
            .unwrap_or_else(|| PathBuf::from(norm_path))
    }

    fn emit_agent_checkpoints_changed(&self, cx: &mut Context<Self>) {
        if let Some(agent_pane_id) = self.linked_agent_pane_id {
            cx.emit(DiffReviewEvent::AgentCheckpointsChanged { agent_pane_id });
        }
    }

    fn keep_agent_hunk(&mut self, file_path: String, hunk_idx: usize, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        let rel_path = self.resolve_review_rel_path(&file_path);
        match session.with_checkpoints_mut(|cp, _| cp.keep_hunk(&rel_path, hunk_idx)) {
            Ok(true) => {
                self.status_error = None;
                self.status_notice = Some(format!("Kept hunk {} in {file_path}", hunk_idx + 1));
                self.emit_agent_checkpoints_changed(cx);
                self.refresh(cx);
            }
            Ok(false) => {
                self.refresh(cx);
            }
            Err(err) => {
                self.status_error = Some(err);
                cx.notify();
            }
        }
    }

    fn reject_agent_hunk(&mut self, file_path: String, hunk_idx: usize, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        let rel_path = self.resolve_review_rel_path(&file_path);
        match session.with_checkpoints_mut(|cp, cwd| cp.reject_hunk(cwd, &rel_path, hunk_idx)) {
            Ok(true) => {
                self.status_error = None;
                self.status_notice = Some(format!("Rejected hunk {} in {file_path}", hunk_idx + 1));
                self.emit_agent_checkpoints_changed(cx);
                cx.emit(DiffReviewEvent::GitChanged {
                    repo_root: self.repo_root.clone(),
                });
                self.refresh(cx);
            }
            Ok(false) => {
                self.refresh(cx);
            }
            Err(err) => {
                self.status_error = Some(err);
                cx.notify();
            }
        }
    }

    fn keep_agent_file(&mut self, file_path: String, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        let rel_path = self.resolve_review_rel_path(&file_path);
        if session.with_checkpoints_mut(|cp, _| cp.keep_file(&rel_path)) {
            self.status_error = None;
            self.status_notice = Some(format!("Kept all changes in {file_path}"));
            self.emit_agent_checkpoints_changed(cx);
            self.refresh(cx);
        }
    }

    fn reject_agent_file(&mut self, file_path: String, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        let rel_path = self.resolve_review_rel_path(&file_path);
        match session.with_checkpoints_mut(|cp, cwd| cp.reject_file(cwd, &rel_path)) {
            Ok(true) => {
                self.status_error = None;
                self.status_notice = Some(format!("Reverted {file_path}"));
                self.emit_agent_checkpoints_changed(cx);
                cx.emit(DiffReviewEvent::GitChanged {
                    repo_root: self.repo_root.clone(),
                });
                self.refresh(cx);
            }
            Ok(false) => {
                self.refresh(cx);
            }
            Err(err) => {
                self.status_error = Some(err);
                cx.notify();
            }
        }
    }

    fn keep_all_agent_edits(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        let count = session.with_checkpoints_mut(|cp, _| cp.keep_all());
        if count > 0 {
            self.status_error = None;
            self.status_notice = Some(format!(
                "Kept changes in {count} file{}",
                if count == 1 { "" } else { "s" }
            ));
            self.emit_agent_checkpoints_changed(cx);
            self.refresh(cx);
        }
    }

    fn reject_all_agent_edits(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.agent_session.clone() else {
            return;
        };
        match session.with_checkpoints_mut(|cp, cwd| cp.reject_all(cwd)) {
            Ok(count) if count > 0 => {
                self.status_error = None;
                self.status_notice = Some(format!(
                    "Reverted {count} file{}",
                    if count == 1 { "" } else { "s" }
                ));
                self.emit_agent_checkpoints_changed(cx);
                cx.emit(DiffReviewEvent::GitChanged {
                    repo_root: self.repo_root.clone(),
                });
                self.refresh(cx);
            }
            Ok(_) => {}
            Err(err) => {
                self.status_error = Some(err);
                cx.notify();
            }
        }
    }

    fn find_target_agent_hunk(&self, cx: &App) -> Option<(String, usize)> {
        let diff = self.diff_state.read(cx);
        let top = diff
            .top_visible_line(DiffSide::Modified)
            .or_else(|| diff.top_visible_line(DiffSide::Original));

        if let Some(pos) = top
            && let Some(hunks) = self.review_hunks_by_file.get(pos.path().as_ref())
            && !hunks.is_empty()
        {
            let target_line = pos.line();
            let best_idx = hunks
                .iter()
                .enumerate()
                .min_by_key(|(_, h)| h.line().abs_diff(target_line))
                .map(|(ix, _)| ix)
                .unwrap_or(0);
            return Some((pos.path().to_string(), best_idx));
        }

        for file in diff.files() {
            let path = file.path().as_ref();
            if let Some(hunks) = self.review_hunks_by_file.get(path)
                && !hunks.is_empty()
            {
                return Some((path.to_string(), 0));
            }
        }

        self.review_hunks_by_file
            .iter()
            .find(|(_, hunks)| !hunks.is_empty())
            .map(|(path, _)| (path.clone(), 0))
    }

    fn find_target_git_hunk(&self, cx: &App) -> Option<UnifiedPatchHunk> {
        let diff = self.diff_state.read(cx);
        let top = diff
            .top_visible_line(DiffSide::Modified)
            .or_else(|| diff.top_visible_line(DiffSide::Original));

        if let Some(pos) = top
            && let Some(hunks) = self.hunks_by_file.get(pos.path().as_ref())
            && !hunks.is_empty()
        {
            let target_line = pos.line();
            let best = hunks.iter().min_by_key(|h| {
                let (m, o) = first_changed_line_for_git_hunk(h);
                m.or(o).unwrap_or(1).abs_diff(target_line)
            });
            if let Some(hunk) = best {
                return Some(hunk.clone());
            }
        }

        for file in diff.files() {
            if let Some(hunks) = self.hunks_by_file.get(file.path().as_ref())
                && let Some(first) = hunks.first()
            {
                return Some(first.clone());
            }
        }
        None
    }

    fn on_diff_next_hunk(&mut self, _: &DiffNextHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.diff_state.update(cx, |state, cx| {
            state.next_change(cx);
        });
    }

    fn on_diff_prev_hunk(&mut self, _: &DiffPrevHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.diff_state.update(cx, |state, cx| {
            state.previous_change(cx);
        });
    }

    fn on_diff_keep_hunk(&mut self, _: &DiffKeepHunk, _: &mut Window, cx: &mut Context<Self>) {
        match self.mode.clone() {
            DiffReviewMode::AgentReview { .. } => {
                if let Some((path, hunk_idx)) = self.find_target_agent_hunk(cx) {
                    self.keep_agent_hunk(path, hunk_idx, cx);
                }
            }
            DiffReviewMode::Git(scope) => {
                if let Some(hunk) = self.find_target_git_hunk(cx) {
                    let group = self.status_by_path.get(&hunk.file_path).copied();
                    let (can_stage, can_unstage, _) = hunk_git_action_flags(&scope, group);
                    if can_stage {
                        self.stage_git_hunk(hunk, cx);
                    } else if can_unstage {
                        self.unstage_git_hunk(hunk, cx);
                    }
                }
            }
        }
    }

    fn on_diff_reject_hunk(&mut self, _: &DiffRejectHunk, _: &mut Window, cx: &mut Context<Self>) {
        match self.mode.clone() {
            DiffReviewMode::AgentReview { .. } => {
                if let Some((path, hunk_idx)) = self.find_target_agent_hunk(cx) {
                    self.reject_agent_hunk(path, hunk_idx, cx);
                }
            }
            DiffReviewMode::Git(scope) => {
                if let Some(hunk) = self.find_target_git_hunk(cx) {
                    let group = self.status_by_path.get(&hunk.file_path).copied();
                    let (_, _, can_discard) = hunk_git_action_flags(&scope, group);
                    if can_discard {
                        self.discard_git_hunk(hunk, cx);
                    }
                }
            }
        }
    }

    fn open_comment_draft(
        &mut self,
        range: DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Add review comment for agent… (Enter to stage, Esc to cancel)")
        });
        let subscription = cx.subscribe_in(&input, window, |this, _state, ev, _window, cx| {
            if let InputEvent::PressEnter { shift, .. } = ev
                && !shift
            {
                this.commit_comment_draft(cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.active_comment_draft = Some(ActiveCommentDraft {
            range,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn commit_comment_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.active_comment_draft.take() else {
            return;
        };
        let body = draft.input.read(cx).value().trim().to_string();
        if body.is_empty() {
            cx.notify();
            return;
        }
        let snippet = extract_snippet_from_diff(self.diff_state.read(cx).files(), &draft.range);
        let id = format!("diff-comment-{}", self.next_comment_seq);
        self.next_comment_seq = self.next_comment_seq.wrapping_add(1);

        let start_line = draft.range.start().min(draft.range.end()).max(1);
        let end_line = draft.range.start().max(draft.range.end()).max(1);
        self.pending_comments.push(PendingDiffComment {
            id,
            path: draft.range.path().clone(),
            side: draft.range.end_side(),
            start_line,
            end_line,
            snippet,
            body,
        });
        cx.notify();
    }

    fn cancel_comment_draft(&mut self, cx: &mut Context<Self>) {
        if self.active_comment_draft.take().is_some() {
            cx.notify();
        }
    }

    fn remove_pending_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.pending_comments.len();
        self.pending_comments.retain(|c| c.id != id);
        if self.pending_comments.len() != before {
            cx.notify();
        }
    }

    fn clear_pending_comments(&mut self, cx: &mut Context<Self>) {
        if !self.pending_comments.is_empty() {
            self.pending_comments.clear();
            cx.notify();
        }
    }

    fn send_pending_comments(&mut self, cx: &mut Context<Self>) {
        if self.pending_comments.is_empty() {
            return;
        }
        let prompt = format_diff_review_comments_prompt(&self.pending_comments);
        if prompt.is_empty() {
            return;
        }
        let agent_pane_id = match self.mode {
            DiffReviewMode::AgentReview { agent_pane_id } => Some(agent_pane_id),
            DiffReviewMode::Git(_) => self.linked_agent_pane_id,
        };
        let count = self.pending_comments.len();
        self.pending_comments.clear();
        self.status_notice = Some(format!(
            "Sent {count} review comment{} to agent",
            if count == 1 { "" } else { "s" }
        ));
        cx.emit(DiffReviewEvent::SendReviewComments {
            agent_pane_id,
            prompt,
        });
        cx.notify();
    }

    fn build_annotations(
        &self,
        cx: &App,
    ) -> (Vec<DiffAnnotation>, HashMap<ElementId, AnnotationPayload>) {
        let diff = self.diff_state.read(cx);
        let mut annotations = Vec::new();
        let mut payloads = HashMap::new();

        match &self.mode {
            DiffReviewMode::Git(scope) if is_mutable_git_scope(scope) => {
                for file in diff.files() {
                    let path = file.path().as_ref();
                    let Some(hunks) = self.hunks_by_file.get(path) else {
                        continue;
                    };
                    let group = self.status_by_path.get(path).copied();
                    let (can_stage, can_unstage, can_discard) =
                        hunk_git_action_flags(scope, group);
                    if !can_stage && !can_unstage && !can_discard {
                        continue;
                    }
                    for (hunk_idx, hunk) in hunks.iter().enumerate() {
                        let (pref_mod, pref_orig) = first_changed_line_for_git_hunk(hunk);
                        let Some(pos) =
                            resolve_annotation_position(diff, path, pref_mod, pref_orig)
                        else {
                            continue;
                        };
                        let id = ElementId::from(SharedString::from(format!(
                            "drp-git-hunk-{path}-{hunk_idx}"
                        )));
                        annotations.push(DiffAnnotation::line(id.clone(), pos));
                        payloads.insert(
                            id,
                            AnnotationPayload::GitHunk {
                                hunk_idx,
                                hunk: hunk.clone(),
                                can_stage,
                                can_unstage,
                                can_discard,
                            },
                        );
                    }
                }
            }
            DiffReviewMode::AgentReview { .. } => {
                for file in diff.files() {
                    let path = file.path().as_ref();
                    let Some(hunks) = self.review_hunks_by_file.get(path) else {
                        continue;
                    };
                    for (hunk_idx, hunk) in hunks.iter().enumerate() {
                        let pref_mod = (!hunk.current_lines.is_empty()).then_some(hunk.line());
                        let pref_orig =
                            (!hunk.base_lines.is_empty()).then_some(hunk.base_start + 1);
                        let Some(pos) =
                            resolve_annotation_position(diff, path, pref_mod, pref_orig)
                        else {
                            continue;
                        };
                        let id = ElementId::from(SharedString::from(format!(
                            "drp-agent-hunk-{path}-{hunk_idx}"
                        )));
                        annotations.push(DiffAnnotation::line(id.clone(), pos));
                        payloads.insert(
                            id,
                            AnnotationPayload::AgentHunk {
                                file_path: path.to_string(),
                                hunk_idx,
                                added: hunk.added_count(),
                                removed: hunk.removed_count(),
                            },
                        );
                    }
                }
            }
            _ => {}
        }

        for comment in &self.pending_comments {
            let (pref_mod, pref_orig) = match comment.side {
                DiffSide::Modified => (Some(comment.end_line), None),
                DiffSide::Original => (None, Some(comment.end_line)),
            };
            if let Some(pos) =
                resolve_annotation_position(diff, comment.path.as_ref(), pref_mod, pref_orig)
            {
                let id = ElementId::from(SharedString::from(format!("drp-cmt-{}", comment.id)));
                annotations.push(DiffAnnotation::line(id.clone(), pos));
                payloads.insert(id, AnnotationPayload::SavedComment(comment.clone()));
            }
        }

        if let Some(draft) = &self.active_comment_draft {
            let (pref_mod, pref_orig) = match draft.range.end_side() {
                DiffSide::Modified => (Some(draft.range.end()), Some(draft.range.start())),
                DiffSide::Original => (Some(draft.range.start()), Some(draft.range.end())),
            };
            if let Some(pos) =
                resolve_annotation_position(diff, draft.range.path().as_ref(), pref_mod, pref_orig)
            {
                let id = ElementId::from(SharedString::from("drp-cmt-draft"));
                annotations.push(DiffAnnotation::line(id.clone(), pos));
                payloads.insert(
                    id,
                    AnnotationPayload::DraftComment {
                        range: draft.range.clone(),
                        input: draft.input.clone(),
                    },
                );
            }
        }

        (annotations, payloads)
    }

    fn render_toolbar(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> impl IntoElement {
        let diff_mode = self.diff_state.read(cx).mode();
        let is_agent_mode = matches!(self.mode, DiffReviewMode::AgentReview { .. });
        let is_unstaged = matches!(self.mode, DiffReviewMode::Git(GitDiffScope::Unstaged));
        let is_staged = matches!(self.mode, DiffReviewMode::Git(GitDiffScope::Staged));
        let is_working = matches!(self.mode, DiffReviewMode::Git(GitDiffScope::WorkingTree));

        let scope_badge: Option<String> = match &self.mode {
            DiffReviewMode::Git(GitDiffScope::Commit(sha)) => {
                let short: String = sha.chars().take(8).collect();
                Some(format!("Commit {short}"))
            }
            DiffReviewMode::Git(GitDiffScope::Stash(idx)) => Some(format!("Stash @{{{idx}}}")),
            DiffReviewMode::Git(GitDiffScope::File { path, staged }) => {
                let name = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path.as_str());
                Some(format!(
                    "{name} ({})",
                    if *staged { "staged" } else { "unstaged" }
                ))
            }
            _ => None,
        };

        let branch_label = self
            .git_snapshot
            .as_ref()
            .and_then(|s| s.branch.clone())
            .filter(|b| !b.is_empty());

        let has_agent_session = self.agent_session.is_some();
        let target_agent_pane = self.linked_agent_pane_id.unwrap_or(self.pane_id);
        let unreviewed_files = self.unreviewed_file_count;
        let unreviewed_hunks = self.unreviewed_hunk_count;

        let green = tokens.diff_add_fg;
        let red = tokens.diff_del_fg;

        let mode_pill = |id: &'static str,
                         label: &'static str,
                         active: bool,
                         badge: Option<usize>,
                         next_mode: DiffReviewMode,
                         cx: &mut Context<Self>| {
            let pill_bg = if active {
                tokens.accent.opacity(if tokens.is_dark { 0.22 } else { 0.16 })
            } else {
                Hsla::transparent_black()
            };
            let pill_border = if active {
                tokens.accent.opacity(0.45)
            } else {
                Hsla::transparent_black()
            };
            let pill_fg = if active {
                tokens.text
            } else {
                tokens.text_muted
            };

            div()
                .id(id)
                .cursor(CursorStyle::PointingHand)
                .px(px(8.0))
                .py(px(3.5))
                .rounded(px(6.0))
                .bg(pill_bg)
                .border_1()
                .border_color(pill_border)
                .hover({
                    let hover = tokens.hover_bg;
                    move |s| if active { s } else { s.bg(hover) }
                })
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(pill_fg)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.switch_mode(next_mode.clone(), cx);
                    }),
                )
                .child(label)
                .when_some(badge.filter(|&n| n > 0), |el, n| {
                    el.child(
                        div()
                            .px(px(5.0))
                            .py(px(0.5))
                            .rounded(px(999.0))
                            .bg(tokens.accent.opacity(0.22))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.accent)
                            .child(format!("{n}")),
                    )
                })
        };

        let seg_bg = if tokens.is_dark {
            Hsla::white().opacity(0.045)
        } else {
            Hsla::black().opacity(0.04)
        };

        div()
            .w_full()
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(6.0))
            .bg(tokens.pane_header_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .flex_wrap()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(8.0))
                            .bg(seg_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .child(mode_pill(
                                "drp-tab-unstaged",
                                "Unstaged",
                                is_unstaged,
                                None,
                                DiffReviewMode::Git(GitDiffScope::Unstaged),
                                cx,
                            ))
                            .child(mode_pill(
                                "drp-tab-staged",
                                "Staged",
                                is_staged,
                                None,
                                DiffReviewMode::Git(GitDiffScope::Staged),
                                cx,
                            ))
                            .child(mode_pill(
                                "drp-tab-working",
                                "Working Tree",
                                is_working,
                                None,
                                DiffReviewMode::Git(GitDiffScope::WorkingTree),
                                cx,
                            ))
                            .when(has_agent_session, |el| {
                                el.child(mode_pill(
                                    "drp-tab-agent",
                                    "Agent Edits",
                                    is_agent_mode,
                                    Some(unreviewed_files),
                                    DiffReviewMode::AgentReview {
                                        agent_pane_id: target_agent_pane,
                                    },
                                    cx,
                                ))
                            }),
                    )
                    .when_some(scope_badge, |el, badge| {
                        el.child(
                            div()
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(6.0))
                                .bg(tokens.accent.opacity(0.14))
                                .border_1()
                                .border_color(tokens.accent.opacity(0.32))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(badge),
                        )
                    })
                    .when_some(branch_label, |el, branch| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .px(px(6.0))
                                .py(px(2.5))
                                .rounded(px(6.0))
                                .bg(seg_bg)
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(Icon::new(IconName::GitBranch).size(px(11.0)))
                                .child(branch),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .when(is_agent_mode && unreviewed_hunks > 0, |el| {
                        el.child(
                            div()
                                .id("drp-keep-all")
                                .cursor(CursorStyle::PointingHand)
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .bg(green.opacity(0.15))
                                .border_1()
                                .border_color(green.opacity(0.38))
                                .hover(move |s| s.bg(green.opacity(0.24)))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(green)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.keep_all_agent_edits(cx);
                                    }),
                                )
                                .child(Icon::new(IconName::CheckCheck).size(px(12.0)))
                                .child("Keep All"),
                        )
                        .child(
                            div()
                                .id("drp-reject-all")
                                .cursor(CursorStyle::PointingHand)
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(6.0))
                                .bg(red.opacity(0.14))
                                .border_1()
                                .border_color(red.opacity(0.36))
                                .hover(move |s| s.bg(red.opacity(0.24)))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(red)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.reject_all_agent_edits(cx);
                                    }),
                                )
                                .child(Icon::new(IconName::RotateCcw).size(px(11.5)))
                                .child("Reject All"),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .bg(seg_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .child(
                                Button::new("drp-mode-unified")
                                    .icon(IconName::Rows2)
                                    .label("Unified")
                                    .xsmall()
                                    .map(|b| {
                                        if diff_mode == DiffMode::Unified {
                                            b.primary()
                                        } else {
                                            b.ghost()
                                        }
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_diff_layout_mode(DiffMode::Unified, cx);
                                    })),
                            )
                            .child(
                                Button::new("drp-mode-split")
                                    .icon(IconName::Columns2)
                                    .label("Split")
                                    .xsmall()
                                    .map(|b| {
                                        if diff_mode == DiffMode::Split {
                                            b.primary()
                                        } else {
                                            b.ghost()
                                        }
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_diff_layout_mode(DiffMode::Split, cx);
                                    })),
                            ),
                    )
                    .child(
                        Button::new("drp-prev-change")
                            .icon(IconName::ArrowUp)
                            .xsmall()
                            .ghost()
                            .tooltip("Previous change (⌥↑)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diff_state.update(cx, |s, cx| s.previous_change(cx));
                            })),
                    )
                    .child(
                        Button::new("drp-next-change")
                            .icon(IconName::ArrowDown)
                            .xsmall()
                            .ghost()
                            .tooltip("Next change (⌥↓)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diff_state.update(cx, |s, cx| s.next_change(cx));
                            })),
                    )
                    .child(
                        Button::new("drp-refresh")
                            .icon(IconName::RefreshCw)
                            .xsmall()
                            .ghost()
                            .tooltip("Refresh diff")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh(cx);
                            })),
                    ),
            )
    }

    fn render_status_banner(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (is_error, msg) = if let Some(err) = &self.status_error {
            (true, err.clone())
        } else if let Some(notice) = &self.status_notice {
            (false, notice.clone())
        } else {
            return None;
        };

        let tint = if is_error {
            tokens.danger
        } else {
            tokens.accent
        };

        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .py(px(5.0))
                .bg(tint.opacity(0.11))
                .border_b_1()
                .border_color(tint.opacity(0.28))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .text_size(px(11.5))
                        .text_color(if is_error { tint } else { tokens.text })
                        .child(
                            Icon::new(if is_error {
                                IconName::TriangleAlert
                            } else {
                                IconName::Check
                            })
                            .size(px(12.5))
                            .text_color(tint),
                        )
                        .child(div().min_w_0().truncate().child(msg)),
                )
                .child(
                    Button::new("drp-dismiss-status")
                        .icon(IconName::X)
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status_error = None;
                            this.status_notice = None;
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_empty_state(&self, tokens: &ThemeTokens, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, subtitle) = if self.loading {
            ("Loading diff…", "Reading changes from repository")
        } else {
            match &self.mode {
                DiffReviewMode::Git(GitDiffScope::Staged) => (
                    "No staged changes",
                    "Stage files or hunks from Unstaged to prepare a commit.",
                ),
                DiffReviewMode::Git(GitDiffScope::Unstaged) => (
                    "No unstaged changes",
                    "Working tree matches the index.",
                ),
                DiffReviewMode::Git(GitDiffScope::WorkingTree) => (
                    "Working tree is clean",
                    "No modified, staged, or untracked files in this repository.",
                ),
                DiffReviewMode::Git(GitDiffScope::File { .. }) => (
                    "No changes in file",
                    "This file has no diff in the selected scope.",
                ),
                DiffReviewMode::Git(GitDiffScope::Commit(_)) => (
                    "Empty commit diff",
                    "This commit has no textual patch changes.",
                ),
                DiffReviewMode::Git(GitDiffScope::Stash(_)) => (
                    "Empty stash",
                    "No textual changes recorded in this stash entry.",
                ),
                DiffReviewMode::AgentReview { .. } => (
                    "All agent edits reviewed",
                    "No pending unreviewed file hunks remain in this session.",
                ),
            }
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(24.0))
            .child(
                div()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(10.0))
                    .bg(tokens.accent.opacity(0.12))
                    .border_1()
                    .border_color(tokens.accent.opacity(0.28))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(if matches!(self.mode, DiffReviewMode::AgentReview { .. }) {
                            IconName::Sparkles
                        } else {
                            IconName::FileCode
                        })
                        .size(px(17.0))
                        .text_color(tokens.accent),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(tokens.text_muted)
                    .child(subtitle),
            )
            .when(!self.loading, |el| {
                el.child(
                    div()
                        .pt(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("drp-empty-refresh")
                                .icon(IconName::RefreshCw)
                                .label("Refresh")
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh(cx);
                                })),
                        )
                        .when(
                            !matches!(self.mode, DiffReviewMode::Git(GitDiffScope::WorkingTree)),
                            |row| {
                                row.child(
                                    Button::new("drp-empty-working-tree")
                                        .label("View Working Tree")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.switch_mode(
                                                DiffReviewMode::Git(GitDiffScope::WorkingTree),
                                                cx,
                                            );
                                        })),
                                )
                            },
                        ),
                )
            })
    }

    fn render_pending_comments_bar(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = self.pending_comments.len();
        let label = if count == 1 {
            "1 comment staged for agent".to_string()
        } else {
            format!("{count} comments staged for agent")
        };
        let bar_bg = mix_hsla(tokens.pane_header_bg, tokens.accent, 0.08);

        div()
            .w_full()
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(8.0))
            .bg(bar_bg)
            .border_t_1()
            .border_color(tokens.accent.opacity(0.32))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child(
                        Icon::new(IconName::MessageCircle)
                            .size(px(13.5))
                            .text_color(tokens.accent),
                    )
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("drp-comments-clear")
                            .label("Clear")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_pending_comments(cx);
                            })),
                    )
                    .child(
                        Button::new("drp-comments-send")
                            .icon(IconName::Send)
                            .label("Send Review to Agent")
                            .xsmall()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.send_pending_comments(cx);
                            })),
                    ),
            )
    }
}

fn load_git_diff_data(repo_root: &Path, scope: &GitDiffScope) -> GitLoadOutput {
    let mut error = None;
    let snapshot = match git_status_snapshot(repo_root) {
        Ok(snap) => Some(snap),
        Err(err) => {
            error = Some(err);
            None
        }
    };

    let mut status_by_path: HashMap<String, GitChangeGroup> = HashMap::new();
    if let Some(snap) = &snapshot {
        for entry in &snap.changes {
            // Preserve priority: Conflicted > Unstaged > Untracked > Staged
            let entry_prio = |g: GitChangeGroup| match g {
                GitChangeGroup::Conflicted => 4,
                GitChangeGroup::Unstaged => 3,
                GitChangeGroup::Untracked => 2,
                GitChangeGroup::Staged => 1,
            };
            status_by_path
                .entry(entry.path.clone())
                .and_modify(|existing| {
                    if entry_prio(entry.group) > entry_prio(*existing) {
                        *existing = entry.group;
                    }
                })
                .or_insert(entry.group);
        }
    }

    let raw_patch = match git_unified_patch(repo_root, scope) {
        Ok(p) => p,
        Err(err) => {
            if error.is_none() {
                error = Some(err);
            }
            String::new()
        }
    };

    let mut files = match parse_patch_resilient(&raw_patch) {
        Ok(f) => f,
        Err(err) => {
            if error.is_none() {
                error = Some(err);
            }
            Vec::new()
        }
    };

    if let Some(snap) = &snapshot {
        merge_conflicted_files(repo_root, snap, scope, &mut files);
    }

    let mut hunks_by_file: HashMap<String, Vec<UnifiedPatchHunk>> = HashMap::new();
    for hunk in extract_patch_hunks(&raw_patch) {
        hunks_by_file
            .entry(hunk.file_path.clone())
            .or_default()
            .push(hunk);
    }

    GitLoadOutput {
        snapshot,
        files,
        hunks_by_file,
        status_by_path,
        error,
    }
}

impl Render for DiffReviewPaneView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let has_files = !self.diff_state.read(cx).files().is_empty();
        let has_pending_comments = !self.pending_comments.is_empty();

        let (annotations, payloads_map) = self.build_annotations(cx);
        let payloads = Rc::new(payloads_map);

        let entity_for_header = cx.entity().clone();
        let entity_for_ann = cx.entity().clone();
        let entity_for_add = cx.entity().clone();
        let mode_for_header = self.mode.clone();
        let status_for_header = Rc::new(self.status_by_path.clone());
        let review_hunks_for_header: Rc<HashMap<String, usize>> = Rc::new(
            self.review_hunks_by_file
                .iter()
                .map(|(k, v)| (k.clone(), v.len()))
                .collect(),
        );
        let tokens_for_header = tokens.clone();
        let tokens_for_ann = tokens.clone();

        let diff_element = Diff::new(&self.diff_state)
            .size_full()
            .sticky_header(true)
            .syntax_highlight(true)
            .line_number(true)
            .hover_highlight(DiffHoverHighlight::Both)
            .change_indicator(DiffChangeIndicator::Bars)
            .hunk_separator(DiffHunkSeparator::Metadata)
            .annotations(annotations)
            .render_header_suffix(move |file, _window, _cx| {
                let path_str = file.path().to_string();
                let entity = entity_for_header.clone();
                let green = tokens_for_header.diff_add_fg;
                let red = tokens_for_header.diff_del_fg;

                match &mode_for_header {
                    DiffReviewMode::Git(scope) => {
                        let group = status_for_header.get(&path_str).copied();
                        let (can_stage, can_unstage, can_discard) =
                            file_git_action_flags(scope, group);

                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .when(can_stage, |row| {
                                let entity = entity.clone();
                                let p = path_str.clone();
                                row.child(
                                    Button::new(SharedString::from(format!("drp-stage-{p}")))
                                        .icon(IconName::Plus)
                                        .label("Stage")
                                        .xsmall()
                                        .ghost()
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.stage_file(p.clone(), cx);
                                            });
                                        }),
                                )
                            })
                            .when(can_unstage, |row| {
                                let entity = entity.clone();
                                let p = path_str.clone();
                                row.child(
                                    Button::new(SharedString::from(format!("drp-unstage-{p}")))
                                        .icon(IconName::Minus)
                                        .label("Unstage")
                                        .xsmall()
                                        .ghost()
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.unstage_file(p.clone(), cx);
                                            });
                                        }),
                                )
                            })
                            .when(can_discard, |row| {
                                let entity = entity.clone();
                                let p = path_str.clone();
                                row.child(
                                    Button::new(SharedString::from(format!("drp-discard-{p}")))
                                        .icon(IconName::RotateCcw)
                                        .label("Discard")
                                        .xsmall()
                                        .ghost()
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.discard_file(p.clone(), cx);
                                            });
                                        }),
                                )
                            })
                            .child({
                                let entity = entity.clone();
                                let p = path_str.clone();
                                Button::new(SharedString::from(format!("drp-open-{p}")))
                                    .icon(IconName::ExternalLink)
                                    .xsmall()
                                    .ghost()
                                    .tooltip("Open file")
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            cx.emit(DiffReviewEvent::OpenFile {
                                                path: this.repo_root.join(&p),
                                            });
                                        });
                                    })
                            })
                            .into_any_element()
                    }
                    DiffReviewMode::AgentReview { .. } => {
                        let hunk_count = review_hunks_for_header
                            .get(&path_str)
                            .copied()
                            .unwrap_or(0);
                        let badge_label = if hunk_count == 1 {
                            "1 hunk".to_string()
                        } else {
                            format!("{hunk_count} hunks")
                        };

                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_shrink_0()
                            .when(hunk_count > 0, |row| {
                                row.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(999.0))
                                        .bg(tokens_for_header.accent.opacity(0.16))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens_for_header.accent)
                                        .child(badge_label),
                                )
                            })
                            .child({
                                let entity = entity.clone();
                                let p = path_str.clone();
                                div()
                                    .id(SharedString::from(format!("drp-keep-file-{p}")))
                                    .cursor(CursorStyle::PointingHand)
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(green.opacity(0.14))
                                    .border_1()
                                    .border_color(green.opacity(0.35))
                                    .hover(move |s| s.bg(green.opacity(0.24)))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(green)
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.keep_agent_file(p.clone(), cx);
                                        });
                                    })
                                    .child(Icon::new(IconName::Check).size(px(10.5)))
                                    .child("Keep File")
                            })
                            .child({
                                let entity = entity.clone();
                                let p = path_str.clone();
                                div()
                                    .id(SharedString::from(format!("drp-reject-file-{p}")))
                                    .cursor(CursorStyle::PointingHand)
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(red.opacity(0.13))
                                    .border_1()
                                    .border_color(red.opacity(0.34))
                                    .hover(move |s| s.bg(red.opacity(0.23)))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(red)
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.reject_agent_file(p.clone(), cx);
                                        });
                                    })
                                    .child(Icon::new(IconName::X).size(px(10.5)))
                                    .child("Reject File")
                            })
                            .child({
                                let entity = entity.clone();
                                let p = path_str.clone();
                                Button::new(SharedString::from(format!("drp-agent-open-{p}")))
                                    .icon(IconName::ExternalLink)
                                    .xsmall()
                                    .ghost()
                                    .tooltip("Open file")
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            cx.emit(DiffReviewEvent::OpenFile {
                                                path: this.repo_root.join(&p),
                                            });
                                        });
                                    })
                            })
                            .into_any_element()
                    }
                }
            })
            .render_annotation(move |ann, _window, _cx| {
                let Some(payload) = payloads.get(ann.id()) else {
                    return div().into_any_element();
                };
                let entity = entity_for_ann.clone();
                let tokens = &tokens_for_ann;
                let green = tokens.diff_add_fg;
                let red = tokens.diff_del_fg;

                match payload {
                    AnnotationPayload::GitHunk {
                        hunk_idx,
                        hunk,
                        can_stage,
                        can_unstage,
                        can_discard,
                    } => {
                        let (added, removed) = git_hunk_stats(hunk);
                        let file_path = hunk.file_path.clone();
                        let idx = *hunk_idx;
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(tokens.pane_header_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(format!("Hunk {}", idx + 1))
                                    .when(added > 0, |el| {
                                        el.child(
                                            div()
                                                .text_color(green)
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(format!("+{added}")),
                                        )
                                    })
                                    .when(removed > 0, |el| {
                                        el.child(
                                            div()
                                                .text_color(red)
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(format!("−{removed}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(*can_stage, |row| {
                                        let entity = entity.clone();
                                        let h = hunk.clone();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "drp-hunk-stage-{file_path}-{idx}"
                                            )))
                                            .icon(IconName::Plus)
                                            .label("Stage Hunk")
                                            .xsmall()
                                            .outline()
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.stage_git_hunk(h.clone(), cx);
                                                });
                                            }),
                                        )
                                    })
                                    .when(*can_unstage, |row| {
                                        let entity = entity.clone();
                                        let h = hunk.clone();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "drp-hunk-unstage-{file_path}-{idx}"
                                            )))
                                            .icon(IconName::Minus)
                                            .label("Unstage Hunk")
                                            .xsmall()
                                            .outline()
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.unstage_git_hunk(h.clone(), cx);
                                                });
                                            }),
                                        )
                                    })
                                    .when(*can_discard, |row| {
                                        let entity = entity.clone();
                                        let h = hunk.clone();
                                        row.child(
                                            Button::new(SharedString::from(format!(
                                                "drp-hunk-discard-{file_path}-{idx}"
                                            )))
                                            .icon(IconName::RotateCcw)
                                            .label("Discard Hunk")
                                            .xsmall()
                                            .ghost()
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.discard_git_hunk(h.clone(), cx);
                                                });
                                            }),
                                        )
                                    }),
                            )
                            .into_any_element()
                    }
                    AnnotationPayload::AgentHunk {
                        file_path,
                        hunk_idx,
                        added,
                        removed,
                    } => {
                        let p = file_path.clone();
                        let idx = *hunk_idx;
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(tokens.pane_header_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(format!("Agent Hunk {}", idx + 1))
                                    .when(*added > 0, |el| {
                                        el.child(
                                            div()
                                                .text_color(green)
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(format!("+{added}")),
                                        )
                                    })
                                    .when(*removed > 0, |el| {
                                        el.child(
                                            div()
                                                .text_color(red)
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(format!("−{removed}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child({
                                        let entity = entity.clone();
                                        let p = p.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "drp-agent-keep-{p}-{idx}"
                                            )))
                                            .cursor(CursorStyle::PointingHand)
                                            .px(px(8.0))
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .bg(green.opacity(0.15))
                                            .border_1()
                                            .border_color(green.opacity(0.38))
                                            .hover(move |s| s.bg(green.opacity(0.25)))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(green)
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.keep_agent_hunk(p.clone(), idx, cx);
                                                });
                                            })
                                            .child(Icon::new(IconName::Check).size(px(11.0)))
                                            .child("Keep (⌘Y)")
                                    })
                                    .child({
                                        let entity = entity.clone();
                                        let p = p.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "drp-agent-reject-{p}-{idx}"
                                            )))
                                            .cursor(CursorStyle::PointingHand)
                                            .px(px(8.0))
                                            .py(px(2.5))
                                            .rounded(px(5.0))
                                            .bg(red.opacity(0.14))
                                            .border_1()
                                            .border_color(red.opacity(0.36))
                                            .hover(move |s| s.bg(red.opacity(0.24)))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(red)
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.reject_agent_hunk(p.clone(), idx, cx);
                                                });
                                            })
                                            .child(Icon::new(IconName::X).size(px(11.0)))
                                            .child("Reject (⌘N)")
                                    }),
                            )
                            .into_any_element()
                    }
                    AnnotationPayload::SavedComment(comment) => {
                        let cmt_id = comment.id.clone();
                        let range_label = if comment.start_line == comment.end_line {
                            format!("L{}", comment.start_line)
                        } else {
                            format!("L{}-L{}", comment.start_line, comment.end_line)
                        };
                        let card_bg = mix_hsla(tokens.pane_bg, tokens.accent, 0.06);

                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(8.0))
                            .bg(card_bg)
                            .border_1()
                            .border_color(tokens.accent.opacity(0.32))
                            .border_l_2()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.accent)
                                            .child(Icon::new(IconName::MessageCircle).size(px(11.5)))
                                            .child(format!("Review Comment · {range_label}")),
                                    )
                                    .child({
                                        let entity = entity.clone();
                                        let id_owned = cmt_id.clone();
                                        Button::new(SharedString::from(format!(
                                            "drp-del-cmt-{cmt_id}"
                                        )))
                                        .icon(IconName::X)
                                        .xsmall()
                                        .ghost()
                                        .tooltip("Remove comment")
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.remove_pending_comment(&id_owned, cx);
                                            });
                                        })
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(tokens.text)
                                    .child(comment.body.clone()),
                            )
                            .into_any_element()
                    }
                    AnnotationPayload::DraftComment { range, input } => {
                        let start = range.start().min(range.end());
                        let end = range.start().max(range.end());
                        let loc = if start == end {
                            format!("{}:L{start}", range.path())
                        } else {
                            format!("{}:L{start}-L{end}", range.path())
                        };
                        let card_bg = mix_hsla(tokens.pane_bg, tokens.accent, 0.08);

                        div()
                            .w_full()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(card_bg)
                            .border_1()
                            .border_color(tokens.accent.opacity(0.45))
                            .flex()
                            .flex_col()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(Icon::new(IconName::MessageCircle).size(px(12.0)))
                                    .child(format!("Comment on {loc}")),
                            )
                            .child(div().w_full().child(Input::new(input).xsmall()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(6.0))
                                    .child({
                                        let entity = entity.clone();
                                        Button::new("drp-draft-cancel")
                                            .label("Cancel")
                                            .xsmall()
                                            .ghost()
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.cancel_comment_draft(cx);
                                                });
                                            })
                                    })
                                    .child({
                                        let entity = entity.clone();
                                        Button::new("drp-draft-add")
                                            .icon(IconName::Check)
                                            .label("Add Comment")
                                            .xsmall()
                                            .primary()
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.commit_comment_draft(cx);
                                                });
                                            })
                                    }),
                            )
                            .into_any_element()
                    }
                }
            })
            .on_add_annotation(move |range, window, cx| {
                let range = range.clone();
                entity_for_add.update(cx, |this, cx| {
                    this.open_comment_draft(range, window, cx);
                });
            });

        div()
            .id(SharedString::from(format!("diff-review-pane-{}", self.pane_id)))
            .key_context("DiffReview")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_diff_next_hunk))
            .on_action(cx.listener(Self::on_diff_prev_hunk))
            .on_action(cx.listener(Self::on_diff_keep_hunk))
            .on_action(cx.listener(Self::on_diff_reject_hunk))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" && this.active_comment_draft.is_some() {
                    this.cancel_comment_draft(cx);
                    this.focus_handle.focus(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.is_focused(window) {
                        this.focus_handle.focus(window, cx);
                    }
                    cx.emit(DiffReviewEvent::Focused(this.pane_id));
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.pane_bg)
            .text_color(tokens.text)
            .font_family(tokens.ui_sans.clone())
            .overflow_hidden()
            .child(self.render_toolbar(&tokens, cx))
            .children(self.render_status_banner(&tokens, cx))
            .child(if has_files {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(diff_element)
                    .into_any_element()
            } else {
                self.render_empty_state(&tokens, cx).into_any_element()
            })
            .when(has_pending_comments, |root| {
                root.child(self.render_pending_comments_bar(&tokens, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_diff_review_comments_prompt_includes_paths_lines_and_comments() {
        assert_eq!(format_diff_review_comments_prompt(&[]), "");

        let comments = vec![
            PendingDiffComment {
                id: "c1".into(),
                path: SharedString::from("crates/term_app/src/shell.rs"),
                side: DiffSide::Modified,
                start_line: 42,
                end_line: 42,
                snippet: "let width = self.companion_width;".into(),
                body: "Clamp this width against the viewport so narrow windows stay usable.".into(),
            },
            PendingDiffComment {
                id: "c2".into(),
                path: SharedString::from("crates/term_app/src/shell.rs"),
                side: DiffSide::Modified,
                start_line: 88,
                end_line: 95,
                snippet: "if panel_open {\n    render_panel();\n}".into(),
                body: "Extract this into a helper method.".into(),
            },
            PendingDiffComment {
                id: "c3".into(),
                path: SharedString::from("crates/term_core/src/git.rs"),
                side: DiffSide::Original,
                start_line: 15,
                end_line: 15,
                snippet: String::new(),
                body: "Did we intentionally remove the timeout fallback here?".into(),
            },
        ];

        let prompt = format_diff_review_comments_prompt(&comments);

        assert!(prompt.contains("### `crates/term_app/src/shell.rs`"));
        assert!(prompt.contains("**L42**: Clamp this width against the viewport"));
        assert!(prompt.contains("```rust\n  let width = self.companion_width;\n  ```"));
        assert!(prompt.contains("**L88-L95**: Extract this into a helper method."));
        assert!(prompt.contains("### `crates/term_core/src/git.rs`"));
        assert!(
            prompt.contains("**L15** (original): Did we intentionally remove the timeout fallback")
        );
        // File heading should appear only once even with multiple comments in the same file.
        assert_eq!(
            prompt.matches("### `crates/term_app/src/shell.rs`").count(),
            1
        );
    }
}
