use crate::components::{MarkdownView, PaneHeader, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{HighlightKind, Selection, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place};
use bezel::ui::menu::Item;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::tree::{self, Direction, Move};
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Layout as _, SplitStyle, Status as _, axis_fraction,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClickEvent, ClipboardItem, Context, DragMoveEvent,
    ElementId, Empty, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Task, Window, div, };
use crate::theme::px;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use term_core::files::{create_dir_in, create_file_in, delete_entry_in, rename_entry_in};
use term_core::{
    FileEntry, FilePreview, GitScmStatus, PaneId, SyntaxKind, collect_scm_status, fuzzy_score_path,
    index_project_files, list_directory, read_file_preview, tokenize_code_line,
};

const MAX_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_PREVIEW_RENDER_LINES: usize = 1500;
const PROJECT_INDEX_LIMIT: usize = 4000;
const FUZZY_RESULT_LIMIT: usize = 200;
const DEFAULT_SIDE_SPLIT_RATIO: f32 = 0.36;
const DEFAULT_BOTTOM_SPLIT_RATIO: f32 = 0.48;
const MIN_SPLIT_RATIO: f32 = 0.18;
const MAX_SPLIT_RATIO: f32 = 0.82;
const SIDE_PREVIEW_MIN_WIDTH_PX: f32 = 480.0;
const SIDE_PREVIEW_FULL_HEADER_WIDTH_PX: f32 = 720.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ExplorerWidthTier {
    /// `< 480px`: auto-fallback `Side` preview to `Bottom` and collapse secondary preview header actions.
    Narrow,
    /// `480px..720px`: allow `Side` preview; collapse secondary preview header actions while side split is active.
    Medium,
    /// `>= 720px`: full preview header actions in all layouts.
    #[default]
    Wide,
}

impl ExplorerWidthTier {
    fn from_width(width_px: f32) -> Self {
        if width_px < SIDE_PREVIEW_MIN_WIDTH_PX {
            Self::Narrow
        } else if width_px < SIDE_PREVIEW_FULL_HEADER_WIDTH_PX {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    fn allows_side_preview(self) -> bool {
        !matches!(self, Self::Narrow)
    }

    fn compact_preview_header(self, side_split_with_tree: bool) -> bool {
        match self {
            Self::Narrow => true,
            Self::Medium => side_split_with_tree,
            Self::Wide => false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum FileExplorerEvent {
    SetHiddenFiles(PathBuf, bool),
    Focused(PaneId),
    AskAgentAboutFile {
        cwd: PathBuf,
        prompt: String,
    },
    OpenTerminalInDir(PathBuf),
    OpenInEditor(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewLayout {
    Bottom,
    Side,
    Hidden,
}

impl PreviewLayout {
    fn next_split(self) -> Self {
        match self {
            Self::Bottom => Self::Side,
            Self::Side => Self::Hidden,
            Self::Hidden => Self::Bottom,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Bottom => "Preview: Stacked (click for Side Split)",
            Self::Side => "Preview: Side Split (click to Hide)",
            Self::Hidden => "Preview: Hidden (click to Show)",
        }
    }

    fn glyph(self) -> &'static [u8] {
        match self {
            Self::Bottom => glyph::PanelBottom,
            Self::Side => glyph::Columns2,
            Self::Hidden => glyph::PanelRight,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InlineAction {
    None,
    CreateFile { parent_dir: PathBuf },
    CreateFolder { parent_dir: PathBuf },
    Rename { target: PathBuf },
    ConfirmDelete { target: PathBuf, is_dir: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone)]
struct ExplorerNotice {
    kind: NoticeKind,
    message: String,
}

#[derive(Debug, Clone)]
struct TreeRow {
    entry: FileEntry,
    depth: usize,
    expanded: bool,
}

#[derive(Debug, Clone)]
struct FuzzyRow {
    abs_path: PathBuf,
    file_name: String,
    parent_dir: String,
    extension: Option<String>,
}

enum VisibleRow {
    Tree(TreeRow),
    Fuzzy(FuzzyRow),
}

impl VisibleRow {
    fn path(&self) -> &Path {
        match self {
            Self::Tree(row) => &row.entry.path,
            Self::Fuzzy(row) => &row.abs_path,
        }
    }

    fn is_dir(&self) -> bool {
        match self {
            Self::Tree(row) => row.entry.is_dir,
            Self::Fuzzy(_) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeNavAction {
    SelectRow(usize),
    ExpandDir(usize),
    CollapseDir(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitBadge {
    Added,
    Untracked,
    Modified,
    Deleted,
    Conflicted,
}

impl GitBadge {
    fn from_status_code(code: &str, untracked: bool) -> Self {
        if untracked {
            return Self::Untracked;
        }
        match code.trim() {
            "U" | "?" => Self::Untracked,
            "A" => Self::Added,
            "D" => Self::Deleted,
            "C" | "AA" | "DD" | "UU" => Self::Conflicted,
            _ => Self::Modified,
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::Untracked => 1,
            Self::Added => 2,
            Self::Modified => 3,
            Self::Deleted => 4,
            Self::Conflicted => 5,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Untracked => "U",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Conflicted => "!",
        }
    }

    fn color(self, bt: &BezelTheme) -> Hsla {
        match self {
            Self::Modified => bt.warning,
            Self::Added | Self::Untracked => bt.success,
            Self::Deleted | Self::Conflicted => bt.danger,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GitStatusMap {
    files: HashMap<PathBuf, GitBadge>,
    dirs: HashMap<PathBuf, GitBadge>,
}

impl GitStatusMap {
    fn from_scm_status(root_dir: &Path, status: &GitScmStatus) -> Self {
        let mut map = Self::default();
        for entry in &status.untracked {
            map.record(
                root_dir,
                &entry.path,
                GitBadge::from_status_code(&entry.status_code, true),
            );
        }
        for entry in &status.staged {
            map.record(
                root_dir,
                &entry.path,
                GitBadge::from_status_code(&entry.status_code, false),
            );
        }
        for entry in &status.unstaged {
            map.record(
                root_dir,
                &entry.path,
                GitBadge::from_status_code(&entry.status_code, false),
            );
        }
        map
    }

    fn record(&mut self, root_dir: &Path, rel_path: &str, badge: GitBadge) {
        let abs = root_dir.join(rel_path);
        merge_badge(&mut self.files, abs.clone(), badge);
        let mut parent = abs.parent();
        while let Some(dir) = parent {
            if dir == root_dir || !dir.starts_with(root_dir) {
                break;
            }
            merge_badge(&mut self.dirs, dir.to_path_buf(), badge);
            parent = dir.parent();
        }
    }

    fn badge_for(&self, path: &Path, is_dir: bool) -> Option<GitBadge> {
        if is_dir {
            self.dirs.get(path).copied()
        } else {
            self.files.get(path).copied()
        }
    }
}

fn merge_badge(target: &mut HashMap<PathBuf, GitBadge>, path: PathBuf, badge: GitBadge) {
    target
        .entry(path)
        .and_modify(|existing| {
            if badge.priority() > existing.priority() {
                *existing = badge;
            }
        })
        .or_insert(badge);
}

#[derive(Debug, Clone)]
struct CachedCodeLine {
    text: SharedString,
    spans: Vec<(Range<usize>, HighlightKind)>,
}

#[derive(Debug, Clone)]
enum CachedPreview {
    Markdown {
        content: String,
        line_count: usize,
        truncated: bool,
    },
    Code {
        lines: Vec<CachedCodeLine>,
        line_count: usize,
        truncated: bool,
        display_capped: bool,
    },
    Binary {
        size_bytes: u64,
    },
}

#[derive(Clone, Copy)]
struct ExplorerSplitDrag {
    pane_key: u64,
    axis: Axis,
}

#[derive(Clone)]
enum ExplorerContextAction {
    OpenInEditor(PathBuf),
    ToggleDir(PathBuf),
    OpenInTerminal(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    CopyRelativePath(String),
    CopyFullPath(String),
    AskAgent(String),
    Delete { target: PathBuf, is_dir: bool },
}

pub struct FileExplorerView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    sidebar_mode: bool,
    show_sidebar_filter: bool,
    show_hidden: bool,
    show_tree: bool,
    preview_layout: PreviewLayout,
    width_tier: ExplorerWidthTier,
    observed_width_tier: Rc<Cell<ExplorerWidthTier>>,
    side_split_ratio: f32,
    bottom_split_ratio: f32,
    split_dragging: bool,
    expanded_dirs: HashSet<PathBuf>,
    dir_cache: HashMap<PathBuf, Vec<FileEntry>>,
    dir_load_tasks: HashMap<PathBuf, Task<()>>,
    dir_load_generations: HashMap<PathBuf, u64>,
    refresh_generation: u64,
    git_status: GitStatusMap,
    git_status_generation: u64,
    project_index: Vec<String>,
    index_loading: bool,
    index_generation: u64,
    selected_entry: Option<(PathBuf, bool)>,
    selected_file: Option<PathBuf>,
    preview: Option<Result<CachedPreview, String>>,
    preview_generation: u64,
    inline_action: InlineAction,
    notice: Option<ExplorerNotice>,
    crud_in_flight: bool,
    filter_input: Entity<TextInput>,
    action_input: Entity<TextInput>,
    context_menu: ContextMenu<Self>,
    tree_scroll: ScrollHandle,
    preview_scroll: ScrollHandle,
    pub focus_handle: FocusHandle,
    _load_task: Option<Task<()>>,
    _git_task: Option<Task<()>>,
    _preview_task: Option<Task<()>>,
    _index_task: Option<Task<()>>,
    _crud_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FileExplorerEvent> for FileExplorerView {}

impl Focusable for FileExplorerView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl FileExplorerView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(pane_id, root_dir, false, window, cx)
    }

    pub fn new_sidebar(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(pane_id, root_dir, true, window, cx)
    }

    fn new_with_mode(
        pane_id: PaneId,
        root_dir: PathBuf,
        sidebar_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let filter_input = cx.new(|cx| {
            TextInput::new("Filter or fuzzy-find files...", cx).with_font_size(px(12.0))
        });
        let action_input =
            cx.new(|cx| TextInput::new("Enter name...", cx).with_font_size(px(12.0)));

        let settings = &cx.global::<AppThemeState>().settings;
        let show_hidden = settings.files_show_hidden_default
            || settings.show_hidden_roots.contains(&root_dir);
        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|this, cx| {
            let settings = &cx.global::<AppThemeState>().settings;
            let show = settings.files_show_hidden_default
                || settings.show_hidden_roots.contains(&this.root_dir);
            if this.show_hidden != show {
                this.show_hidden = show;
                this.refresh_all(cx);
            }
            cx.notify();
        })];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(FileExplorerEvent::Focused(this.pane_id));
        });
        let filter_sub =
            cx.subscribe_in(&filter_input, window, |this, _, event, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Cancel => {
                    this.filter_input.update(cx, |input, cx| input.clear(cx));
                    if this.sidebar_mode {
                        this.show_sidebar_filter = false;
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::MoveUp => {
                    this.navigate_list(Direction::Up, cx);
                }
                TextInputEvent::MoveDown => {
                    this.navigate_list(Direction::Down, cx);
                }
                TextInputEvent::Submit => {
                    let query = this.filter_input.read(cx).value().trim().to_string();
                    if !query.is_empty() {
                        let matches = this.fuzzy_matches(&query);
                        if let Some(selected) = this
                            .selected_file
                            .as_ref()
                            .filter(|sel| matches.iter().any(|m| &m.abs_path == *sel))
                            .cloned()
                        {
                            cx.emit(FileExplorerEvent::OpenInEditor(selected));
                        } else if let Some(first) = matches.first() {
                            let target = first.abs_path.clone();
                            this.select_file(target.clone(), cx);
                            cx.emit(FileExplorerEvent::OpenInEditor(target));
                        }
                    } else if let Some(path) = this.selected_file.clone() {
                        cx.emit(FileExplorerEvent::OpenInEditor(path));
                    }
                }
                _ => {}
            });
        let action_sub =
            cx.subscribe_in(&action_input, window, |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.submit_inline_action(window, cx),
                TextInputEvent::Cancel => {
                    this.cancel_inline_action(window, cx);
                }
                _ => {}
            });

        subscriptions.push(focus_in_sub);
        subscriptions.push(filter_sub);
        subscriptions.push(action_sub);

        let mut expanded_dirs = HashSet::new();
        expanded_dirs.insert(root_dir.clone());

        let mut view = Self {
            pane_id,
            root_dir,
            sidebar_mode,
            show_sidebar_filter: false,
            show_hidden,
            show_tree: true,
            preview_layout: if sidebar_mode {
                PreviewLayout::Hidden
            } else {
                PreviewLayout::Bottom
            },
            width_tier: ExplorerWidthTier::Wide,
            observed_width_tier: Rc::new(Cell::new(ExplorerWidthTier::Wide)),
            side_split_ratio: DEFAULT_SIDE_SPLIT_RATIO,
            bottom_split_ratio: DEFAULT_BOTTOM_SPLIT_RATIO,
            split_dragging: false,
            expanded_dirs,
            dir_cache: HashMap::new(),
            dir_load_tasks: HashMap::new(),
            dir_load_generations: HashMap::new(),
            refresh_generation: 0,
            git_status: GitStatusMap::default(),
            git_status_generation: 0,
            project_index: Vec::new(),
            index_loading: true,
            index_generation: 0,
            selected_entry: None,
            selected_file: None,
            preview: None,
            preview_generation: 0,
            inline_action: InlineAction::None,
            notice: None,
            crud_in_flight: false,
            filter_input,
            action_input,
            context_menu: ContextMenu::default(),
            tree_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            focus_handle,
            _load_task: None,
            _git_task: None,
            _preview_task: None,
            _index_task: None,
            _crud_task: None,
            _subscriptions: subscriptions,
        };
        view.refresh_all(cx);
        view
    }

    pub fn display_title(&self) -> SharedString {
        let name = self
            .root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("files");
        SharedString::from(format!("files · {name}"))
    }

    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let refresh_gen = self.refresh_generation;
        self.dir_load_tasks.clear();
        for gen_id in self.dir_load_generations.values_mut() {
            *gen_id = gen_id.wrapping_add(1);
        }
        self.dir_load_generations
            .retain(|dir, _| self.expanded_dirs.contains(dir));
        let dirs_to_load: Vec<PathBuf> = self.expanded_dirs.iter().cloned().collect();
        let show_hidden = self.show_hidden;

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let loaded: HashMap<PathBuf, Vec<FileEntry>> = cx
                .background_executor()
                .spawn(async move {
                    let mut map = HashMap::new();
                    for dir in dirs_to_load {
                        if let Ok(entries) = list_directory(&dir, show_hidden) {
                            map.insert(dir, entries);
                        }
                    }
                    map
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.refresh_generation != refresh_gen || view.show_hidden != show_hidden {
                    return;
                }
                for (dir, entries) in loaded {
                    if view.expanded_dirs.contains(&dir) {
                        view.dir_cache.insert(dir, entries);
                    }
                }
                view.dir_cache
                    .retain(|dir, _| view.expanded_dirs.contains(dir));
                cx.notify();
            });
        }));

        self.refresh_git_status(cx);
        self.refresh_project_index(cx);

        if !self.sidebar_mode
            && let Some(selected) = self.selected_file.clone()
        {
            self.load_preview(selected, cx);
        }
    }

    fn refresh_git_status(&mut self, cx: &mut Context<Self>) {
        self.git_status_generation = self.git_status_generation.wrapping_add(1);
        let status_gen = self.git_status_generation;
        let root = self.root_dir.clone();

        self._git_task = Some(cx.spawn(async move |this, cx| {
            let git_map = cx
                .background_executor()
                .spawn(async move {
                    let status = collect_scm_status(&root);
                    GitStatusMap::from_scm_status(&root, &status)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.git_status_generation != status_gen {
                    return;
                }
                if view.git_status != git_map {
                    view.git_status = git_map;
                    cx.notify();
                }
            });
        }));
    }

    fn refresh_project_index(&mut self, cx: &mut Context<Self>) {
        self.index_generation = self.index_generation.wrapping_add(1);
        let index_gen = self.index_generation;
        self.index_loading = true;
        let root = self.root_dir.clone();

        self._index_task = Some(cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { index_project_files(&root, PROJECT_INDEX_LIMIT) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.index_generation != index_gen {
                    return;
                }
                view.project_index = files;
                view.index_loading = false;
                cx.notify();
            });
        }));
    }

    fn next_dir_generation(&mut self, dir: &Path) -> u64 {
        let entry = self
            .dir_load_generations
            .entry(dir.to_path_buf())
            .or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    fn expand_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.selected_entry = Some((dir.clone(), true));
        if self.expanded_dirs.insert(dir.clone()) {
            self.load_single_dir(dir, cx);
        }
        cx.notify();
    }

    fn collapse_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.selected_entry = Some((dir.clone(), true));
        self.expanded_dirs.remove(&dir);
        let _ = self.next_dir_generation(&dir);
        self.dir_load_tasks.remove(&dir);
        cx.notify();
    }

    fn toggle_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.expanded_dirs.contains(&dir) {
            self.collapse_dir(dir, cx);
        } else {
            self.expand_dir(dir, cx);
        }
    }

    fn collapse_all_dirs(&mut self, cx: &mut Context<Self>) {
        let to_collapse: Vec<PathBuf> = self
            .expanded_dirs
            .iter()
            .filter(|dir| *dir != &self.root_dir)
            .cloned()
            .collect();
        for dir in to_collapse {
            self.expanded_dirs.remove(&dir);
            let _ = self.next_dir_generation(&dir);
            self.dir_load_tasks.remove(&dir);
        }
        self.expanded_dirs.insert(self.root_dir.clone());
        cx.notify();
    }

    pub fn reveal_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if path.strip_prefix(&self.root_dir).is_err() {
            return;
        }
        if self.expanded_dirs.insert(self.root_dir.clone())
            || (!self.dir_cache.contains_key(&self.root_dir)
                && !self.dir_load_tasks.contains_key(&self.root_dir))
        {
            self.load_single_dir(self.root_dir.clone(), cx);
        }

        for ancestor in ancestor_dirs_between(&self.root_dir, path) {
            self.expanded_dirs.insert(ancestor.clone());
            if !self.dir_cache.contains_key(&ancestor)
                && !self.dir_load_tasks.contains_key(&ancestor)
            {
                self.load_single_dir(ancestor, cx);
            }
        }

        self.selected_entry = Some((path.to_path_buf(), false));
        self.selected_file = Some(path.to_path_buf());

        let filter_query = self.filter_input.read(cx).value().trim().to_string();
        if filter_query.is_empty() {
            let rows = self.flatten_tree_rows();
            if let Some(idx) = rows.iter().position(|row| row.entry.path == path) {
                self.tree_scroll.scroll_to_item(idx);
            }
        }

        cx.notify();
    }

    fn load_single_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let refresh_gen = self.refresh_generation;
        let gen_id = self.next_dir_generation(&dir);
        let show_hidden = self.show_hidden;
        let dir_for_bg = dir.clone();
        let dir_for_update = dir.clone();

        let task = cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move { list_directory(&dir_for_bg, show_hidden) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.refresh_generation != refresh_gen
                    || view.show_hidden != show_hidden
                    || view.dir_load_generations.get(&dir_for_update) != Some(&gen_id)
                {
                    return;
                }
                view.dir_load_tasks.remove(&dir_for_update);
                if !view.expanded_dirs.contains(&dir_for_update) {
                    return;
                }
                match entries {
                    Ok(list) => {
                        view.dir_cache.insert(dir_for_update, list);
                    }
                    Err(err) => {
                        view.notice = Some(ExplorerNotice {
                            kind: NoticeKind::Danger,
                            message: format!("Failed to read folder: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        });

        self.dir_load_tasks.insert(dir, task);
    }

    fn select_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.selected_entry = Some((path.clone(), false));
        self.selected_file = Some(path.clone());
        if !self.sidebar_mode {
            self.preview_scroll.scroll_to_item(0);
            self.load_preview(path, cx);
        }
        cx.notify();
    }

    fn load_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let preview_gen = self.preview_generation;
        self._preview_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    read_file_preview(&path, MAX_PREVIEW_BYTES)
                        .map(build_cached_preview)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.preview_generation != preview_gen {
                    return;
                }
                view.preview = Some(result);
                cx.notify();
            });
        }));
    }

    fn target_parent_dir(&self) -> PathBuf {
        match &self.selected_entry {
            Some((path, true)) => path.clone(),
            Some((path, false)) => path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| self.root_dir.clone()),
            None => self.root_dir.clone(),
        }
    }

    fn can_modify_selected(&self) -> bool {
        self.selected_entry
            .as_ref()
            .is_some_and(|(path, _)| path != &self.root_dir)
    }

    fn begin_create_file_in(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inline_action = InlineAction::CreateFile { parent_dir };
        self.notice = None;
        self.action_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn begin_create_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent_dir = self.target_parent_dir();
        self.begin_create_file_in(parent_dir, window, cx);
    }

    fn begin_create_folder_in(
        &mut self,
        parent_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inline_action = InlineAction::CreateFolder { parent_dir };
        self.notice = None;
        self.action_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn begin_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent_dir = self.target_parent_dir();
        self.begin_create_folder_in(parent_dir, window, cx);
    }

    fn begin_rename_target(
        &mut self,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target == self.root_dir {
            return;
        }
        let current_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        self.inline_action = InlineAction::Rename { target };
        self.notice = None;
        self.action_input.update(cx, |input, cx| {
            input.set_value(current_name, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, _)) = self.selected_entry.clone() else {
            return;
        };
        self.begin_rename_target(target, window, cx);
    }

    fn begin_delete_target(&mut self, target: PathBuf, is_dir: bool, cx: &mut Context<Self>) {
        if target == self.root_dir {
            return;
        }
        self.inline_action = InlineAction::ConfirmDelete { target, is_dir };
        self.notice = None;
        cx.notify();
    }

    fn cancel_inline_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inline_action = InlineAction::None;
        self.action_input.update(cx, |input, cx| input.clear(cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn submit_inline_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.crud_in_flight {
            return;
        }
        let root_dir = self.root_dir.clone();
        let entered_name = self.action_input.read(cx).value().trim().to_string();

        match self.inline_action.clone() {
            InlineAction::None => {}
            InlineAction::CreateFile { parent_dir } => {
                if entered_name.is_empty() {
                    self.notice = Some(ExplorerNotice {
                        kind: NoticeKind::Warning,
                        message: "Enter a file name first.".to_string(),
                    });
                    cx.notify();
                    return;
                }
                self.crud_in_flight = true;
                self.inline_action = InlineAction::None;
                self.action_input.update(cx, |input, cx| input.clear(cx));
                window.focus(&self.focus_handle, cx);
                cx.notify();

                let parent_for_expand = parent_dir.clone();
                let display_name = entered_name.clone();
                self._crud_task = Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { create_file_in(&root_dir, &parent_dir, &entered_name) })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        view.crud_in_flight = false;
                        match res {
                            Ok(created_path) => {
                                view.expanded_dirs.insert(parent_for_expand);
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Success,
                                    message: format!("Created file '{display_name}'"),
                                });
                                let open_path = created_path.clone();
                                view.select_file(created_path, cx);
                                if view.sidebar_mode {
                                    cx.emit(FileExplorerEvent::OpenInEditor(open_path));
                                }
                                view.refresh_all(cx);
                            }
                            Err(err) => {
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Danger,
                                    message: format!("{err}"),
                                });
                                cx.notify();
                            }
                        }
                    });
                }));
            }
            InlineAction::CreateFolder { parent_dir } => {
                if entered_name.is_empty() {
                    self.notice = Some(ExplorerNotice {
                        kind: NoticeKind::Warning,
                        message: "Enter a folder name first.".to_string(),
                    });
                    cx.notify();
                    return;
                }
                self.crud_in_flight = true;
                self.inline_action = InlineAction::None;
                self.action_input.update(cx, |input, cx| input.clear(cx));
                window.focus(&self.focus_handle, cx);
                cx.notify();

                let parent_for_expand = parent_dir.clone();
                let display_name = entered_name.clone();
                self._crud_task = Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { create_dir_in(&root_dir, &parent_dir, &entered_name) })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        view.crud_in_flight = false;
                        match res {
                            Ok(created_dir) => {
                                view.expanded_dirs.insert(parent_for_expand);
                                view.expanded_dirs.insert(created_dir.clone());
                                view.selected_entry = Some((created_dir, true));
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Success,
                                    message: format!("Created folder '{display_name}'"),
                                });
                                view.refresh_all(cx);
                            }
                            Err(err) => {
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Danger,
                                    message: format!("{err}"),
                                });
                                cx.notify();
                            }
                        }
                    });
                }));
            }
            InlineAction::Rename { target } => {
                if entered_name.is_empty() {
                    self.notice = Some(ExplorerNotice {
                        kind: NoticeKind::Warning,
                        message: "Enter a new name first.".to_string(),
                    });
                    cx.notify();
                    return;
                }
                self.crud_in_flight = true;
                self.inline_action = InlineAction::None;
                self.action_input.update(cx, |input, cx| input.clear(cx));
                window.focus(&self.focus_handle, cx);
                cx.notify();

                let old_path = target.clone();
                let display_name = entered_name.clone();
                self._crud_task = Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { rename_entry_in(&root_dir, &target, &entered_name) })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        view.crud_in_flight = false;
                        match res {
                            Ok(new_path) => {
                                let was_dir = view
                                    .selected_entry
                                    .as_ref()
                                    .is_some_and(|(p, d)| *p == old_path && *d);
                                if view.expanded_dirs.remove(&old_path) {
                                    view.expanded_dirs.insert(new_path.clone());
                                }
                                view.selected_entry = Some((new_path.clone(), was_dir));
                                if view.selected_file.as_ref() == Some(&old_path) {
                                    view.selected_file = Some(new_path.clone());
                                }
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Success,
                                    message: format!("Renamed to '{display_name}'"),
                                });
                                view.refresh_all(cx);
                            }
                            Err(err) => {
                                view.notice = Some(ExplorerNotice {
                                    kind: NoticeKind::Danger,
                                    message: format!("{err}"),
                                });
                                cx.notify();
                            }
                        }
                    });
                }));
            }
            InlineAction::ConfirmDelete { target, .. } => {
                self.execute_confirmed_delete(target, window, cx);
            }
        }
    }

    fn execute_confirmed_delete(
        &mut self,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.crud_in_flight {
            return;
        }
        let root_dir = self.root_dir.clone();
        let target_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("entry")
            .to_string();
        let deleted_path = target.clone();
        self.crud_in_flight = true;
        self.inline_action = InlineAction::None;
        window.focus(&self.focus_handle, cx);
        cx.notify();

        self._crud_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { delete_entry_in(&root_dir, &target) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.crud_in_flight = false;
                match res {
                    Ok(()) => {
                        view.expanded_dirs.retain(|d| !d.starts_with(&deleted_path));
                        if view
                            .selected_entry
                            .as_ref()
                            .is_some_and(|(p, _)| p.starts_with(&deleted_path))
                        {
                            view.selected_entry = None;
                        }
                        if view
                            .selected_file
                            .as_ref()
                            .is_some_and(|p| p.starts_with(&deleted_path))
                        {
                            view.selected_file = None;
                            view.preview = None;
                        }
                        view.notice = Some(ExplorerNotice {
                            kind: NoticeKind::Success,
                            message: format!("Deleted '{target_name}'"),
                        });
                        view.refresh_all(cx);
                    }
                    Err(err) => {
                        view.notice = Some(ExplorerNotice {
                            kind: NoticeKind::Danger,
                            message: format!("{err}"),
                        });
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn open_row_context_menu(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_entry = Some((path.clone(), is_dir));
        let rel = self.relative_display(&path);
        let full = path.display().to_string();
        let create_parent = if is_dir {
            path.clone()
        } else {
            path.parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| self.root_dir.clone())
        };
        let can_modify = path != self.root_dir && !self.crud_in_flight;

        let mut items: Vec<Item> = Vec::new();
        let mut actions: Vec<Option<ExplorerContextAction>> = Vec::new();

        if is_dir {
            let expanded = self.expanded_dirs.contains(&path);
            items.push(
                Item::action(if expanded {
                    "Collapse Folder"
                } else {
                    "Expand Folder"
                })
                .with_icon(if expanded {
                    glyph::Folder
                } else {
                    glyph::FolderOpen
                }),
            );
            actions.push(Some(ExplorerContextAction::ToggleDir(path.clone())));

            items.push(Item::action("Open in Terminal").with_icon(glyph::Terminal));
            actions.push(Some(ExplorerContextAction::OpenInTerminal(path.clone())));
        } else {
            items.push(
                Item::action("Open in Editor")
                    .with_icon(glyph::ExternalLink)
                    .with_keystroke("↵"),
            );
            actions.push(Some(ExplorerContextAction::OpenInEditor(path.clone())));
        }

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("New File…").with_icon(glyph::FilePlus));
        actions.push(Some(ExplorerContextAction::NewFile(create_parent.clone())));

        items.push(Item::action("New Folder…").with_icon(glyph::FolderPlus));
        actions.push(Some(ExplorerContextAction::NewFolder(create_parent)));

        items.push(
            Item::action("Rename")
                .with_icon(glyph::Pencil)
                .with_keystroke("F2")
                .disabled(!can_modify),
        );
        actions.push(Some(ExplorerContextAction::Rename(path.clone())));

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("Copy Relative Path").with_icon(glyph::Copy));
        actions.push(Some(ExplorerContextAction::CopyRelativePath(rel.clone())));

        items.push(Item::action("Copy Full Path").with_icon(glyph::Copy));
        actions.push(Some(ExplorerContextAction::CopyFullPath(full)));

        items.push(Item::action("Ask Agent").with_icon(glyph::Bot));
        actions.push(Some(ExplorerContextAction::AskAgent(rel)));

        items.push(Item::Separator);
        actions.push(None);

        items.push(
            Item::action("Delete")
                .with_icon(glyph::Trash)
                .disabled(!can_modify),
        );
        actions.push(Some(ExplorerContextAction::Delete {
            target: path,
            is_dir,
        }));

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, chosen_path, window, cx| {
                let Some(&idx) = chosen_path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    ExplorerContextAction::OpenInEditor(p) => {
                        view.select_file(p.clone(), cx);
                        cx.emit(FileExplorerEvent::OpenInEditor(p));
                    }
                    ExplorerContextAction::ToggleDir(p) => {
                        view.toggle_dir(p, cx);
                    }
                    ExplorerContextAction::OpenInTerminal(p) => {
                        cx.emit(FileExplorerEvent::OpenTerminalInDir(p));
                    }
                    ExplorerContextAction::NewFile(parent) => {
                        view.begin_create_file_in(parent, window, cx);
                    }
                    ExplorerContextAction::NewFolder(parent) => {
                        view.begin_create_folder_in(parent, window, cx);
                    }
                    ExplorerContextAction::Rename(target) => {
                        view.begin_rename_target(target, window, cx);
                    }
                    ExplorerContextAction::CopyRelativePath(rel_path) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(rel_path));
                    }
                    ExplorerContextAction::CopyFullPath(full_path) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(full_path));
                    }
                    ExplorerContextAction::AskAgent(rel_path) => {
                        cx.emit(FileExplorerEvent::AskAgentAboutFile {
                            cwd: view.root_dir.clone(),
                            prompt: format!(
                                "Inspect `{rel_path}` and explain its structure and any potential improvements."
                            ),
                        });
                    }
                    ExplorerContextAction::Delete { target, is_dir } => {
                        view.begin_delete_target(target, is_dir, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn flatten_tree_rows(&self) -> Vec<TreeRow> {
        let mut out = Vec::new();
        self.collect_rows(&self.root_dir, 0, &mut out);
        out
    }

    fn collect_rows(&self, dir: &Path, depth: usize, out: &mut Vec<TreeRow>) {
        let Some(entries) = self.dir_cache.get(dir) else {
            return;
        };
        for entry in entries {
            let expanded = entry.is_dir && self.expanded_dirs.contains(&entry.path);
            out.push(TreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded {
                self.collect_rows(&entry.path, depth + 1, out);
            }
        }
    }

    fn fuzzy_matches(&self, query: &str) -> Vec<FuzzyRow> {
        let mut scored: Vec<(i32, &String)> = self
            .project_index
            .iter()
            .filter(|rel| {
                if self.show_hidden {
                    true
                } else {
                    !Path::new(rel.as_str()).components().any(|c| {
                        c.as_os_str()
                            .to_str()
                            .is_some_and(|s| s.starts_with('.'))
                    })
                }
            })
            .filter_map(|rel| fuzzy_score_path(rel, query).map(|score| (score, rel)))
            .collect();

        scored.sort_by(|(sa, pa), (sb, pb)| sb.cmp(sa).then_with(|| pa.cmp(pb)));

        scored
            .into_iter()
            .take(FUZZY_RESULT_LIMIT)
            .map(|(_, rel)| {
                let p = Path::new(rel.as_str());
                let file_name = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(rel.as_str())
                    .to_string();
                let parent_dir = p
                    .parent()
                    .and_then(|d| d.to_str())
                    .filter(|d| !d.is_empty())
                    .unwrap_or("")
                    .to_string();
                let extension = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase());
                FuzzyRow {
                    abs_path: self.root_dir.join(rel),
                    file_name,
                    parent_dir,
                    extension,
                }
            })
            .collect()
    }

    fn visible_rows(&self, filter_query: &str) -> Vec<VisibleRow> {
        if filter_query.is_empty() {
            self.flatten_tree_rows()
                .into_iter()
                .map(VisibleRow::Tree)
                .collect()
        } else {
            self.fuzzy_matches(filter_query)
                .into_iter()
                .map(VisibleRow::Fuzzy)
                .collect()
        }
    }

    fn navigate_list(&mut self, direction: Direction, cx: &mut Context<Self>) -> bool {
        let filter_query = self.filter_input.read(cx).value().trim().to_string();
        let rows = self.visible_rows(&filter_query);
        if rows.is_empty() {
            return false;
        }
        let current_idx = self.selected_entry.as_ref().and_then(|(sel_path, _)| {
            rows.iter().position(|r| r.path() == sel_path.as_path())
        });

        let nav_rows: Vec<tree::Row> = rows
            .iter()
            .map(|r| match r {
                VisibleRow::Tree(tr) => {
                    if tr.entry.is_dir {
                        tree::Row::branch(tr.depth, tr.expanded)
                    } else {
                        tree::Row::leaf(tr.depth)
                    }
                }
                VisibleRow::Fuzzy(_) => tree::Row::leaf(0),
            })
            .collect();

        let Some(action) = compute_tree_navigation(&nav_rows, current_idx, direction) else {
            return false;
        };

        match action {
            TreeNavAction::SelectRow(idx) => {
                if let Some(target) = rows.get(idx) {
                    let target_path = target.path().to_path_buf();
                    if target.is_dir() {
                        self.selected_entry = Some((target_path, true));
                        cx.notify();
                    } else {
                        self.select_file(target_path, cx);
                    }
                    self.tree_scroll.scroll_to_item(idx);
                    return true;
                }
            }
            TreeNavAction::ExpandDir(idx) => {
                if let Some(target) = rows.get(idx)
                    && target.is_dir()
                {
                    let dir = target.path().to_path_buf();
                    self.expand_dir(dir, cx);
                    self.tree_scroll.scroll_to_item(idx);
                    return true;
                }
            }
            TreeNavAction::CollapseDir(idx) => {
                if let Some(target) = rows.get(idx)
                    && target.is_dir()
                {
                    let dir = target.path().to_path_buf();
                    self.collapse_dir(dir, cx);
                    self.tree_scroll.scroll_to_item(idx);
                    return true;
                }
            }
        }
        false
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
        if event.keystroke.modifiers.platform || event.keystroke.modifiers.control {
            return;
        }
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                if !matches!(self.inline_action, InlineAction::None) {
                    self.cancel_inline_action(window, cx);
                    cx.stop_propagation();
                } else if self.notice.is_some() {
                    self.notice = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if !self.filter_input.read(cx).value().trim().is_empty()
                    || (self.sidebar_mode && self.show_sidebar_filter)
                {
                    self.filter_input.update(cx, |input, cx| input.clear(cx));
                    if self.sidebar_mode {
                        self.show_sidebar_filter = false;
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
            }
            "f2" => {
                if matches!(self.inline_action, InlineAction::None)
                    && self.can_modify_selected()
                    && !self.crud_in_flight
                {
                    self.begin_rename(window, cx);
                    cx.stop_propagation();
                }
            }
            "enter" => {
                if !matches!(self.inline_action, InlineAction::None) {
                    return;
                }
                if let Some((path, is_dir)) = self.selected_entry.clone() {
                    if is_dir {
                        self.toggle_dir(path, cx);
                    } else {
                        cx.emit(FileExplorerEvent::OpenInEditor(path));
                    }
                    cx.stop_propagation();
                } else if let Some(path) = self.selected_file.clone() {
                    cx.emit(FileExplorerEvent::OpenInEditor(path));
                    cx.stop_propagation();
                }
            }
            "up" | "down" | "left" | "right" => {
                if !matches!(self.inline_action, InlineAction::None) {
                    return;
                }
                let direction = match key {
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    _ => return,
                };
                if self.navigate_list(direction, cx) {
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn relative_display(&self, path: &Path) -> String {
        path.strip_prefix(&self.root_dir)
            .map(|p| {
                let s = p.display().to_string();
                if s.is_empty() {
                    ".".to_string()
                } else {
                    s
                }
            })
            .unwrap_or_else(|_| path.display().to_string())
    }
}

/// Returns all strict ancestor directories between `root_dir` (exclusive) and `target_path`
/// (exclusive), ordered top-down from shallowest child of `root_dir` to `target_path.parent()`.
///
/// Returns an empty vector when `target_path` is outside `root_dir`, equal to `root_dir`, or a
/// direct child of `root_dir`.
fn ancestor_dirs_between(root_dir: &Path, target_path: &Path) -> Vec<PathBuf> {
    if target_path == root_dir || target_path.strip_prefix(root_dir).is_err() {
        return Vec::new();
    }
    let mut ancestors = Vec::new();
    let mut current = target_path.parent();
    while let Some(dir) = current {
        if dir == root_dir || dir.strip_prefix(root_dir).is_err() {
            break;
        }
        ancestors.push(dir.to_path_buf());
        current = dir.parent();
    }
    ancestors.reverse();
    ancestors
}

/// Computes keyboard navigation intent for a flattened Bezel tree using `bezel::ui::tree::step`,
/// guarding against stepping right from an expanded empty directory into a sibling.
fn compute_tree_navigation(
    rows: &[tree::Row],
    current_idx: Option<usize>,
    direction: Direction,
) -> Option<TreeNavAction> {
    if rows.is_empty() {
        return None;
    }
    let Some(cursor) = current_idx.filter(|&i| i < rows.len()) else {
        return match direction {
            Direction::Down | Direction::Right => Some(TreeNavAction::SelectRow(0)),
            Direction::Up | Direction::Left => Some(TreeNavAction::SelectRow(rows.len() - 1)),
        };
    };

    let current = rows[cursor];
    if direction == Direction::Right && current.expanded == Some(true) {
        let has_first_child = rows
            .get(cursor + 1)
            .is_some_and(|next| next.depth > current.depth);
        if !has_first_child {
            return None;
        }
    }

    match tree::step(rows, cursor, direction)? {
        Move::To(idx) => Some(TreeNavAction::SelectRow(idx)),
        Move::Expand(idx) => Some(TreeNavAction::ExpandDir(idx)),
        Move::Collapse(idx) => Some(TreeNavAction::CollapseDir(idx)),
    }
}

fn syntax_kind_to_highlight(kind: SyntaxKind) -> Option<HighlightKind> {
    match kind {
        SyntaxKind::Plain => None,
        SyntaxKind::Keyword => Some(HighlightKind::Keyword),
        SyntaxKind::TypeName => Some(HighlightKind::TypeName),
        SyntaxKind::StringLit => Some(HighlightKind::String),
        SyntaxKind::Comment => Some(HighlightKind::Comment),
        SyntaxKind::Number => Some(HighlightKind::Number),
        SyntaxKind::Function => Some(HighlightKind::Function),
        SyntaxKind::Macro => Some(HighlightKind::MacroName),
    }
}

fn build_cached_preview(preview: FilePreview) -> CachedPreview {
    match preview {
        FilePreview::Binary { size_bytes } => CachedPreview::Binary { size_bytes },
        FilePreview::Text {
            content,
            language,
            line_count,
            truncated,
            ..
        } => {
            if language == "markdown" {
                CachedPreview::Markdown {
                    content,
                    line_count,
                    truncated,
                }
            } else {
                let (lines, display_capped) = build_cached_code_lines(&content, &language);
                CachedPreview::Code {
                    lines,
                    line_count,
                    truncated,
                    display_capped,
                }
            }
        }
    }
}

/// Computes per-line syntax highlight spans once on preview load using `bezel_syntax::highlight`,
/// falling back to `term_core::tokenize_code_line` for languages without a compiled tree-sitter grammar.
fn build_cached_code_lines(content: &str, language: &str) -> (Vec<CachedCodeLine>, bool) {
    let mut line_ranges: Vec<Range<usize>> = Vec::new();
    let mut offset = 0usize;
    let mut display_capped = false;

    for raw_line in content.split('\n') {
        if line_ranges.len() >= MAX_PREVIEW_RENDER_LINES {
            display_capped = true;
            break;
        }
        let line_len = raw_line.strip_suffix('\r').unwrap_or(raw_line).len();
        line_ranges.push(offset..(offset + line_len));
        offset += raw_line.len() + 1;
    }

    let bounded_end = line_ranges.last().map(|r| r.end).unwrap_or(0).min(content.len());
    let bounded_slice = &content[..bounded_end];

    if let Some(doc_spans) =
        bezel_syntax::highlight(bounded_slice, language).filter(|spans| !spans.is_empty())
    {
        let mut lines = Vec::with_capacity(line_ranges.len());
        let mut span_cursor = 0usize;

        for line_range in line_ranges {
            while span_cursor < doc_spans.len() && doc_spans[span_cursor].0.end <= line_range.start
            {
                span_cursor += 1;
            }
            let line_text = &bounded_slice[line_range.clone()];
            let mut spans = Vec::new();
            let mut i = span_cursor;
            while i < doc_spans.len() {
                let (ref range, kind) = doc_spans[i];
                if range.start >= line_range.end {
                    break;
                }
                let start = range.start.max(line_range.start) - line_range.start;
                let end = range.end.min(line_range.end) - line_range.start;
                if start < end
                    && line_text.is_char_boundary(start)
                    && line_text.is_char_boundary(end)
                {
                    spans.push((start..end, kind));
                }
                i += 1;
            }
            lines.push(CachedCodeLine {
                text: SharedString::from(line_text.to_string()),
                spans,
            });
        }
        return (lines, display_capped);
    }

    // Fallback: tokenize each line once with `term_core::tokenize_code_line` mapped to `HighlightKind`.
    let lines = line_ranges
        .into_iter()
        .map(|line_range| {
            let line_text = &bounded_slice[line_range];
            if line_text.is_empty() {
                return CachedCodeLine {
                    text: SharedString::from(""),
                    spans: Vec::new(),
                };
            }
            let tokens = tokenize_code_line(line_text, language);
            let mut full = String::with_capacity(line_text.len());
            let mut spans = Vec::new();
            for token in tokens {
                let start = full.len();
                full.push_str(&token.text);
                let end = full.len();
                if start < end
                    && let Some(kind) = syntax_kind_to_highlight(token.kind)
                {
                    spans.push((start..end, kind));
                }
            }
            CachedCodeLine {
                text: SharedString::from(full),
                spans,
            }
        })
        .collect();

    (lines, display_capped)
}

fn render_cached_code_line(line: &CachedCodeLine, bt: &BezelTheme) -> AnyElement {
    if line.text.is_empty() {
        return div().h(px(17.0)).child(" ").into_any_element();
    }
    if line.spans.is_empty() {
        return div().child(line.text.clone()).into_any_element();
    }
    let highlights: Vec<(Range<usize>, HighlightStyle)> = line
        .spans
        .iter()
        .map(|(range, kind)| {
            (
                range.clone(),
                HighlightStyle {
                    color: Some(bt.syntax.color(*kind)),
                    ..Default::default()
                },
            )
        })
        .collect();

    StyledText::new(line.text.clone())
        .with_highlights(highlights)
        .into_any_element()
}

fn file_glyph_for_entry(name: &str, ext: Option<&str>) -> &'static [u8] {
    let lower_name = name.to_ascii_lowercase();
    if matches!(
        lower_name.as_str(),
        "makefile"
            | "dockerfile"
            | "justfile"
            | ".gitignore"
            | ".dockerignore"
            | ".editorconfig"
            | "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
    ) || lower_name.starts_with(".env")
    {
        return glyph::Settings;
    }

    match ext {
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "pyi" | "go" | "c" | "h"
            | "cpp" | "cc" | "cxx" | "hpp" | "swift" | "kt" | "kts" | "java" | "rb" | "php"
            | "zig" | "lua" | "cs" | "dart" | "ex" | "exs" | "hs" | "ml" | "scala" | "vue"
            | "svelte" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "wgsl" | "glsl"
            | "metal" | "xml",
        ) => glyph::FileCode,
        Some("json" | "jsonc" | "jsonl" | "geojson") => glyph::FileBraces,
        Some("md" | "mdx" | "txt" | "rst" | "adoc" | "org" | "log" | "csv" | "tsv") => {
            glyph::FileText
        }
        Some(
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "tiff" | "avif"
            | "heic",
        ) => glyph::Image,
        Some("sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "bat" | "cmd" | "nu") => {
            glyph::Terminal
        }
        Some("toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env" | "properties" | "plist") => {
            glyph::Settings
        }
        Some("sql" | "db" | "sqlite" | "sqlite3" | "prisma" | "graphql" | "gql") => {
            glyph::Database
        }
        _ => glyph::File,
    }
}

fn bezel_glyph(svg_bytes: &'static [u8], size: Pixels, color: Hsla) -> gpui::Svg {
    bicons::icon(svg_bytes).size(size).text_color(color)
}

fn header_icon_btn(
    id: impl Into<ElementId>,
    svg_bytes: &'static [u8],
    tooltip: &'static str,
    active: bool,
    disabled: bool,
    bt: &BezelTheme,
) -> Stateful<gpui::Div> {
    let icon_color = if active { bt.text } else { bt.text_muted };
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    div()
        .id(id)
        .flex_none()
        .size(px(20.0))
        .rounded(px(BezelTheme::control_radius()))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |el| el.bg(active_bg))
        .when(disabled, |el| el.opacity(0.4))
        .when(!disabled, |el| {
            el.cursor_pointer().hover(move |s| s.bg(hover_bg))
        })
        .tooltip(move |window, cx| Tooltip::text(tooltip, window, cx))
        .child(bezel_glyph(svg_bytes, px(12.5), icon_color))
}

impl Render for FileExplorerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let font_mono = ui_font_mono(&bt);
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let is_focused = self.focus_handle.is_focused(window);
        let filter_query = self.filter_input.read(cx).value().trim().to_string();
        let is_fuzzy_mode = !filter_query.is_empty();
        let rows = self.visible_rows(&filter_query);
        let row_count = rows.len();

        let root_name = self
            .root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Workspace")
            .to_string();

        let hover_bg = bt.element_hover;
        let list_elements: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(idx, row)| match row {
                VisibleRow::Tree(tree_row) => {
                    let path = tree_row.entry.path.clone();
                    let path_for_ctx = path.clone();
                    let is_dir = tree_row.entry.is_dir;
                    let is_cursor = self
                        .selected_entry
                        .as_ref()
                        .is_some_and(|(p, _)| p == &path);
                    let is_selected =
                        is_cursor || (!is_dir && self.selected_file.as_ref() == Some(&path));
                    let selection = Selection::new(is_selected, is_focused);

                    let b_row = if is_dir {
                        tree::Row::branch(tree_row.depth, tree_row.expanded)
                    } else {
                        tree::Row::leaf(tree_row.depth)
                    };

                    let git_badge = self.git_status.badge_for(&path, is_dir);
                    let entry_glyph = if is_dir {
                        if tree_row.expanded {
                            glyph::FolderOpen
                        } else {
                            glyph::Folder
                        }
                    } else {
                        file_glyph_for_entry(
                            &tree_row.entry.name,
                            tree_row.entry.extension.as_deref(),
                        )
                    };

                    let icon_color = if let Some(badge) = git_badge {
                        badge.color(&bt)
                    } else if is_dir {
                        bt.text_muted
                    } else if is_selected {
                        bt.text
                    } else {
                        bt.text_faint
                    };

                    let label_color = if let Some(badge) = git_badge {
                        badge.color(&bt)
                    } else if is_selected {
                        bt.text
                    } else {
                        bt.text_muted
                    };

                    tree::tree_row(&bt, &b_row, selection, is_cursor && !is_selected)
                        .id(SharedString::from(format!("fe-row-{pane_key}-{idx}")))
                        .gap(px(5.0))
                        .when(!is_selected && !is_cursor, |el| {
                            el.hover(move |s| s.bg(hover_bg))
                        })
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            let is_double = match event {
                                ClickEvent::Mouse(mouse) => {
                                    mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                                }
                                _ => false,
                            };
                            window.focus(&this.focus_handle, cx);
                            if is_dir {
                                this.toggle_dir(path.clone(), cx);
                            } else {
                                this.select_file(path.clone(), cx);
                                if this.sidebar_mode || is_double {
                                    cx.emit(FileExplorerEvent::OpenInEditor(path.clone()));
                                }
                            }
                            cx.stop_propagation();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.open_row_context_menu(
                                    path_for_ctx.clone(),
                                    is_dir,
                                    event.position,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        )
                        .child(bezel_glyph(entry_glyph, px(13.0), icon_color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(font_sans.clone())
                                .text_size(px(12.0))
                                .font_weight(if is_selected || is_dir {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(label_color)
                                .child(tree_row.entry.name),
                        )
                        .when_some(git_badge, |el, badge| {
                            el.child(
                                div()
                                    .flex_none()
                                    .pl(px(4.0))
                                    .font_family(font_mono.clone())
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(badge.color(&bt))
                                    .child(badge.label()),
                            )
                        })
                        .into_any_element()
                }
                VisibleRow::Fuzzy(fuzzy_row) => {
                    let abs_path = fuzzy_row.abs_path.clone();
                    let path_for_ctx = abs_path.clone();
                    let is_selected = self.selected_file.as_ref() == Some(&abs_path)
                        || self
                            .selected_entry
                            .as_ref()
                            .is_some_and(|(p, _)| p == &abs_path);
                    let selection = Selection::new(is_selected, is_focused);
                    let git_badge = self.git_status.badge_for(&abs_path, false);
                    let entry_glyph = file_glyph_for_entry(
                        &fuzzy_row.file_name,
                        fuzzy_row.extension.as_deref(),
                    );
                    let name_color = if let Some(badge) = git_badge {
                        badge.color(&bt)
                    } else if is_selected {
                        bt.text
                    } else {
                        bt.text_muted
                    };

                    div()
                        .id(SharedString::from(format!("fe-fuzzy-{pane_key}-{idx}")))
                        .mx(px(4.0))
                        .px(px(8.0))
                        .py(px(4.5))
                        .rounded(px(BezelTheme::control_radius()))
                        .when_some(selection.fill(&bt), |el, fill| {
                            el.bg(fill).shadow(selection.shadows())
                        })
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(6.5))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            let is_double = match event {
                                ClickEvent::Mouse(mouse) => {
                                    mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                                }
                                _ => false,
                            };
                            window.focus(&this.focus_handle, cx);
                            this.select_file(abs_path.clone(), cx);
                            if this.sidebar_mode || is_double {
                                cx.emit(FileExplorerEvent::OpenInEditor(abs_path.clone()));
                            }
                            cx.stop_propagation();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.open_row_context_menu(
                                    path_for_ctx.clone(),
                                    false,
                                    event.position,
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        )
                        .child(bezel_glyph(
                            entry_glyph,
                            px(13.0),
                            git_badge.map(|b| b.color(&bt)).unwrap_or(bt.text_muted),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .font_family(font_sans.clone())
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(name_color)
                                        .child(fuzzy_row.file_name),
                                )
                                .when(!fuzzy_row.parent_dir.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .font_family(font_sans.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_faint)
                                            .child(fuzzy_row.parent_dir),
                                    )
                                }),
                        )
                        .when_some(git_badge, |el, badge| {
                            el.child(
                                div()
                                    .flex_none()
                                    .font_family(font_mono.clone())
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(badge.color(&bt))
                                    .child(badge.label()),
                            )
                        })
                        .into_any_element()
                }
            })
            .collect();

        // Inline CRUD prompt / Two-Step Safe Delete Confirmation
        let inline_action_panel: Option<AnyElement> = match &self.inline_action {
            InlineAction::None => None,
            InlineAction::CreateFile { parent_dir }
            | InlineAction::CreateFolder { parent_dir } => {
                let is_folder = matches!(self.inline_action, InlineAction::CreateFolder { .. });
                let parent_rel = self.relative_display(parent_dir);
                let title = if is_folder {
                    format!("New folder in {parent_rel}")
                } else {
                    format!("New file in {parent_rel}")
                };
                Some(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(7.0))
                        .bg(bt.surface)
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(title),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.ring)
                                        .flex()
                                        .items_center()
                                        .child(self.action_input.clone()),
                                )
                                .child(
                                    bt.button("Create", ButtonStyle::Prominent, None)
                                        .id(("fe-action-submit", pane_key))
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .text_size(px(11.5))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_inline_action(window, cx);
                                        })),
                                )
                                .child(
                                    header_icon_btn(
                                        ("fe-action-cancel", pane_key),
                                        glyph::X,
                                        "Cancel (Esc)",
                                        false,
                                        false,
                                        &bt,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_inline_action(window, cx);
                                    })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            InlineAction::Rename { target } => {
                let target_rel = self.relative_display(target);
                Some(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(7.0))
                        .bg(bt.surface)
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(format!("Rename {target_rel}")),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.ring)
                                        .flex()
                                        .items_center()
                                        .child(self.action_input.clone()),
                                )
                                .child(
                                    bt.button("Rename", ButtonStyle::Prominent, None)
                                        .id(("fe-rename-save", pane_key))
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .text_size(px(11.5))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_inline_action(window, cx);
                                        })),
                                )
                                .child(
                                    header_icon_btn(
                                        ("fe-rename-cancel", pane_key),
                                        glyph::X,
                                        "Cancel (Esc)",
                                        false,
                                        false,
                                        &bt,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_inline_action(window, cx);
                                    })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            InlineAction::ConfirmDelete { target, is_dir } => {
                let target_name = target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("entry")
                    .to_string();
                let target_clone = target.clone();
                let kind_label = if *is_dir { "folder" } else { "file" };

                Some(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(7.0))
                        .bg(bt.danger.opacity(0.08))
                        .border_b_1()
                        .border_color(bt.danger.opacity(0.24))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.danger_muted)
                                .truncate()
                                .child(format!("Delete {kind_label} '{target_name}'?")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bt.button("Delete", ButtonStyle::Destructive, None)
                                        .id(("fe-delete-confirm", pane_key))
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .text_size(px(11.5))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.execute_confirmed_delete(
                                                target_clone.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    bt.ghost(("fe-delete-cancel", pane_key))
                                        .h(px(24.0))
                                        .px(px(8.0))
                                        .text_size(px(11.5))
                                        .text_color(bt.text_muted)
                                        .child("Cancel")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_inline_action(window, cx);
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
        };

        let notice_banner: Option<AnyElement> = self.notice.as_ref().map(|notice| {
            let dismiss_btn = header_icon_btn(
                ("fe-dismiss-notice", pane_key),
                glyph::X,
                "Dismiss",
                false,
                false,
                &bt,
            )
            .ml_auto()
            .on_click(cx.listener(|this, _, _, cx| {
                this.notice = None;
                cx.notify();
            }));

            let strip = match notice.kind {
                NoticeKind::Danger => bt
                    .error_strip(notice.message.clone())
                    .mt(px(0.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .items_center()
                    .child(dismiss_btn),
                NoticeKind::Warning => bt
                    .warning_strip(notice.message.clone())
                    .mt(px(0.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .items_center()
                    .child(dismiss_btn),
                NoticeKind::Success => div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(BezelTheme::surface_radius()))
                    .border_1()
                    .border_color(bt.success.opacity(0.24))
                    .bg(bt.success.opacity(0.08))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.success_muted)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(bezel_glyph(glyph::Check, px(13.0), bt.success))
                    .child(div().flex_1().min_w_0().truncate().child(notice.message.clone()))
                    .child(dismiss_btn),
            };

            div()
                .w_full()
                .flex_shrink_0()
                .px(px(6.0))
                .pt(px(5.0))
                .child(strip)
                .into_any_element()
        });

        let effective_preview_layout = match self.preview_layout {
            PreviewLayout::Side if !self.width_tier.allows_side_preview() => PreviewLayout::Bottom,
            other => other,
        };
        let compact_preview_header = self
            .width_tier
            .compact_preview_header(effective_preview_layout == PreviewLayout::Side && self.show_tree);

        let preview_body: AnyElement = match (&self.selected_file, &self.preview) {
            (Some(selected_path), Some(Ok(cached))) => match cached {
                CachedPreview::Binary { size_bytes } => {
                    let name = selected_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Binary file");
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(bt.empty_state(
                            glyph::File,
                            name.to_string(),
                            format!("Binary file ({size_bytes} bytes) — preview unavailable."),
                        ))
                        .into_any_element()
                }
                CachedPreview::Markdown {
                    content,
                    line_count,
                    truncated,
                } => {
                    let preview_header = self.render_preview_header(
                        selected_path,
                        *line_count,
                        *truncated,
                        compact_preview_header,
                        pane_key,
                        &bt,
                        &font_mono,
                        cx,
                    );
                    let content_el = div()
                        .id(("fe-preview-scroll", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(14.0))
                        .child(MarkdownView::new(pane_key, content.clone()));

                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(preview_header)
                        .child(
                            scroll::Viewport::new(
                                format!("fe-preview-vp-{pane_key}"),
                                content_el,
                                Axis::Vertical,
                            )
                            .fill()
                            .track_scroll(&self.preview_scroll),
                        )
                        .into_any_element()
                }
                CachedPreview::Code {
                    lines,
                    line_count,
                    truncated,
                    display_capped,
                } => {
                    let preview_header = self.render_preview_header(
                        selected_path,
                        *line_count,
                        *truncated,
                        compact_preview_header,
                        pane_key,
                        &bt,
                        &font_mono,
                        cx,
                    );

                    let rendered_lines: Vec<AnyElement> = lines
                        .iter()
                        .enumerate()
                        .map(|(i, cached_line)| {
                            div()
                                .w_full()
                                .px(px(8.0))
                                .py(px(1.0))
                                .flex()
                                .items_start()
                                .gap(px(10.0))
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .child(
                                    div()
                                        .w(px(34.0))
                                        .flex_shrink_0()
                                        .text_right()
                                        .text_color(bt.text_faint)
                                        .child(format!("{}", i + 1)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(bt.text)
                                        .child(render_cached_code_line(cached_line, &bt)),
                                )
                                .into_any_element()
                        })
                        .collect();

                    let code_scroller = div()
                        .id(("fe-preview-scroll", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .children(rendered_lines)
                        .when(*display_capped || *truncated, |el| {
                            el.child(
                                div()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child(
                                        "Preview truncated — double-click or press Edit to view the full file in Code Editor.",
                                    ),
                            )
                        });

                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .size_full()
                        .flex()
                        .flex_col()
                        .child(preview_header)
                        .child(
                            scroll::Viewport::new(
                                format!("fe-preview-vp-{pane_key}"),
                                code_scroller,
                                Axis::Vertical,
                            )
                            .fill()
                            .track_scroll(&self.preview_scroll),
                        )
                        .into_any_element()
                }
            },
            (Some(_), Some(Err(err))) => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(glyph::File, "Unable to read file", err.clone()))
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::FolderTree,
                    "Select a file to preview",
                    "Click to preview, or double-click / press Enter to open in Code Editor.",
                ))
                .into_any_element(),
        };

        let filter_visible = !self.sidebar_mode || self.show_sidebar_filter || is_fuzzy_mode;
        let header: AnyElement = if self.sidebar_mode {
            let changed_count = self.git_status.files.len();
            let uppercase_root = root_name.to_uppercase();
            let filter_active = self.show_sidebar_filter || is_fuzzy_mode;

            div()
                .w_full()
                .h(px(28.0))
                .flex_shrink_0()
                .px(px(10.0))
                .bg(bt.surface)
                .border_b_1()
                .border_color(bt.border_faint)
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
                        .gap(px(6.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(font_sans.clone())
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text_muted)
                                .child(uppercase_root),
                        )
                        .when(changed_count > 0, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(4.5))
                                    .py(px(0.5))
                                    .rounded(px(4.0))
                                    .bg(bt.warning.opacity(0.14))
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.warning)
                                    .child(changed_count.to_string()),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(1.5))
                        .child(
                            header_icon_btn(
                                ("fe-sb-new-file", pane_key),
                                glyph::FilePlus,
                                "New File",
                                false,
                                self.crud_in_flight,
                                &bt,
                            )
                            .when(!self.crud_in_flight, |el| {
                                el.on_click(cx.listener(|this, _, window, cx| {
                                    this.begin_create_file(window, cx);
                                }))
                            }),
                        )
                        .child(
                            header_icon_btn(
                                ("fe-sb-new-folder", pane_key),
                                glyph::FolderPlus,
                                "New Folder",
                                false,
                                self.crud_in_flight,
                                &bt,
                            )
                            .when(!self.crud_in_flight, |el| {
                                el.on_click(cx.listener(|this, _, window, cx| {
                                    this.begin_create_folder(window, cx);
                                }))
                            }),
                        )
                        .child(
                            header_icon_btn(
                                ("fe-sb-collapse-all", pane_key),
                                glyph::ChevronsDownUp,
                                "Collapse Folders in Explorer",
                                false,
                                false,
                                &bt,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.collapse_all_dirs(cx);
                            })),
                        )
                        .child(
                            header_icon_btn(
                                ("fe-sb-refresh", pane_key),
                                glyph::RefreshCw,
                                "Refresh Explorer",
                                false,
                                false,
                                &bt,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_all(cx);
                            })),
                        )
                        .child(
                            header_icon_btn(
                                ("fe-sb-filter", pane_key),
                                glyph::Search,
                                if filter_active {
                                    "Hide Filter"
                                } else {
                                    "Filter Files"
                                },
                                filter_active,
                                false,
                                &bt,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                let has_query =
                                    !this.filter_input.read(cx).value().trim().is_empty();
                                if this.show_sidebar_filter || has_query {
                                    this.show_sidebar_filter = false;
                                    this.filter_input.update(cx, |input, cx| input.clear(cx));
                                    window.focus(&this.focus_handle, cx);
                                } else {
                                    this.show_sidebar_filter = true;
                                    this.filter_input.update(cx, |input, cx| {
                                        input.focus(window, cx);
                                    });
                                }
                                cx.notify();
                            })),
                        ),
                )
                .into_any_element()
        } else {
            let header_actions = div()
                .flex()
                .items_center()
                .gap(px(1.5))
                .child(
                    header_icon_btn(
                        ("fe-new-file", pane_key),
                        glyph::FilePlus,
                        "New File",
                        false,
                        self.crud_in_flight,
                        &bt,
                    )
                    .when(!self.crud_in_flight, |el| {
                        el.on_click(cx.listener(|this, _, window, cx| {
                            this.begin_create_file(window, cx);
                        }))
                    }),
                )
                .child(
                    header_icon_btn(
                        ("fe-new-folder", pane_key),
                        glyph::FolderPlus,
                        "New Folder",
                        false,
                        self.crud_in_flight,
                        &bt,
                    )
                    .when(!self.crud_in_flight, |el| {
                        el.on_click(cx.listener(|this, _, window, cx| {
                            this.begin_create_folder(window, cx);
                        }))
                    }),
                )
                .child(
                    header_icon_btn(
                        ("fe-refresh", pane_key),
                        glyph::RefreshCw,
                        "Refresh Explorer",
                        false,
                        false,
                        &bt,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_all(cx);
                    })),
                )
                .child(
                    header_icon_btn(
                        ("fe-toggle-hidden", pane_key),
                        if self.show_hidden {
                            glyph::Eye
                        } else {
                            glyph::EyeOff
                        },
                        if self.show_hidden {
                            "Hide Dotfiles"
                        } else {
                            "Show Hidden Dotfiles"
                        },
                        self.show_hidden,
                        false,
                        &bt,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(FileExplorerEvent::SetHiddenFiles(this.root_dir.clone(), !this.show_hidden));
                    })),
                )
                .when(effective_preview_layout == PreviewLayout::Side, |cluster| {
                    cluster.child(
                        header_icon_btn(
                            ("fe-toggle-tree", pane_key),
                            glyph::PanelLeft,
                            "Toggle File Tree",
                            self.show_tree,
                            false,
                            &bt,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_tree = !this.show_tree;
                            cx.notify();
                        })),
                    )
                })
                .child(
                    header_icon_btn(
                        ("fe-toggle-layout", pane_key),
                        effective_preview_layout.glyph(),
                        effective_preview_layout.tooltip(),
                        effective_preview_layout != PreviewLayout::Hidden,
                        false,
                        &bt,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_layout = this.preview_layout.next_split();
                        if this.preview_layout != PreviewLayout::Side {
                            this.show_tree = true;
                        }
                        cx.notify();
                    })),
                );

            PaneHeader::new()
                .left_child(bezel_glyph(glyph::FolderTree, px(13.5), bt.text_muted))
                .left_child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .min_w_0()
                        .truncate()
                        .child(root_name),
                )
                .right_child(header_actions)
                .into_any_element()
        };

        // Single sleek filter row (~36px vertical space reclaimed)
        let filter_bar = div()
            .w_full()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .child(
                div()
                    .w_full()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(bezel_glyph(glyph::Search, px(12.0), bt.text_faint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.filter_input.clone()),
                    )
                    .when(is_fuzzy_mode, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(bt.element_active)
                                .font_family(font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_muted)
                                .child(if self.index_loading {
                                    "…".to_string()
                                } else {
                                    format!("{row_count}")
                                }),
                        )
                        .child(
                            header_icon_btn(
                                ("fe-clear-filter", pane_key),
                                glyph::X,
                                "Clear Filter",
                                false,
                                false,
                                &bt,
                            )
                            .size(px(18.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.filter_input.update(cx, |input, cx| input.clear(cx));
                                cx.notify();
                            })),
                        )
                    }),
            );

        let tree_scroll_content = tree::tree()
            .id(("fe-tree-scroll", pane_key))
            .flex_1()
            .min_h_0()
            .py(px(4.0))
            .gap(px(1.0))
            .when(list_elements.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(12.0))
                        .py(px(16.0))
                        .text_size(px(11.5))
                        .text_color(bt.text_faint)
                        .child(if is_fuzzy_mode {
                            if self.index_loading {
                                "Indexing workspace files..."
                            } else {
                                "No files match filter."
                            }
                        } else {
                            "Folder is empty."
                        }),
                )
            })
            .children(list_elements);

        let tree_pane = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .when(filter_visible, |el| el.child(filter_bar))
            .when_some(inline_action_panel, |el, panel| el.child(panel))
            .when_some(notice_banner, |el, banner| el.child(banner))
            .child(
                scroll::Viewport::new(
                    format!("fe-tree-vp-{pane_key}"),
                    tree_scroll_content,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.tree_scroll),
            );

        let body: AnyElement = if self.sidebar_mode {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(tree_pane)
                .into_any_element()
        } else {
            match effective_preview_layout {
                PreviewLayout::Hidden => div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(tree_pane)
                    .into_any_element(),
            PreviewLayout::Bottom => {
                if self.selected_file.is_some() {
                    let ratio = self
                        .bottom_split_ratio
                        .clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                    let drag_view = cx.entity().clone();
                    let handle = bt
                        .split_handle(
                            Axis::Vertical,
                            SplitStyle::Line {
                                dragging: self.split_dragging,
                            },
                        )
                        .id(("fe-split-handle-v", pane_key))
                        .on_drag(
                            ExplorerSplitDrag {
                                pane_key,
                                axis: Axis::Vertical,
                            },
                            move |_, _, _, cx| {
                                drag_view.update(cx, |this, cx| {
                                    this.split_dragging = true;
                                    cx.notify();
                                });
                                cx.new(|_| Empty)
                            },
                        )
                        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                            let is_double = match event {
                                ClickEvent::Mouse(mouse) => {
                                    mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                                }
                                _ => false,
                            };
                            if is_double {
                                this.bottom_split_ratio = DEFAULT_BOTTOM_SPLIT_RATIO;
                                cx.notify();
                            }
                        }));

                    div()
                        .id(("fe-split-v", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .on_drag_move(cx.listener(
                            move |this, event: &DragMoveEvent<ExplorerSplitDrag>, _, cx| {
                                let drag = event.drag(cx);
                                if drag.pane_key != pane_key || drag.axis != Axis::Vertical {
                                    return;
                                }
                                this.bottom_split_ratio = axis_fraction(
                                    event.event.position,
                                    event.bounds,
                                    Axis::Vertical,
                                    MIN_SPLIT_RATIO,
                                );
                                cx.notify();
                            },
                        ))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if std::mem::take(&mut this.split_dragging) {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if std::mem::take(&mut this.split_dragging) {
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .flex_grow(ratio)
                                .flex_shrink(1.0)
                                .flex_basis(px(0.0))
                                .w_full()
                                .min_h(px(100.0))
                                .overflow_hidden()
                                .child(tree_pane),
                        )
                        .child(handle)
                        .child(
                            div()
                                .flex_grow(1.0 - ratio)
                                .flex_shrink(1.0)
                                .flex_basis(px(0.0))
                                .w_full()
                                .min_h(px(120.0))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(preview_body),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(tree_pane)
                        .into_any_element()
                }
            }
            PreviewLayout::Side => {
                if !self.show_tree {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(preview_body)
                        .into_any_element()
                } else {
                    let ratio = self
                        .side_split_ratio
                        .clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                    let drag_view = cx.entity().clone();
                    let handle = bt
                        .split_handle(
                            Axis::Horizontal,
                            SplitStyle::Line {
                                dragging: self.split_dragging,
                            },
                        )
                        .id(("fe-split-handle-h", pane_key))
                        .on_drag(
                            ExplorerSplitDrag {
                                pane_key,
                                axis: Axis::Horizontal,
                            },
                            move |_, _, _, cx| {
                                drag_view.update(cx, |this, cx| {
                                    this.split_dragging = true;
                                    cx.notify();
                                });
                                cx.new(|_| Empty)
                            },
                        )
                        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                            let is_double = match event {
                                ClickEvent::Mouse(mouse) => {
                                    mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                                }
                                _ => false,
                            };
                            if is_double {
                                this.side_split_ratio = DEFAULT_SIDE_SPLIT_RATIO;
                                cx.notify();
                            }
                        }));

                    div()
                        .id(("fe-split-h", pane_key))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_row()
                        .on_drag_move(cx.listener(
                            move |this, event: &DragMoveEvent<ExplorerSplitDrag>, _, cx| {
                                let drag = event.drag(cx);
                                if drag.pane_key != pane_key || drag.axis != Axis::Horizontal {
                                    return;
                                }
                                this.side_split_ratio = axis_fraction(
                                    event.event.position,
                                    event.bounds,
                                    Axis::Horizontal,
                                    MIN_SPLIT_RATIO,
                                );
                                cx.notify();
                            },
                        ))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if std::mem::take(&mut this.split_dragging) {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if std::mem::take(&mut this.split_dragging) {
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .flex_grow(ratio)
                                .flex_shrink(1.0)
                                .flex_basis(px(0.0))
                                .h_full()
                                .min_w(px(140.0))
                                .overflow_hidden()
                                .child(tree_pane),
                        )
                        .child(handle)
                        .child(
                            div()
                                .flex_grow(1.0 - ratio)
                                .flex_shrink(1.0)
                                .flex_basis(px(0.0))
                                .h_full()
                                .min_w(px(160.0))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(preview_body),
                        )
                        .into_any_element()
                }
            }
            }
        };

        let context_menu_el = self.context_menu.render(
            format!("fe-context-menu-{pane_key}"),
            |view| &mut view.context_menu,
            window,
            cx,
        );

        let root_bg = if self.sidebar_mode { bt.surface } else { bt.bg };
        let inner = div()
            .id(("file-explorer-view", pane_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(root_bg)
            .font_family(font_sans)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    cx.emit(FileExplorerEvent::Focused(this.pane_id));
                }),
            )
            .child(header)
            .child(body)
            .children(context_menu_el);

        if self.sidebar_mode {
            return div().size_full().child(inner);
        }

        let observed_width_tier = Rc::clone(&self.observed_width_tier);
        let weak_self = cx.entity().downgrade();

        div()
            .size_full()
            .on_children_prepainted(move |bounds, _window, cx| {
                if let Some(first) = bounds.first() {
                    let tier = ExplorerWidthTier::from_width(f32::from(first.size.width));
                    let prev = observed_width_tier.replace(tier);
                    if tier != prev {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.set_width_tier(tier, cx);
                            });
                        });
                    }
                }
            })
            .child(inner)
    }
}

impl FileExplorerView {
    fn set_width_tier(&mut self, tier: ExplorerWidthTier, cx: &mut Context<Self>) {
        if self.width_tier == tier {
            return;
        }
        self.width_tier = tier;
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_preview_header(
        &self,
        selected_path: &Path,
        line_count: usize,
        truncated: bool,
        compact_actions: bool,
        pane_key: u64,
        bt: &BezelTheme,
        font_mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> PaneHeader {
        let rel = self.relative_display(selected_path);
        let rel_for_agent = rel.clone();
        let copy_path = selected_path.display().to_string();
        let edit_path = selected_path.to_path_buf();
        let parent_dir = selected_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root_dir.clone());

        let preview_actions = div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(
                bt.button("Edit", ButtonStyle::Prominent, None)
                    .id(("fe-open-editor", pane_key))
                    .h(px(22.0))
                    .px(px(8.0))
                    .text_size(px(11.0))
                    .tooltip(|window, cx| {
                        Tooltip::text("Open in Code Editor (Enter / Double-click)", window, cx)
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(FileExplorerEvent::OpenInEditor(edit_path.clone()));
                    })),
            )
            .when(!compact_actions, |cluster| {
                cluster
                    .child(
                        header_icon_btn(
                            ("fe-ask-agent", pane_key),
                            glyph::Bot,
                            "Ask Agent About File",
                            false,
                            false,
                            bt,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.emit(FileExplorerEvent::AskAgentAboutFile {
                                cwd: this.root_dir.clone(),
                                prompt: format!(
                                    "Inspect `{rel_for_agent}` and explain its structure and any potential improvements."
                                ),
                            });
                        })),
                    )
                    .child(
                        header_icon_btn(
                            ("fe-open-term", pane_key),
                            glyph::Terminal,
                            "Open Directory in Terminal",
                            false,
                            false,
                            bt,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(FileExplorerEvent::OpenTerminalInDir(parent_dir.clone()));
                        })),
                    )
                    .child(
                        header_icon_btn(
                            ("fe-copy-path", pane_key),
                            glyph::Copy,
                            "Copy Full Path",
                            false,
                            false,
                            bt,
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                        }),
                    )
            })
            .child(
                header_icon_btn(
                    ("fe-close-preview", pane_key),
                    glyph::X,
                    "Hide Preview",
                    false,
                    false,
                    bt,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preview_layout = PreviewLayout::Hidden;
                    cx.notify();
                })),
            );

        PaneHeader::new()
            .height(px(32.0))
            .left_child(
                div()
                    .font_family(font_mono.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(bt.text)
                    .min_w_0()
                    .truncate()
                    .child(rel),
            )
            .left_child(
                div()
                    .flex_none()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(bt.border)
                    .font_family(font_mono.clone())
                    .text_size(px(10.0))
                    .text_color(bt.text_faint)
                    .child(if truncated {
                        format!("{line_count}+L")
                    } else {
                        format!("{line_count}L")
                    }),
            )
            .right_child(preview_actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::ScmFileEntry;

    #[test]
    fn tree_navigation_handles_arrows_expand_collapse_and_parent_jump() {
        // Tree:
        // 0: dir A (expanded)   depth 0
        // 1:   file a1          depth 1
        // 2:   dir B (closed)   depth 1
        // 3: dir C (expanded, empty) depth 0
        // 4: file root.rs       depth 0
        let rows = vec![
            tree::Row::branch(0, true),
            tree::Row::leaf(1),
            tree::Row::branch(1, false),
            tree::Row::branch(0, true),
            tree::Row::leaf(0),
        ];

        // Initial selection with no cursor
        assert_eq!(
            compute_tree_navigation(&rows, None, Direction::Down),
            Some(TreeNavAction::SelectRow(0))
        );
        assert_eq!(
            compute_tree_navigation(&rows, None, Direction::Up),
            Some(TreeNavAction::SelectRow(4))
        );

        // Down / Up movement
        assert_eq!(
            compute_tree_navigation(&rows, Some(0), Direction::Down),
            Some(TreeNavAction::SelectRow(1))
        );
        assert_eq!(
            compute_tree_navigation(&rows, Some(1), Direction::Up),
            Some(TreeNavAction::SelectRow(0))
        );

        // Right on expanded non-empty dir enters first child
        assert_eq!(
            compute_tree_navigation(&rows, Some(0), Direction::Right),
            Some(TreeNavAction::SelectRow(1))
        );

        // Right on closed dir requests expand
        assert_eq!(
            compute_tree_navigation(&rows, Some(2), Direction::Right),
            Some(TreeNavAction::ExpandDir(2))
        );

        // Right on expanded EMPTY dir does NOT jump to next sibling
        assert_eq!(
            compute_tree_navigation(&rows, Some(3), Direction::Right),
            None
        );

        // Left on expanded dir collapses it
        assert_eq!(
            compute_tree_navigation(&rows, Some(0), Direction::Left),
            Some(TreeNavAction::CollapseDir(0))
        );

        // Left on child file or closed child dir jumps to parent (row 0)
        assert_eq!(
            compute_tree_navigation(&rows, Some(1), Direction::Left),
            Some(TreeNavAction::SelectRow(0))
        );
        assert_eq!(
            compute_tree_navigation(&rows, Some(2), Direction::Left),
            Some(TreeNavAction::SelectRow(0))
        );

        // Left on root-level leaf does nothing
        assert_eq!(
            compute_tree_navigation(&rows, Some(4), Direction::Left),
            None
        );
    }

    #[test]
    fn git_status_map_tracks_files_and_propagates_highest_priority_to_dirs() {
        let root = PathBuf::from("/workspace/demo");
        let status = GitScmStatus {
            staged: vec![ScmFileEntry {
                path: "src/lib.rs".to_string(),
                status_code: "A".to_string(),
                staged: true,
                untracked: false,
            }],
            unstaged: vec![
                ScmFileEntry {
                    path: "src/views/app.rs".to_string(),
                    status_code: "M".to_string(),
                    staged: false,
                    untracked: false,
                },
                ScmFileEntry {
                    path: "src/views/old.rs".to_string(),
                    status_code: "D".to_string(),
                    staged: false,
                    untracked: false,
                },
            ],
            untracked: vec![ScmFileEntry {
                path: "notes/todo.md".to_string(),
                status_code: "U".to_string(),
                staged: false,
                untracked: true,
            }],
            ..GitScmStatus::default()
        };

        let map = GitStatusMap::from_scm_status(&root, &status);

        assert_eq!(
            map.badge_for(&root.join("src/lib.rs"), false),
            Some(GitBadge::Added)
        );
        assert_eq!(
            map.badge_for(&root.join("src/views/app.rs"), false),
            Some(GitBadge::Modified)
        );
        assert_eq!(
            map.badge_for(&root.join("src/views/old.rs"), false),
            Some(GitBadge::Deleted)
        );
        assert_eq!(
            map.badge_for(&root.join("notes/todo.md"), false),
            Some(GitBadge::Untracked)
        );
        // Deleted (priority 4) overrides Modified (priority 3) & Added (priority 2) on ancestors
        assert_eq!(
            map.badge_for(&root.join("src/views"), true),
            Some(GitBadge::Deleted)
        );
        assert_eq!(
            map.badge_for(&root.join("src"), true),
            Some(GitBadge::Deleted)
        );
        assert_eq!(
            map.badge_for(&root.join("notes"), true),
            Some(GitBadge::Untracked)
        );
        assert_eq!(map.badge_for(&root.join("clean.rs"), false), None);
    }

    #[test]
    fn file_glyph_selection_covers_rich_file_types() {
        assert_eq!(
            file_glyph_for_entry("main.rs", Some("rs")),
            glyph::FileCode
        );
        assert_eq!(
            file_glyph_for_entry("package.json", Some("json")),
            glyph::FileBraces
        );
        assert_eq!(
            file_glyph_for_entry("README.md", Some("md")),
            glyph::FileText
        );
        assert_eq!(file_glyph_for_entry("logo.png", Some("png")), glyph::Image);
        assert_eq!(
            file_glyph_for_entry("deploy.sh", Some("sh")),
            glyph::Terminal
        );
        assert_eq!(
            file_glyph_for_entry("Cargo.toml", Some("toml")),
            glyph::Settings
        );
        assert_eq!(
            file_glyph_for_entry("Dockerfile", None),
            glyph::Settings
        );
        assert_eq!(
            file_glyph_for_entry("schema.sql", Some("sql")),
            glyph::Database
        );
        assert_eq!(file_glyph_for_entry("blob.bin", Some("bin")), glyph::File);
    }

    #[test]
    fn cached_code_lines_highlight_and_split_multiline_correctly() {
        static INIT_GRAMMARS: std::sync::Once = std::sync::Once::new();
        INIT_GRAMMARS.call_once(bezel_syntax::grammars::install);
        let src = "/* multi\nline comment */\nfn main() {\n    let x = 42;\n}\n";
        let (lines, capped) = build_cached_code_lines(src, "rust");
        assert!(!capped);
        assert!(lines.len() >= 5);
        assert_eq!(lines[0].text.as_ref(), "/* multi");
        assert_eq!(lines[1].text.as_ref(), "line comment */");
        // Both comment lines receive Comment highlight spans
        assert!(
            lines[0]
                .spans
                .iter()
                .any(|(_, k)| *k == HighlightKind::Comment)
        );
        assert!(
            lines[1]
                .spans
                .iter()
                .any(|(_, k)| *k == HighlightKind::Comment)
        );
        // `fn` keyword highlighted on line 2
        assert!(
            lines[2]
                .spans
                .iter()
                .any(|(_, k)| *k == HighlightKind::Keyword)
        );
    }

    #[test]
    fn explorer_width_tier_auto_fallbacks_side_preview_and_compacts_header() {
        let narrow = ExplorerWidthTier::from_width(360.0);
        assert_eq!(narrow, ExplorerWidthTier::Narrow);
        assert!(!narrow.allows_side_preview());
        assert!(narrow.compact_preview_header(false));
        assert!(narrow.compact_preview_header(true));

        let medium = ExplorerWidthTier::from_width(560.0);
        assert_eq!(medium, ExplorerWidthTier::Medium);
        assert!(medium.allows_side_preview());
        assert!(!medium.compact_preview_header(false));
        assert!(medium.compact_preview_header(true));

        let wide = ExplorerWidthTier::from_width(820.0);
        assert_eq!(wide, ExplorerWidthTier::Wide);
        assert!(wide.allows_side_preview());
        assert!(!wide.compact_preview_header(false));
        assert!(!wide.compact_preview_header(true));
    }

    #[test]
    fn ancestor_dirs_between_handles_nested_root_and_outside_paths() {
        let root = Path::new("/workspace/term-emu");

        // Deeply nested file returns ancestors ordered top-down
        let nested = Path::new("/workspace/term-emu/crates/term_app/src/code_editor_view.rs");
        assert_eq!(
            ancestor_dirs_between(root, nested),
            vec![
                PathBuf::from("/workspace/term-emu/crates"),
                PathBuf::from("/workspace/term-emu/crates/term_app"),
                PathBuf::from("/workspace/term-emu/crates/term_app/src"),
            ]
        );

        // Direct child of root has no intermediate ancestors
        assert!(ancestor_dirs_between(root, Path::new("/workspace/term-emu/Cargo.toml")).is_empty());

        // Root itself has no intermediate ancestors
        assert!(ancestor_dirs_between(root, root).is_empty());

        // Outside root (including sibling with shared string prefix) returns empty
        assert!(ancestor_dirs_between(root, Path::new("/other/project/lib.rs")).is_empty());
        assert!(
            ancestor_dirs_between(root, Path::new("/workspace/term-emu-2/src/main.rs")).is_empty()
        );
    }
}
