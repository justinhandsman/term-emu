use crate::actions::ToggleFind;
use crate::components::data_grid::{
    DEFAULT_DATA_GRID_PAGE_SIZE, DataGridProps, render_data_grid, render_grid_chart_view,
};
use crate::components::{
    MarkdownView, SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent,
};
use crate::file_explorer_view::{FileExplorerEvent, FileExplorerView};
use crate::theme::{
    AppThemeState, bezel_theme, code_line_height, compact_row_height, prose_line_height, px,
    rhythm_unit, ui_font_mono, ui_font_sans,
};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place};
use bezel::ui::menu::Item;
use bezel::ui::scroll;
use bezel::ui::tabs;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{ButtonStyle, Buttons as _, Content as _, Controls as _, Status as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClickEvent, ClipboardItem, Context, CursorStyle,
    DragMoveEvent, Empty, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Task, Window, canvas, div, img,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use term_core::{
    DEFAULT_MAX_JSON_NODES, DataGridModel, GlimFileInspection, GlimFileKind, GlimImageMeta,
    GlimJsonNode, GlimPdfInfo, GlimSqlitePreview, GridChartKind, PaneId, classify_file_kind,
    flatten_json_tree, fuzzy_score_path, index_project_files, inspect_glim_file, language_for_extension,
};

const MAX_EDITABLE_FILE_BYTES: usize = 8 * 1024 * 1024;
const SAVE_BANNER_AUTO_DISMISS_MS: u64 = 2500;
const QUICK_OPEN_INDEX_LIMIT: usize = 10_000;
const QUICK_OPEN_RESULT_LIMIT: usize = 24;
const MAX_REGEX_REPEAT: usize = 128;
const MAX_REGEX_STATES: usize = 2048;
const MAX_REGEX_GROUP_DEPTH: usize = 24;
const MIN_IMAGE_ZOOM: f32 = 0.25;
const MAX_IMAGE_ZOOM: f32 = 4.0;
const IMAGE_ZOOM_STEP: f32 = 0.25;
const DEFAULT_SIDEBAR_WIDTH_PX: f32 = 240.0;
const MIN_SIDEBAR_WIDTH_PX: f32 = 170.0;
const MAX_SIDEBAR_WIDTH_PX: f32 = 440.0;
const MIN_EDITOR_BREATHING_ROOM_PX: f32 = 280.0;

fn ranked_quick_open_files(files: &[String], query: &str) -> Vec<String> {
    let query = query.trim();
    let mut ranked: Vec<_> = files
        .iter()
        .filter_map(|path| {
            let score = fuzzy_score_path(path, query)?;
            // Prefer visible, shallow files for the initial suggestions and score ties.
            Some((
                std::cmp::Reverse(score),
                path.starts_with('.'),
                path.matches('/').count(),
                path,
            ))
        })
        .collect();
    if ranked.len() > QUICK_OPEN_RESULT_LIMIT {
        ranked.select_nth_unstable(QUICK_OPEN_RESULT_LIMIT);
        ranked.truncate(QUICK_OPEN_RESULT_LIMIT);
    }
    ranked.sort_unstable();
    ranked
        .into_iter()
        .map(|(_, _, _, path)| path.clone())
        .collect()
}

#[derive(Debug, Clone)]
pub enum CodeEditorEvent {
    SetHiddenFiles(PathBuf, bool),
    Focused(PaneId),
    AskAgentAboutFile { cwd: PathBuf, prompt: String },
    OpenInDbClient(PathBuf),
    OpenTerminalInDir(PathBuf),
}

#[derive(Clone, Copy)]
struct EditorSidebarDrag {
    pane_key: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlimViewMode {
    Source,
    MarkdownPreview,
    MarkdownSplit,
    Table,
    Chart,
    JsonInspector,
    ImagePreview,
    SqlitePreview,
    PdfPreview,
    BinarySummary,
}

impl GlimViewMode {
    fn shows_text_editor(self) -> bool {
        matches!(self, Self::Source | Self::MarkdownSplit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ImageZoomMode {
    Fit,
    Scale(f32),
}

#[derive(Debug, Clone)]
struct OpenBuffer {
    path: PathBuf,
    content: String,
    line_ending: &'static str,
    dirty: bool,
    language: Option<String>,
    cursor_line: usize,
    disk_mtime: Option<SystemTime>,
    pending_disk_mtime: Option<SystemTime>,
    disk_changed_externally: bool,
    file_size: u64,
    is_text_editable: bool,
    file_kind: GlimFileKind,
    view_mode: GlimViewMode,
    inspection: Option<Arc<GlimFileInspection>>,
    inspecting: bool,
    data_grid: Option<DataGridModel>,
    grid_selected_row: Option<usize>,
    grid_page_offset: usize,
    chart_kind: GridChartKind,
    chart_x_col: usize,
    chart_y_col: usize,
    json_filter_query: String,
    image_zoom: ImageZoomMode,
}

impl OpenBuffer {
    fn record_external_disk_change(&mut self, observed_mtime: Option<SystemTime>) {
        self.pending_disk_mtime = observed_mtime;
        self.disk_changed_externally = true;
    }

    fn accept_local_over_disk(&mut self) {
        self.disk_mtime = self.pending_disk_mtime.take().or(self.disk_mtime);
        self.disk_changed_externally = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Success,
    Warning,
    Danger,
    Info,
}

#[derive(Debug, Clone)]
struct StatusNotice {
    kind: NoticeKind,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum FindPatternStatus {
    #[default]
    Valid,
    InvalidRegex(String),
}

#[derive(Debug, Clone, Default)]
struct FindState {
    open: bool,
    replace_open: bool,
    query: String,
    replacement: String,
    case_sensitive: bool,
    use_regex: bool,
    status: FindPatternStatus,
    matches: Vec<Range<usize>>,
    current_idx: Option<usize>,
}

#[derive(Debug, Clone)]
enum TabMenuAction {
    Close(PathBuf),
    CloseOthers(PathBuf),
    CopyPath(PathBuf),
    RevealInExplorer(PathBuf),
    RevealInFinder(PathBuf),
}

enum SaveOutcome {
    Saved(Option<SystemTime>),
    ExternalConflict(Option<SystemTime>),
    Failed(String),
}

#[cfg_attr(not(test), allow(dead_code))]
struct LoadedFile {
    content: String,
    line_ending: &'static str,
    language: Option<String>,
    disk_mtime: Option<SystemTime>,
}

struct LoadedViewerFile {
    content: String,
    line_ending: &'static str,
    language: Option<String>,
    disk_mtime: Option<SystemTime>,
    file_size: u64,
    is_text_editable: bool,
    file_kind: GlimFileKind,
}

/// Multi-tab, Glim-inspired native GPU Multi-Format File Viewer & tree-sitter syntax-highlighted
/// Code Editor pane built on Bezel chrome, featuring async file I/O & format inspection,
/// rich Markdown/CSV/TSV/JSON/Image/SQLite/PDF viewers, Find & Replace (case + regex),
/// external disk change protection, interactive status bar with Go-to-Line, and tab context menus.
pub struct CodeEditorView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    explorer: Entity<FileExplorerView>,
    sidebar_open: bool,
    sidebar_width_px: f32,
    sidebar_dragging: bool,
    open_editors_expanded: bool,
    open_editors_scroll: ScrollHandle,
    root_width_px: Rc<Cell<f32>>,
    buffers: Vec<OpenBuffer>,
    active_buf_idx: usize,
    pending_close_idx: Option<usize>,
    editor: Entity<TextArea>,
    find_input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    goto_line_input: Entity<TextInput>,
    grid_filter_input: Entity<TextInput>,
    json_filter_input: Entity<TextInput>,
    goto_line_open: bool,
    find: FindState,
    tab_scroll_handle: ScrollHandle,
    image_scroll_handle: ScrollHandle,
    context_menu: ContextMenu<Self>,
    status_notice: Option<StatusNotice>,
    quick_open_input: Entity<TextInput>,
    quick_open_files: Vec<String>,
    quick_open_results: Vec<String>,
    quick_open_loading: bool,
    loading_path: Option<PathBuf>,
    load_generation: u64,
    inspect_generation: u64,
    banner_generation: u64,
    mtime_check_generation: u64,
    _load_task: Option<Task<()>>,
    _inspect_task: Option<Task<()>>,
    _mtime_check_task: Option<Task<()>>,
    save_tasks: HashMap<PathBuf, Task<()>>,
    _banner_task: Option<Task<()>>,
    _quick_open_task: Option<Task<()>>,
    pub focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CodeEditorEvent> for CodeEditorView {}

impl Focusable for CodeEditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CodeEditorView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        initial_file: Option<PathBuf>,
        initial_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let bt = bezel_theme(cx);
        let mono_font = ui_font_mono(&bt);

        let editor = cx.new(|cx| {
            TextArea::new("Start typing...", cx)
                .with_font_size(px(12.5))
                .monospace(true)
                .submit_mode(SubmitMode::CmdEnter)
                .fill_height(true)
                .show_line_numbers(true)
        });
        let find_input = cx.new(|cx| {
            TextInput::new("Find in file…", cx)
                .with_font_size(px(11.5))
                .with_font_family(mono_font.clone())
        });
        let replace_input = cx.new(|cx| {
            TextInput::new("Replace with…", cx)
                .with_font_size(px(11.5))
                .with_font_family(mono_font.clone())
        });
        let goto_line_input = cx.new(|cx| {
            TextInput::new("Line #", cx)
                .with_font_size(px(11.0))
                .with_font_family(mono_font.clone())
        });
        let grid_filter_input = cx.new(|cx| {
            TextInput::new("Filter rows…", cx)
                .with_font_size(px(11.5))
                .with_font_family(mono_font.clone())
        });
        let json_filter_input = cx.new(|cx| {
            TextInput::new("Filter keys, values, or types…", cx)
                .with_font_size(px(11.5))
                .with_font_family(mono_font)
        });
        let quick_open_input = cx.new(|cx| {
            TextInput::new("Find a file by name or path…", cx).with_font_size(px(12.0))
        });
        let explorer = cx.new(|cx| {
            FileExplorerView::new_sidebar(pane_id, root_dir.clone(), window, cx)
        });

        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|_, cx| cx.notify())];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }
        let explorer_sub =
            cx.subscribe_in(&explorer, window, |this, _, event, _, cx| match event {
                FileExplorerEvent::SetHiddenFiles(root, show) => {
                    cx.emit(CodeEditorEvent::SetHiddenFiles(root.clone(), *show));
                }
                FileExplorerEvent::OpenInEditor(path) => {
                    this.open_file(path.clone(), None, cx);
                }
                FileExplorerEvent::AskAgentAboutFile { cwd, prompt } => {
                    cx.emit(CodeEditorEvent::AskAgentAboutFile {
                        cwd: cwd.clone(),
                        prompt: prompt.clone(),
                    });
                }
                FileExplorerEvent::OpenTerminalInDir(dir) => {
                    cx.emit(CodeEditorEvent::OpenTerminalInDir(dir.clone()));
                }
                FileExplorerEvent::Focused(_) => {
                    cx.emit(CodeEditorEvent::Focused(this.pane_id));
                }
            });
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            this.check_active_buffer_disk_change(cx);
            cx.emit(CodeEditorEvent::Focused(this.pane_id));
        });
        // Keep live cursor Ln/Col in the status bar synced on caret & selection changes.
        let editor_obs = cx.observe(&editor, |_, _, cx| cx.notify());
        let editor_sub = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            match event {
                TextAreaEvent::Changed => this.on_editor_changed(cx),
                TextAreaEvent::Cancel => {
                    if this.goto_line_open {
                        this.close_goto_line(window, cx);
                    } else if this.pending_close_idx.is_some() {
                        this.pending_close_idx = None;
                        cx.notify();
                    } else if this.find.open {
                        this.close_find(window, cx);
                    }
                }
                TextAreaEvent::Submit => {}
                _ => {}
            }
        });
        let find_sub = cx.subscribe_in(&find_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Changed => this.on_find_query_changed(cx),
                TextInputEvent::Submit | TextInputEvent::MoveDown => this.find_step(1, cx),
                TextInputEvent::MoveUp => this.find_step(-1, cx),
                TextInputEvent::Cancel => this.close_find(window, cx),
                TextInputEvent::Tab if this.find.replace_open => {
                    this.replace_input.update(cx, |input, cx| {
                        input.focus(window, cx);
                        input.select_all_text(cx);
                    });
                }
                _ => {}
            }
        });
        let replace_sub =
            cx.subscribe_in(&replace_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Changed => {
                        this.find.replacement = this.replace_input.read(cx).value().to_string();
                        cx.notify();
                    }
                    TextInputEvent::Submit => this.replace_current_match(cx),
                    TextInputEvent::Cancel => this.close_find(window, cx),
                    TextInputEvent::ShiftTab => {
                        this.find_input.update(cx, |input, cx| {
                            input.focus(window, cx);
                            input.select_all_text(cx);
                        });
                    }
                    _ => {}
                }
            });
        let goto_sub =
            cx.subscribe_in(&goto_line_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.submit_goto_line(window, cx),
                    TextInputEvent::Cancel => this.close_goto_line(window, cx),
                    _ => {}
                }
            });
        let grid_filter_sub =
            cx.subscribe_in(&grid_filter_input, window, |this, _, event, _, cx| {
                match event {
                    TextInputEvent::Changed => {
                        let query = this.grid_filter_input.read(cx).value().to_string();
                        if let Some(buf) = this.buffers.get_mut(this.active_buf_idx)
                            && let Some(grid) = buf.data_grid.as_mut()
                        {
                            grid.filter_query = query;
                            buf.grid_page_offset = 0;
                            cx.notify();
                        }
                    }
                    TextInputEvent::Cancel => {
                        this.clear_active_grid_filter(cx);
                    }
                    _ => {}
                }
            });
        let json_filter_sub =
            cx.subscribe_in(&json_filter_input, window, |this, _, event, _, cx| {
                match event {
                    TextInputEvent::Changed => {
                        let query = this.json_filter_input.read(cx).value().to_string();
                        if let Some(buf) = this.buffers.get_mut(this.active_buf_idx) {
                            buf.json_filter_query = query;
                            cx.notify();
                        }
                    }
                    TextInputEvent::Cancel => {
                        this.clear_active_json_filter(cx);
                    }
                    _ => {}
                }
            });

        let quick_open_sub = cx.subscribe(&quick_open_input, |this, _, event, cx| match event {
            TextInputEvent::Changed => this.rank_quick_open(cx),
            TextInputEvent::Submit => {
                if let Some(path) = this.quick_open_results.first() {
                    this.open_file(this.root_dir.join(path), Some(1), cx);
                }
            }
            TextInputEvent::Cancel => {
                this.quick_open_input.update(cx, |input, cx| input.clear(cx));
            }
            _ => {}
        });
        subscriptions.extend([
            quick_open_sub,
            explorer_sub,
            focus_in_sub,
            editor_obs,
            editor_sub,
            find_sub,
            replace_sub,
            goto_sub,
            grid_filter_sub,
            json_filter_sub,
        ]);

        let mut view = Self {
            pane_id,
            root_dir,
            explorer,
            sidebar_open: true,
            sidebar_width_px: DEFAULT_SIDEBAR_WIDTH_PX,
            sidebar_dragging: false,
            open_editors_expanded: true,
            open_editors_scroll: ScrollHandle::new(),
            root_width_px: Rc::new(Cell::new(0.0)),
            buffers: Vec::new(),
            active_buf_idx: 0,
            pending_close_idx: None,
            editor,
            find_input,
            replace_input,
            goto_line_input,
            grid_filter_input,
            json_filter_input,
            goto_line_open: false,
            find: FindState::default(),
            tab_scroll_handle: ScrollHandle::new(),
            image_scroll_handle: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            status_notice: None,
            quick_open_input,
            quick_open_files: Vec::new(),
            quick_open_results: Vec::new(),
            quick_open_loading: true,
            loading_path: None,
            load_generation: 0,
            inspect_generation: 0,
            banner_generation: 0,
            mtime_check_generation: 0,
            _load_task: None,
            _inspect_task: None,
            _mtime_check_task: None,
            save_tasks: HashMap::new(),
            _banner_task: None,
            _quick_open_task: None,
            focus_handle,
            _subscriptions: subscriptions,
        };

        view.refresh_quick_open_files(cx);
        if let Some(path) = initial_file {
            view.open_file(path, initial_line, cx);
        }
        view
    }

    pub fn display_title(&self) -> SharedString {
        if let Some(buf) = self.buffers.get(self.active_buf_idx) {
            let name = file_name_str(&buf.path);
            if buf.dirty {
                SharedString::from(format!("● {name}"))
            } else {
                SharedString::from(name.to_string())
            }
        } else {
            SharedString::from("code editor")
        }
    }

    pub fn open_file(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing_idx) = self.buffers.iter().position(|b| b.path == path) {
            self.load_generation = self.load_generation.wrapping_add(1);
            self.loading_path = None;
            self._load_task = None;
            let force_source = line.is_some_and(|l| l > 1);
            if existing_idx != self.active_buf_idx {
                self.sync_active_buffer_from_editor(cx);
                self.active_buf_idx = existing_idx;
                if force_source
                    && let Some(buf) = self.buffers.get_mut(existing_idx)
                    && buf.is_text_editable
                {
                    buf.view_mode = GlimViewMode::Source;
                }
                self.load_active_buffer_into_editor(line, cx);
                self.ensure_active_buffer_inspected(cx);
            } else if let Some(target_line) = line {
                let mut editable = false;
                if let Some(buf) = self.buffers.get_mut(existing_idx) {
                    editable = buf.is_text_editable;
                    if editable {
                        buf.cursor_line = target_line.max(1);
                        if force_source {
                            buf.view_mode = GlimViewMode::Source;
                        }
                    }
                }
                if editable {
                    self.editor.update(cx, |ed, cx| {
                        ed.jump_to_line(target_line.max(1), cx);
                    });
                }
                self.ensure_active_buffer_inspected(cx);
            }
            self.pending_close_idx = None;
            self.check_active_buffer_disk_change(cx);
            self.reveal_file_in_explorer(&path, cx);
            cx.notify();
            return;
        }

        self.load_generation = self.load_generation.wrapping_add(1);
        let load_gen = self.load_generation;
        self.loading_path = Some(path.clone());
        let bg_path = path.clone();

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_file_for_viewer(&bg_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.load_generation != load_gen {
                    return;
                }
                view.loading_path = None;
                match result {
                    Ok(loaded) => {
                        if let Some(existing_idx) =
                            view.buffers.iter().position(|b| b.path == path)
                        {
                            if existing_idx != view.active_buf_idx {
                                view.sync_active_buffer_from_editor(cx);
                                view.active_buf_idx = existing_idx;
                                view.load_active_buffer_into_editor(line, cx);
                            } else if let Some(target_line) = line
                                && view
                                    .buffers
                                    .get(existing_idx)
                                    .is_some_and(|b| b.is_text_editable)
                            {
                                view.editor.update(cx, |ed, cx| {
                                    ed.jump_to_line(target_line.max(1), cx);
                                });
                            }
                            view.ensure_active_buffer_inspected(cx);
                            view.check_active_buffer_disk_change(cx);
                            view.reveal_file_in_explorer(&path, cx);
                            cx.notify();
                            return;
                        }

                        view.sync_active_buffer_from_editor(cx);
                        let target_line = line.unwrap_or(1).max(1);
                        let initial_mode = if loaded.is_text_editable && line.is_some_and(|l| l > 1)
                        {
                            GlimViewMode::Source
                        } else {
                            default_view_mode_for_kind(loaded.file_kind, loaded.is_text_editable)
                        };
                        let inspect_path = path.clone();
                        let reveal_path = path.clone();
                        view.buffers.push(OpenBuffer {
                            path,
                            content: loaded.content,
                            line_ending: loaded.line_ending,
                            dirty: false,
                            language: loaded.language,
                            cursor_line: target_line,
                            disk_mtime: loaded.disk_mtime,
                            pending_disk_mtime: None,
                            disk_changed_externally: false,
                            file_size: loaded.file_size,
                            is_text_editable: loaded.is_text_editable,
                            file_kind: loaded.file_kind,
                            view_mode: initial_mode,
                            inspection: None,
                            inspecting: true,
                            data_grid: None,
                            grid_selected_row: None,
                            grid_page_offset: 0,
                            chart_kind: GridChartKind::Bar,
                            chart_x_col: 0,
                            chart_y_col: 0,
                            json_filter_query: String::new(),
                            image_zoom: ImageZoomMode::Fit,
                        });
                        view.active_buf_idx = view.buffers.len().saturating_sub(1);
                        view.pending_close_idx = None;
                        view.status_notice = None;
                        view.load_active_buffer_into_editor(Some(target_line), cx);
                        view.inspect_buffer_async(inspect_path, cx);
                        view.reveal_file_in_explorer(&reveal_path, cx);
                        cx.notify();
                    }
                    Err(err_msg) => {
                        view.show_notice(NoticeKind::Danger, err_msg, false, cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    fn ensure_active_buffer_inspected(&mut self, cx: &mut Context<Self>) {
        let needs_inspect = self
            .buffers
            .get(self.active_buf_idx)
            .filter(|buf| buf.inspection.is_none())
            .map(|buf| buf.path.clone());
        if let Some(path) = needs_inspect {
            self.inspect_buffer_async(path, cx);
        }
    }

    fn inspect_buffer_async(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.inspect_generation = self.inspect_generation.wrapping_add(1);
        let expected_gen = self.inspect_generation;
        if let Some(buf) = self.buffers.iter_mut().find(|b| b.path == path) {
            buf.inspecting = true;
        }
        let bg_path = path.clone();
        self._inspect_task = Some(cx.spawn(async move |this, cx| {
            let inspection = cx
                .background_executor()
                .spawn(async move { inspect_glim_file(&bg_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.inspect_generation != expected_gen {
                    return;
                }
                if let Some(buf) = view.buffers.iter_mut().find(|b| b.path == path) {
                    buf.inspecting = false;
                    buf.file_size = inspection.file_size;
                    let is_dedicated_non_text_viewer = matches!(
                        inspection.kind,
                        GlimFileKind::Image
                            | GlimFileKind::Sqlite
                            | GlimFileKind::Pdf
                            | GlimFileKind::Csv
                            | GlimFileKind::Tsv
                            | GlimFileKind::Json
                    );
                    if buf.is_text_editable
                        || is_dedicated_non_text_viewer
                        || inspection.kind == GlimFileKind::Binary
                    {
                        buf.file_kind = inspection.kind;
                    }

                    if let Some(mut new_grid) = inspection.data_grid.clone() {
                        if let Some(prev) = buf.data_grid.as_ref() {
                            new_grid.filter_query = prev.filter_query.clone();
                            new_grid.sort = prev.sort;
                        } else {
                            let (x_col, y_col) = default_chart_columns(&new_grid);
                            buf.chart_x_col = x_col;
                            buf.chart_y_col = y_col;
                        }
                        buf.data_grid = Some(new_grid);
                        buf.grid_page_offset = 0;
                    } else {
                        buf.data_grid = None;
                        buf.grid_selected_row = None;
                        buf.grid_page_offset = 0;
                    }

                    if !buf.is_text_editable && buf.file_kind == GlimFileKind::Binary {
                        buf.view_mode = GlimViewMode::BinarySummary;
                    } else if buf.view_mode == GlimViewMode::BinarySummary
                        && is_dedicated_non_text_viewer
                    {
                        buf.view_mode =
                            default_view_mode_for_kind(buf.file_kind, buf.is_text_editable);
                    } else if buf.view_mode == GlimViewMode::Table && buf.data_grid.is_none() {
                        if buf.file_kind == GlimFileKind::Json {
                            buf.view_mode = GlimViewMode::JsonInspector;
                        } else if buf.is_text_editable {
                            buf.view_mode = GlimViewMode::Source;
                        } else {
                            buf.view_mode =
                                default_view_mode_for_kind(buf.file_kind, buf.is_text_editable);
                        }
                    } else if buf.view_mode.shows_text_editor() && !buf.is_text_editable {
                        buf.view_mode =
                            default_view_mode_for_kind(buf.file_kind, buf.is_text_editable);
                    }
                    buf.inspection = Some(Arc::new(inspection));
                    cx.notify();
                }
            });
        }));
    }

    fn rank_quick_open(&mut self, cx: &mut Context<Self>) {
        self.quick_open_results = ranked_quick_open_files(
            &self.quick_open_files,
            self.quick_open_input.read(cx).value(),
        );
        cx.notify();
    }

    fn refresh_quick_open_files(&mut self, cx: &mut Context<Self>) {
        let root = self.root_dir.clone();
        self.quick_open_loading = true;
        self._quick_open_task = Some(cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { index_project_files(&root, QUICK_OPEN_INDEX_LIMIT) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.quick_open_files = files;
                view.quick_open_loading = false;
                view.rank_quick_open(cx);
            });
        }));
    }

    fn sync_active_buffer_from_editor(&mut self, cx: &App) {
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx)
            && buf.is_text_editable
        {
            let editor = self.editor.read(cx);
            buf.content = editor.value().to_string();
            buf.cursor_line = editor.cursor_line_col().0;
        }
    }

    fn load_active_buffer_into_editor(
        &mut self,
        override_line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some((grid_filter, json_filter, is_text_editable, cursor_line, language, content)) =
            self.buffers.get(self.active_buf_idx).map(|buf| {
                (
                    buf.data_grid
                        .as_ref()
                        .map(|g| g.filter_query.clone())
                        .unwrap_or_default(),
                    buf.json_filter_query.clone(),
                    buf.is_text_editable,
                    buf.cursor_line,
                    buf.language.clone(),
                    if buf.is_text_editable {
                        buf.content.clone()
                    } else {
                        String::new()
                    },
                )
            })
        else {
            self.editor.update(cx, |ed, cx| {
                ed.set_syntax_language(None, cx);
                ed.set_value_clean("", cx);
                ed.set_search_highlights(Vec::new(), None, cx);
            });
            self.grid_filter_input.update(cx, |input, cx| input.set_value("", cx));
            self.json_filter_input.update(cx, |input, cx| input.set_value("", cx));
            self.find.matches.clear();
            self.find.current_idx = None;
            self.goto_line_open = false;
            return;
        };

        self.grid_filter_input
            .update(cx, |input, cx| input.set_value(grid_filter, cx));
        self.json_filter_input
            .update(cx, |input, cx| input.set_value(json_filter, cx));

        if !is_text_editable {
            self.editor.update(cx, |ed, cx| {
                ed.set_syntax_language(None, cx);
                ed.set_value_clean("", cx);
                ed.set_search_highlights(Vec::new(), None, cx);
            });
            self.find.open = false;
            self.find.replace_open = false;
            self.find.matches.clear();
            self.find.current_idx = None;
            self.goto_line_open = false;
            return;
        }

        let target_line = override_line.unwrap_or(cursor_line).max(1);
        self.editor.update(cx, |ed, cx| {
            ed.set_syntax_language(language, cx);
            ed.set_value_clean(content, cx);
            if target_line > 1 {
                ed.jump_to_line(target_line, cx);
            }
        });
        if self.find.open {
            self.recompute_find_matches(false, cx);
        } else {
            self.sync_search_highlights_to_editor(cx);
        }
    }

    fn sync_search_highlights_to_editor(&mut self, cx: &mut Context<Self>) {
        let (ranges, active_idx) = if self.find.open && !self.find.matches.is_empty() {
            (self.find.matches.clone(), self.find.current_idx)
        } else {
            (Vec::new(), None)
        };
        self.editor.update(cx, |ed, cx| {
            ed.set_search_highlights(ranges, active_idx, cx);
        });
    }

    fn on_editor_changed(&mut self, cx: &mut Context<Self>) {
        if !self
            .buffers
            .get(self.active_buf_idx)
            .is_some_and(|buf| buf.is_text_editable && buf.view_mode.shows_text_editor())
        {
            return;
        }
        let (new_value, cursor_line) = {
            let ed = self.editor.read(cx);
            (ed.value().to_string(), ed.cursor_line_col().0)
        };
        let mut content_changed = false;
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            if !buf.is_text_editable || !buf.view_mode.shows_text_editor() {
                return;
            }
            if buf.content != new_value {
                buf.content = new_value;
                buf.dirty = true;
                content_changed = true;
            }
            buf.cursor_line = cursor_line;
        }
        if content_changed {
            self.load_generation = self.load_generation.wrapping_add(1);
            self._load_task = None;
            self.loading_path = None;
        }
        if self.find.open {
            self.recompute_find_matches(false, cx);
        }
        cx.notify();
    }

    fn reveal_file_in_explorer(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.explorer.update(cx, |exp, cx| {
            exp.reveal_file(path, cx);
        });
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.sidebar_dragging = false;
        cx.notify();
    }

    fn switch_to_buffer(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.buffers.len() || idx == self.active_buf_idx {
            return;
        }
        self.sync_active_buffer_from_editor(cx);
        self.active_buf_idx = idx;
        self.goto_line_open = false;
        self.load_active_buffer_into_editor(None, cx);
        self.ensure_active_buffer_inspected(cx);
        self.check_active_buffer_disk_change(cx);
        if let Some(path) = self.buffers.get(idx).map(|b| b.path.clone()) {
            self.reveal_file_in_explorer(&path, cx);
        }
        cx.notify();
    }

    fn set_active_view_mode(&mut self, mode: GlimViewMode, cx: &mut Context<Self>) {
        self.sync_active_buffer_from_editor(cx);
        let Some(buf) = self.buffers.get_mut(self.active_buf_idx) else {
            return;
        };
        if mode.shows_text_editor() && !buf.is_text_editable {
            return;
        }
        // Keep in-memory structured views synced when returning from Raw edits.
        if buf.dirty && matches!(mode, GlimViewMode::Table | GlimViewMode::Chart | GlimViewMode::JsonInspector) {
            refresh_in_memory_structured_views(buf);
        }
        buf.view_mode = mode;
        if !mode.shows_text_editor() {
            self.goto_line_open = false;
        }
        cx.notify();
    }

    fn clear_active_grid_filter(&mut self, cx: &mut Context<Self>) {
        self.grid_filter_input
            .update(cx, |input, cx| input.set_value("", cx));
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx)
            && let Some(grid) = buf.data_grid.as_mut()
        {
            grid.filter_query.clear();
            buf.grid_page_offset = 0;
        }
        cx.notify();
    }

    fn clear_active_json_filter(&mut self, cx: &mut Context<Self>) {
        self.json_filter_input
            .update(cx, |input, cx| input.set_value("", cx));
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            buf.json_filter_query.clear();
        }
        cx.notify();
    }

    fn copy_active_grid_csv(&mut self, cx: &mut Context<Self>) {
        let Some(csv) = self
            .buffers
            .get(self.active_buf_idx)
            .and_then(|b| b.data_grid.as_ref())
            .map(DataGridModel::export_csv)
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(csv));
        self.show_notice(NoticeKind::Success, "Copied visible rows as CSV".to_string(), true, cx);
    }

    fn copy_active_grid_json(&mut self, cx: &mut Context<Self>) {
        let Some(json) = self
            .buffers
            .get(self.active_buf_idx)
            .and_then(|b| b.data_grid.as_ref())
            .map(DataGridModel::export_json)
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        self.show_notice(NoticeKind::Success, "Copied visible rows as JSON".to_string(), true, cx);
    }

    fn copy_active_json(&mut self, cx: &mut Context<Self>) {
        self.sync_active_buffer_from_editor(cx);
        let Some(content) = self
            .buffers
            .get(self.active_buf_idx)
            .map(|b| b.content.clone())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        self.show_notice(NoticeKind::Success, "Copied JSON to clipboard".to_string(), true, cx);
    }

    fn prettify_active_json(&mut self, cx: &mut Context<Self>) {
        self.sync_active_buffer_from_editor(cx);
        let Some(raw) = self
            .buffers
            .get(self.active_buf_idx)
            .filter(|b| b.is_text_editable)
            .map(|b| b.content.clone())
        else {
            return;
        };
        match prettify_json_text(&raw) {
            Ok(formatted) => {
                if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
                    if !buf.is_text_editable {
                        return;
                    }
                    if buf.content != formatted {
                        buf.content = formatted.clone();
                        buf.dirty = true;
                        refresh_in_memory_structured_views(buf);
                    }
                }
                self.editor.update(cx, |ed, cx| {
                    ed.replace_all_text(formatted, 0, cx);
                });
                self.show_notice(
                    NoticeKind::Success,
                    "Formatted JSON (save with ⌘S)".to_string(),
                    true,
                    cx,
                );
            }
            Err(err) => {
                self.show_notice(NoticeKind::Danger, err, false, cx);
            }
        }
    }

    fn set_active_image_zoom(&mut self, zoom: ImageZoomMode, cx: &mut Context<Self>) {
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            buf.image_zoom = match zoom {
                ImageZoomMode::Fit => ImageZoomMode::Fit,
                ImageZoomMode::Scale(s) => ImageZoomMode::Scale(clamp_image_zoom(s)),
            };
            cx.notify();
        }
    }

    fn step_active_image_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            buf.image_zoom = step_image_zoom(buf.image_zoom, delta);
            cx.notify();
        }
    }

    fn spawn_quick_look(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = file_name_str(&path).to_string();
        cx.background_executor()
            .spawn(async move {
                open_with_quick_look(&path);
            })
            .detach();
        self.show_notice(
            NoticeKind::Info,
            format!("Opened {name} in Quick Look"),
            true,
            cx,
        );
    }

    fn spawn_open_in_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = file_name_str(&path).to_string();
        cx.background_executor()
            .spawn(async move {
                open_with_system_default(&path);
            })
            .detach();
        self.show_notice(
            NoticeKind::Info,
            format!("Opened {name} in Preview"),
            true,
            cx,
        );
    }

    fn spawn_reveal_in_finder(&self, path: PathBuf, cx: &App) {
        cx.background_executor()
            .spawn(async move {
                reveal_path_in_explorer(&path);
            })
            .detach();
    }

    fn check_active_buffer_disk_change(&mut self, cx: &mut Context<Self>) {
        let Some(buf) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        if buf.disk_changed_externally {
            return;
        }
        let path = buf.path.clone();
        self.mtime_check_generation = self.mtime_check_generation.wrapping_add(1);
        let check_gen = self.mtime_check_generation;

        self._mtime_check_task = Some(cx.spawn(async move |this, cx| {
            let check_path = path.clone();
            let current_mtime = cx
                .background_executor()
                .spawn(async move { read_disk_mtime(&check_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.mtime_check_generation != check_gen {
                    return;
                }
                if let Some(buf) = view.buffers.iter_mut().find(|b| b.path == path)
                    && has_disk_mtime_changed(buf.disk_mtime, current_mtime)
                {
                    buf.record_external_disk_change(current_mtime);
                    cx.notify();
                }
            });
        }));
    }

    fn reload_active_buffer_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(buf) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        let path = buf.path.clone();
        let prev_line = self.editor.read(cx).cursor_line_col().0;
        let file_name = file_name_str(&path).to_string();
        let bg_path = path.clone();

        self.load_generation = self.load_generation.wrapping_add(1);
        let expected_gen = self.load_generation;
        self.mtime_check_generation = self.mtime_check_generation.wrapping_add(1);
        self._mtime_check_task = None;

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_file_for_viewer(&bg_path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.load_generation != expected_gen {
                    return;
                }
                match result {
                    Ok(loaded) => {
                        if let Some(found_idx) = view.buffers.iter().position(|b| b.path == path) {
                            if let Some(buf) = view.buffers.get_mut(found_idx) {
                                buf.content = loaded.content;
                                buf.line_ending = loaded.line_ending;
                                buf.language = loaded.language;
                                buf.disk_mtime = loaded.disk_mtime;
                                buf.pending_disk_mtime = None;
                                buf.dirty = false;
                                buf.disk_changed_externally = false;
                                buf.file_size = loaded.file_size;
                                buf.is_text_editable = loaded.is_text_editable;
                                buf.file_kind = loaded.file_kind;
                                if buf.view_mode.shows_text_editor() && !buf.is_text_editable {
                                    buf.view_mode = default_view_mode_for_kind(
                                        buf.file_kind,
                                        buf.is_text_editable,
                                    );
                                }
                            }
                            if found_idx == view.active_buf_idx {
                                view.load_active_buffer_into_editor(Some(prev_line), cx);
                                view.inspect_buffer_async(path.clone(), cx);
                            } else if let Some(buf) = view.buffers.get_mut(found_idx) {
                                buf.inspection = None;
                            }
                            view.show_notice(
                                NoticeKind::Success,
                                format!("Reloaded {file_name} from disk"),
                                true,
                                cx,
                            );
                        }
                    }
                    Err(err) => {
                        view.show_notice(NoticeKind::Danger, err, false, cx);
                    }
                }
            });
        }));
    }

    fn keep_local_active_buffer(&mut self, cx: &mut Context<Self>) {
        let Some(buf) = self.buffers.get_mut(self.active_buf_idx) else {
            return;
        };
        buf.accept_local_over_disk();
        self.mtime_check_generation = self.mtime_check_generation.wrapping_add(1);
        self.load_generation = self.load_generation.wrapping_add(1);
        self._mtime_check_task = None;
        self._load_task = None;
        self.loading_path = None;
        cx.notify();
    }

    fn toggle_active_line_ending(&mut self, cx: &mut Context<Self>) {
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            if !buf.is_text_editable {
                return;
            }
            buf.line_ending = if buf.line_ending == "\r\n" {
                "\n"
            } else {
                "\r\n"
            };
            buf.dirty = true;
            let label = line_ending_label(buf.line_ending);
            self.show_notice(
                NoticeKind::Info,
                format!("Line endings set to {label} (save to apply)"),
                true,
                cx,
            );
        }
    }

    fn save_active_buffer(&mut self, cx: &mut Context<Self>) {
        if self.active_buf_idx < self.buffers.len() {
            self.save_buffer_at(self.active_buf_idx, false, cx);
        }
    }

    fn save_buffer_at(&mut self, idx: usize, close_after_save: bool, cx: &mut Context<Self>) {
        if idx == self.active_buf_idx {
            self.sync_active_buffer_from_editor(cx);
        }
        let Some(buf) = self.buffers.get(idx) else {
            return;
        };
        if !buf.is_text_editable {
            return;
        }
        if buf.disk_changed_externally {
            self.show_notice(
                NoticeKind::Warning,
                "File changed on disk — choose Reload or Keep Mine before saving".to_string(),
                false,
                cx,
            );
            return;
        }
        let path = buf.path.clone();
        let snapshot = buf.content.clone();
        let expected_mtime = buf.disk_mtime;
        let disk_payload = encode_for_disk(&buf.content, buf.line_ending);
        let file_name = file_name_str(&path).to_string();

        let task_path = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let bg_path = path.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let current_mtime = read_disk_mtime(&bg_path);
                    if has_disk_mtime_changed(expected_mtime, current_mtime) {
                        return SaveOutcome::ExternalConflict(current_mtime);
                    }
                    match fs::write(&bg_path, disk_payload) {
                        Ok(()) => SaveOutcome::Saved(read_disk_mtime(&bg_path)),
                        Err(e) => SaveOutcome::Failed(e.to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.save_tasks.remove(&path);
                match outcome {
                    SaveOutcome::Saved(new_mtime) => {
                        let mut saved_clean = false;
                        if let Some(found_idx) = view.buffers.iter().position(|b| b.path == path) {
                            if let Some(buf) = view.buffers.get_mut(found_idx) {
                                buf.disk_mtime = new_mtime;
                                buf.pending_disk_mtime = None;
                                buf.disk_changed_externally = false;
                                if buf.content == snapshot {
                                    buf.dirty = false;
                                    saved_clean = true;
                                }
                            }
                            if close_after_save {
                                if saved_clean {
                                    view.force_close_buffer(found_idx, cx);
                                } else {
                                    view.pending_close_idx = None;
                                }
                            } else if found_idx == view.active_buf_idx {
                                view.inspect_buffer_async(path.clone(), cx);
                            } else if let Some(buf) = view.buffers.get_mut(found_idx) {
                                buf.inspection = None;
                            }
                        }
                        view.show_notice(
                            NoticeKind::Success,
                            format!("Saved {file_name}"),
                            true,
                            cx,
                        );
                    }
                    SaveOutcome::ExternalConflict(observed_mtime) => {
                        if let Some(buf) = view.buffers.iter_mut().find(|b| b.path == path) {
                            buf.record_external_disk_change(observed_mtime);
                        }
                        view.pending_close_idx = None;
                        view.show_notice(
                            NoticeKind::Warning,
                            format!(
                                "{file_name} changed on disk — review Reload or Keep Mine before saving"
                            ),
                            false,
                            cx,
                        );
                    }
                    SaveOutcome::Failed(err) => {
                        view.show_notice(
                            NoticeKind::Danger,
                            format!("Save failed for {file_name}: {err}"),
                            false,
                            cx,
                        );
                    }
                }
            });
        });
        self.save_tasks.insert(task_path, task);
    }

    fn request_close_buffer(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.buffers.len() {
            return;
        }
        if idx == self.active_buf_idx {
            self.sync_active_buffer_from_editor(cx);
        }
        if self.buffers.get(idx).is_some_and(|b| b.dirty) {
            self.pending_close_idx = Some(idx);
            cx.notify();
        } else {
            self.force_close_buffer(idx, cx);
        }
    }

    fn close_other_buffers(&mut self, keep_idx: usize, cx: &mut Context<Self>) {
        let Some(keep_path) = self.buffers.get(keep_idx).map(|b| b.path.clone()) else {
            return;
        };
        self.sync_active_buffer_from_editor(cx);

        let mut kept_dirty_count = 0usize;
        self.buffers.retain(|buf| {
            if buf.path == keep_path {
                true
            } else if buf.dirty {
                kept_dirty_count += 1;
                true
            } else {
                false
            }
        });
        self.pending_close_idx = None;
        if let Some(new_idx) = self.buffers.iter().position(|b| b.path == keep_path) {
            self.active_buf_idx = new_idx;
            self.load_active_buffer_into_editor(None, cx);
            self.ensure_active_buffer_inspected(cx);
        }
        if kept_dirty_count > 0 {
            let suffix = if kept_dirty_count == 1 {
                "tab"
            } else {
                "tabs"
            };
            self.show_notice(
                NoticeKind::Warning,
                format!("Kept {kept_dirty_count} unsaved {suffix} open"),
                true,
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn close_all_buffers(&mut self, cx: &mut Context<Self>) {
        if self.buffers.is_empty() {
            return;
        }
        self.sync_active_buffer_from_editor(cx);
        let mut kept_dirty_count = 0usize;
        self.buffers.retain(|buf| {
            if buf.dirty {
                kept_dirty_count += 1;
                true
            } else {
                false
            }
        });
        self.pending_close_idx = None;
        if self.buffers.is_empty() {
            self.active_buf_idx = 0;
            self.find.open = false;
            self.find.replace_open = false;
            self.find.matches.clear();
            self.find.current_idx = None;
            self.goto_line_open = false;
            self.load_active_buffer_into_editor(None, cx);
        } else {
            self.active_buf_idx = self.active_buf_idx.min(self.buffers.len() - 1);
            self.load_active_buffer_into_editor(None, cx);
            self.ensure_active_buffer_inspected(cx);
            if let Some(path) = self.buffers.get(self.active_buf_idx).map(|b| b.path.clone()) {
                self.reveal_file_in_explorer(&path, cx);
            }
        }
        if kept_dirty_count > 0 {
            let suffix = if kept_dirty_count == 1 {
                "tab"
            } else {
                "tabs"
            };
            self.show_notice(
                NoticeKind::Warning,
                format!("Kept {kept_dirty_count} unsaved {suffix} open"),
                true,
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn force_close_buffer(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.buffers.len() {
            return;
        }
        let was_active = idx == self.active_buf_idx;
        self.buffers.remove(idx);

        if let Some(pending) = self.pending_close_idx {
            if pending == idx {
                self.pending_close_idx = None;
            } else if idx < pending {
                self.pending_close_idx = Some(pending - 1);
            }
        }

        self.active_buf_idx =
            next_active_index_after_close(self.active_buf_idx, idx, self.buffers.len());

        if was_active {
            if self.buffers.is_empty() {
                self.find.open = false;
                self.find.replace_open = false;
                self.find.matches.clear();
                self.find.current_idx = None;
                self.goto_line_open = false;
            }
            self.load_active_buffer_into_editor(None, cx);
            self.ensure_active_buffer_inspected(cx);
            if let Some(path) = self.buffers.get(self.active_buf_idx).map(|b| b.path.clone()) {
                self.reveal_file_in_explorer(&path, cx);
            }
        }
        cx.notify();
    }

    fn open_tab_context_menu(
        &mut self,
        tab_idx: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(buf) = self.buffers.get(tab_idx) else {
            return;
        };
        let path = buf.path.clone();
        let has_others = self.buffers.len() > 1;

        let mut items: Vec<Item> = Vec::with_capacity(6);
        let mut actions: Vec<Option<TabMenuAction>> = Vec::with_capacity(6);

        items.push(Item::action("Close").with_icon(glyph::X));
        actions.push(Some(TabMenuAction::Close(path.clone())));

        let close_others = Item::action("Close Others")
            .with_icon(glyph::FileX)
            .disabled(!has_others);
        items.push(close_others);
        actions.push(Some(TabMenuAction::CloseOthers(path.clone())));

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("Copy Path").with_icon(glyph::Copy));
        actions.push(Some(TabMenuAction::CopyPath(path.clone())));

        items.push(Item::action("Reveal in Explorer").with_icon(glyph::FolderTree));
        actions.push(Some(TabMenuAction::RevealInExplorer(path.clone())));

        items.push(Item::action("Reveal in Finder").with_icon(glyph::FolderOpen));
        actions.push(Some(TabMenuAction::RevealInFinder(path)));

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, path_indices, _, cx| {
                let Some(&idx) = path_indices.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    TabMenuAction::Close(p) => {
                        if let Some(bi) = view.buffers.iter().position(|b| b.path == p) {
                            view.request_close_buffer(bi, cx);
                        }
                    }
                    TabMenuAction::CloseOthers(p) => {
                        if let Some(bi) = view.buffers.iter().position(|b| b.path == p) {
                            view.close_other_buffers(bi, cx);
                        }
                    }
                    TabMenuAction::CopyPath(p) => {
                        let text = p.display().to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        view.show_notice(
                            NoticeKind::Success,
                            format!("Copied path for {}", file_name_str(&p)),
                            true,
                            cx,
                        );
                    }
                    TabMenuAction::RevealInExplorer(p) => {
                        view.sidebar_open = true;
                        view.reveal_file_in_explorer(&p, cx);
                        cx.notify();
                    }
                    TabMenuAction::RevealInFinder(p) => {
                        view.spawn_reveal_in_finder(p, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn show_notice(
        &mut self,
        kind: NoticeKind,
        message: String,
        auto_dismiss: bool,
        cx: &mut Context<Self>,
    ) {
        self.banner_generation = self.banner_generation.wrapping_add(1);
        let banner_gen = self.banner_generation;
        self.status_notice = Some(StatusNotice { kind, message });
        if auto_dismiss {
            self._banner_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SAVE_BANNER_AUTO_DISMISS_MS))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.banner_generation == banner_gen {
                        view.status_notice = None;
                        cx.notify();
                    }
                });
            }));
        } else {
            self._banner_task = None;
        }
        cx.notify();
    }

    fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.banner_generation = self.banner_generation.wrapping_add(1);
        self.status_notice = None;
        self._banner_task = None;
        cx.notify();
    }

    pub fn toggle_or_focus_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        match active.view_mode {
            GlimViewMode::Table => {
                self.grid_filter_input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    if !input.value().is_empty() {
                        input.select_all_text(cx);
                    }
                });
                cx.notify();
                return;
            }
            GlimViewMode::JsonInspector => {
                self.json_filter_input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    if !input.value().is_empty() {
                        input.select_all_text(cx);
                    }
                });
                cx.notify();
                return;
            }
            _ => {}
        }
        if !active.is_text_editable {
            return;
        }
        if !active.view_mode.shows_text_editor()
            && let Some(buf) = self.buffers.get_mut(self.active_buf_idx)
        {
            buf.view_mode = GlimViewMode::Source;
        }
        if self.find.open
            && self
                .find_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.close_find(window, cx);
            return;
        }
        self.find.open = true;
        self.find_input.update(cx, |input, cx| {
            input.focus(window, cx);
            if !input.value().is_empty() {
                input.select_all_text(cx);
            }
        });
        self.recompute_find_matches(true, cx);
        cx.notify();
    }

    fn open_find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        if !active.is_text_editable {
            return;
        }
        if !active.view_mode.shows_text_editor()
            && let Some(buf) = self.buffers.get_mut(self.active_buf_idx)
        {
            buf.view_mode = GlimViewMode::Source;
        }
        self.find.open = true;
        self.find.replace_open = true;
        if self.find.query.is_empty() {
            self.find_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        } else {
            self.replace_input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all_text(cx);
            });
        }
        self.recompute_find_matches(false, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.replace_open = false;
        self.find.matches.clear();
        self.find.current_idx = None;
        self.find.status = FindPatternStatus::Valid;
        self.sync_search_highlights_to_editor(cx);
        self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        cx.notify();
    }

    fn on_find_query_changed(&mut self, cx: &mut Context<Self>) {
        self.find.query = self.find_input.read(cx).value().to_string();
        self.recompute_find_matches(true, cx);
        cx.notify();
    }

    fn recompute_find_matches(&mut self, select_first: bool, cx: &mut Context<Self>) {
        let Some(buf) = self.buffers.get(self.active_buf_idx) else {
            self.find.matches.clear();
            self.find.current_idx = None;
            self.find.status = FindPatternStatus::Valid;
            self.sync_search_highlights_to_editor(cx);
            return;
        };

        match find_matches(
            &buf.content,
            &self.find.query,
            self.find.case_sensitive,
            self.find.use_regex,
        ) {
            Ok(matches) => {
                self.find.status = FindPatternStatus::Valid;
                self.find.matches = matches;
                if self.find.matches.is_empty() {
                    self.find.current_idx = None;
                } else if select_first {
                    self.find.current_idx = Some(0);
                    self.select_current_find_match(cx);
                } else if let Some(cur) = self.find.current_idx {
                    self.find.current_idx = Some(cur.min(self.find.matches.len() - 1));
                } else {
                    self.find.current_idx = Some(0);
                }
            }
            Err(err_msg) => {
                self.find.status = FindPatternStatus::InvalidRegex(err_msg);
                self.find.matches.clear();
                self.find.current_idx = None;
            }
        }
        self.sync_search_highlights_to_editor(cx);
    }

    fn find_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.find.matches.is_empty() {
            self.recompute_find_matches(true, cx);
            return;
        }
        let len = self.find.matches.len();
        let next = match self.find.current_idx {
            Some(cur) if delta >= 0 => (cur + 1) % len,
            Some(cur) => (cur + len - 1) % len,
            None => 0,
        };
        self.find.current_idx = Some(next);
        self.select_current_find_match(cx);
        self.sync_search_highlights_to_editor(cx);
        cx.notify();
    }

    fn select_current_find_match(&mut self, cx: &mut Context<Self>) {
        if let Some(idx) = self.find.current_idx
            && let Some(range) = self.find.matches.get(idx).cloned()
        {
            self.editor.update(cx, |ed, cx| {
                ed.select_range_bytes(range, cx);
            });
        }
    }

    fn replace_current_match(&mut self, cx: &mut Context<Self>) {
        if !self
            .buffers
            .get(self.active_buf_idx)
            .is_some_and(|b| b.is_text_editable && b.view_mode.shows_text_editor())
        {
            return;
        }
        let Some(cur_idx) = self.find.current_idx else {
            return;
        };
        let Some(range) = self.find.matches.get(cur_idx).cloned() else {
            return;
        };
        let replacement = self.find.replacement.clone();
        let current_text = self.editor.read(cx).value().to_string();
        let (next_text, cursor_after) = replace_single_match(&current_text, range, &replacement);
        if next_text != current_text {
            self.editor.update(cx, |ed, cx| {
                ed.replace_all_text(next_text.clone(), cursor_after, cx);
            });
            if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
                buf.content = next_text;
                buf.dirty = true;
                buf.cursor_line = self.editor.read(cx).cursor_line_col().0;
            }
            self.recompute_find_matches(false, cx);
        }
        if !self.find.matches.is_empty() {
            let next_idx = self
                .find
                .matches
                .iter()
                .position(|r| r.start >= cursor_after)
                .unwrap_or(0);
            self.find.current_idx = Some(next_idx);
            self.select_current_find_match(cx);
            self.sync_search_highlights_to_editor(cx);
        }
        cx.notify();
    }

    fn replace_all_matches_in_editor(&mut self, cx: &mut Context<Self>) {
        if !self
            .buffers
            .get(self.active_buf_idx)
            .is_some_and(|b| b.is_text_editable && b.view_mode.shows_text_editor())
        {
            return;
        }
        if self.find.matches.is_empty() {
            return;
        }
        let matches = self.find.matches.clone();
        let replacement = self.find.replacement.clone();
        let current_text = self.editor.read(cx).value().to_string();
        let (next_text, count) = replace_all_matches(&current_text, &matches, &replacement);
        if count == 0 || next_text == current_text {
            return;
        }
        let cursor_after = matches.first().map(|r| r.start).unwrap_or(0);
        self.editor.update(cx, |ed, cx| {
            ed.replace_all_text(next_text.clone(), cursor_after, cx);
        });
        if let Some(buf) = self.buffers.get_mut(self.active_buf_idx) {
            buf.content = next_text;
            buf.dirty = true;
            buf.cursor_line = self.editor.read(cx).cursor_line_col().0;
        }
        self.recompute_find_matches(false, cx);
        let word = if count == 1 {
            "occurrence"
        } else {
            "occurrences"
        };
        self.show_notice(
            NoticeKind::Success,
            format!("Replaced {count} {word}"),
            true,
            cx,
        );
    }

    fn open_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        if !active.is_text_editable || !active.view_mode.shows_text_editor() {
            return;
        }
        self.goto_line_open = true;
        let current_line = self.editor.read(cx).cursor_line_col().0;
        self.goto_line_input.update(cx, |input, cx| {
            input.set_value(current_line.to_string(), cx);
            input.focus(window, cx);
            input.select_all_text(cx);
        });
        cx.notify();
    }

    fn close_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto_line_open = false;
        self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        cx.notify();
    }

    fn submit_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.goto_line_input.read(cx).value().to_string();
        let max_line = self.editor.read(cx).line_count().max(1);
        if let Some(target_line) = parse_goto_line(&raw, max_line) {
            self.editor.update(cx, |ed, cx| {
                ed.jump_to_line(target_line, cx);
                ed.focus(window, cx);
            });
            self.goto_line_open = false;
            cx.notify();
        } else {
            self.close_goto_line(window, cx);
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if is_toggle_sidebar_shortcut(&keystroke.key, keystroke.modifiers) {
            self.toggle_sidebar(cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.platform && !keystroke.modifiers.control && !keystroke.modifiers.shift
        {
            match (
                keystroke.key.to_ascii_lowercase().as_str(),
                keystroke.modifiers.alt,
            ) {
                ("s", false) => {
                    self.save_active_buffer(cx);
                    cx.stop_propagation();
                    return;
                }
                ("f", false) => {
                    self.toggle_or_focus_find(window, cx);
                    cx.stop_propagation();
                    return;
                }
                ("f", true) => {
                    self.open_find_replace(window, cx);
                    cx.stop_propagation();
                    return;
                }
                ("g", false) => {
                    self.open_goto_line(window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if keystroke.key == "escape" {
            if self.goto_line_open {
                self.close_goto_line(window, cx);
                cx.stop_propagation();
            } else if self.pending_close_idx.is_some() {
                self.pending_close_idx = None;
                cx.notify();
                cx.stop_propagation();
            } else if self.find.open {
                self.close_find(window, cx);
                cx.stop_propagation();
            }
        }
    }

    fn ask_agent_about_active(&self, cx: &mut Context<Self>) {
        let Some(buf) = self.buffers.get(self.active_buf_idx) else {
            return;
        };
        let rel = buf
            .path
            .strip_prefix(&self.root_dir)
            .unwrap_or(&buf.path)
            .display()
            .to_string();
        let prompt = if buf.is_text_editable && buf.view_mode.shows_text_editor() {
            let (line, _) = self.editor.read(cx).cursor_line_col();
            format!("Review and help improve {rel} around line {line}.")
        } else {
            format!(
                "Inspect and help me analyze the {} file {rel}.",
                buf.file_kind.label()
            )
        };
        cx.emit(CodeEditorEvent::AskAgentAboutFile {
            cwd: self.root_dir.clone(),
            prompt,
        });
    }

    fn render_glim_body(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match buf.view_mode {
            GlimViewMode::Source => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .line_height(code_line_height())
                .child(self.editor.clone())
                .into_any_element(),
            GlimViewMode::MarkdownPreview => self.render_markdown_preview(buf, pane_key, bt),
            GlimViewMode::MarkdownSplit => self.render_markdown_split(buf, pane_key, bt),
            GlimViewMode::Table => self.render_table_view(buf, pane_key, bt, cx),
            GlimViewMode::Chart => self.render_chart_view(buf, pane_key, bt, cx),
            GlimViewMode::JsonInspector => self.render_json_inspector(buf, pane_key, bt, cx),
            GlimViewMode::ImagePreview => self.render_image_viewer(buf, pane_key, bt, cx),
            GlimViewMode::SqlitePreview => self.render_sqlite_preview(buf, pane_key, bt, cx),
            GlimViewMode::PdfPreview => self.render_pdf_preview(buf, pane_key, bt, cx),
            GlimViewMode::BinarySummary => self.render_binary_summary(buf, pane_key, bt, cx),
        }
    }

    fn render_markdown_preview(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
    ) -> AnyElement {
        let seed = pane_key.wrapping_mul(31).wrapping_add(self.active_buf_idx as u64 + 7);
        let pad = gpui::px(rhythm_unit() * 5.0);
        let md_scroll_content = div()
            .id(SharedString::from(format!("glim-md-body-{pane_key}")))
            .w_full()
            .flex_1()
            .min_h_0()
            .px(pad)
            .py(pad)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(820.0))
                    .line_height(prose_line_height())
                    .child(MarkdownView::new(seed, buf.content.clone())),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("glim-md-vp-{pane_key}")),
                    md_scroll_content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_markdown_split(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
    ) -> AnyElement {
        let seed = pane_key.wrapping_mul(37).wrapping_add(self.active_buf_idx as u64 + 13);
        let pad = gpui::px(rhythm_unit() * 4.0);
        let preview_content = div()
            .id(SharedString::from(format!("glim-md-split-body-{pane_key}")))
            .w_full()
            .flex_1()
            .min_h_0()
            .px(pad)
            .py(pad)
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .line_height(prose_line_height())
                    .child(MarkdownView::new(seed, buf.content.clone())),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_row()
            .bg(bt.bg)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(bt.border)
                    .line_height(code_line_height())
                    .child(self.editor.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(bt.bg)
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("glim-md-split-vp-{pane_key}")),
                            preview_content,
                            Axis::Vertical,
                        )
                        .fill(),
                    ),
            )
            .into_any_element()
    }

    fn render_table_view(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);

        if buf.inspecting && buf.data_grid.is_none() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::Grid3x3,
                    "Parsing tabular data…",
                    "Indexing columns and rows in the background.",
                ))
                .into_any_element();
        }

        let Some(grid) = buf.data_grid.as_ref() else {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(bt.empty_state(
                    glyph::Grid3x3,
                    "No tabular rows detected",
                    "Switch to Raw view to inspect or edit the source file directly.",
                ))
                .when(buf.is_text_editable, |el| {
                    el.child(
                        bt.button("Open Raw Editor", ButtonStyle::Secondary, None)
                            .id(("glim-table-raw", pane_key))
                            .h(px(26.0))
                            .px(px(12.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_view_mode(GlimViewMode::Source, cx);
                            })),
                    )
                })
                .into_any_element();
        };

        let total_rows = grid.rows.len();
        let col_count = grid.columns.len();
        let has_filter = !grid.filter_query.trim().is_empty();
        let visible_count = if has_filter {
            grid.visible_row_indices().len()
        } else {
            total_rows
        };
        let truncated = buf.inspection.as_ref().is_some_and(|i| i.truncated);
        let stats_label = if has_filter {
            format!("{visible_count} / {total_rows} rows · {col_count} cols")
        } else {
            format!("{total_rows} rows · {col_count} cols")
        };

        let toolbar = div()
            .w_full()
            .min_h(px(34.0))
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(5.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .max_w(px(300.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::ListFilter)
                            .size(px(12.0))
                            .text_color(bt.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(self.grid_filter_input.clone()))
                    .when(has_filter, |el| {
                        el.child(
                            bt.ghost(("glim-grid-filter-clear", pane_key))
                                .size(px(18.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Clear Filter", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_active_grid_filter(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(bt.ink(0.045))
                            .font_family(font_mono)
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .child(stats_label),
                    )
                    .when(truncated, |el| {
                        el.child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(bt.warning.opacity(0.14))
                                .text_size(px(10.5))
                                .text_color(bt.warning_muted)
                                .child("Preview capped"),
                        )
                    })
                    .child(
                        bt.ghost(("glim-copy-csv", pane_key))
                            .h(px(22.0))
                            .px(px(7.0))
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| {
                                Tooltip::text("Copy visible rows as CSV", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_active_grid_csv(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Copy)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            )
                            .child("Copy CSV"),
                    )
                    .child(
                        bt.ghost(("glim-copy-json", pane_key))
                            .h(px(22.0))
                            .px(px(7.0))
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| {
                                Tooltip::text("Copy visible rows as JSON", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_active_grid_json(cx);
                            }))
                            .child(
                                bicons::icon(glyph::FileBraces)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            )
                            .child("Copy JSON"),
                    ),
            );

        let entity_sort = cx.entity().downgrade();
        let entity_sel = cx.entity().downgrade();
        let entity_page = cx.entity().downgrade();

        let grid_el = render_data_grid(
            DataGridProps {
                id_prefix: SharedString::from(format!("glim-grid-{pane_key}")),
                grid,
                selected_row: buf.grid_selected_row,
                page_offset: buf.grid_page_offset,
                page_size: DEFAULT_DATA_GRID_PAGE_SIZE,
                bt,
            },
            move |col_idx, _, cx| {
                let _ = entity_sort.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx)
                        && let Some(grid) = active.data_grid.as_mut()
                    {
                        grid.toggle_sort(col_idx);
                        active.grid_page_offset = 0;
                        cx.notify();
                    }
                });
            },
            move |row_idx, _, cx| {
                let _ = entity_sel.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx) {
                        active.grid_selected_row = if active.grid_selected_row == Some(row_idx) {
                            None
                        } else {
                            Some(row_idx)
                        };
                        cx.notify();
                    }
                });
            },
            move |next_offset, _, cx| {
                let _ = entity_page.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx) {
                        active.grid_page_offset = next_offset;
                        cx.notify();
                    }
                });
            },
        );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(grid_el)
            .into_any_element()
    }

    fn render_chart_view(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if buf.inspecting && buf.data_grid.is_none() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::ChartColumn,
                    "Preparing chart dataset…",
                    "Parsing columns in the background.",
                ))
                .into_any_element();
        }

        let Some(grid) = buf.data_grid.as_ref() else {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::ChartColumn,
                    "No chartable columns found",
                    "This file does not contain tabular data.",
                ))
                .into_any_element();
        };

        let entity_kind = cx.entity().downgrade();
        let entity_x = cx.entity().downgrade();
        let entity_y = cx.entity().downgrade();

        render_grid_chart_view(
            SharedString::from(format!("glim-chart-{pane_key}")),
            grid,
            buf.chart_kind,
            buf.chart_x_col,
            buf.chart_y_col,
            bt,
            move |kind, _, cx| {
                let _ = entity_kind.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx) {
                        active.chart_kind = kind;
                        cx.notify();
                    }
                });
            },
            move |x_col, _, cx| {
                let _ = entity_x.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx) {
                        active.chart_x_col = x_col;
                        cx.notify();
                    }
                });
            },
            move |y_col, _, cx| {
                let _ = entity_y.update(cx, |view, cx| {
                    if let Some(active) = view.buffers.get_mut(view.active_buf_idx) {
                        active.chart_y_col = y_col;
                        cx.notify();
                    }
                });
            },
        )
    }

    fn render_json_inspector(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;

        if buf.inspecting && buf.inspection.is_none() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::FileBraces,
                    "Inspecting JSON document…",
                    "Building structured node tree in the background.",
                ))
                .into_any_element();
        }

        let parse_error = buf.inspection.as_ref().and_then(|i| i.error.clone());
        let truncated = buf.inspection.as_ref().is_some_and(|i| i.truncated);
        let all_nodes: &[GlimJsonNode] = buf
            .inspection
            .as_ref()
            .and_then(|i| i.json_nodes.as_deref())
            .unwrap_or(&[]);
        let filtered = filter_json_nodes(all_nodes, &buf.json_filter_query);
        let has_query = !buf.json_filter_query.trim().is_empty();
        let count_label = if has_query {
            format!("{} / {} nodes", filtered.len(), all_nodes.len())
        } else {
            format!("{} nodes", all_nodes.len())
        };

        let toolbar = div()
            .w_full()
            .min_h(px(34.0))
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(5.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .max_w(px(320.0))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Search)
                            .size(px(12.0))
                            .text_color(bt.text_muted),
                    )
                    .child(div().flex_1().min_w_0().child(self.json_filter_input.clone()))
                    .when(has_query, |el| {
                        el.child(
                            bt.ghost(("glim-json-filter-clear", pane_key))
                                .size(px(18.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Clear Filter", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_active_json_filter(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(bt.ink(0.045))
                            .font_family(font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .child(count_label),
                    )
                    .when(buf.is_text_editable, |el| {
                        el.child(
                            bt.ghost(("glim-json-prettify", pane_key))
                                .h(px(22.0))
                                .px(px(7.0))
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .tooltip(|window, cx| {
                                    Tooltip::text("Pretty-print JSON in buffer", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.prettify_active_json(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Sparkles)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                )
                                .child("Prettify"),
                        )
                    })
                    .child(
                        bt.ghost(("glim-json-copy", pane_key))
                            .h(px(22.0))
                            .px(px(7.0))
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| Tooltip::text("Copy JSON to clipboard", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.copy_active_json(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Copy)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            )
                            .child("Copy JSON"),
                    ),
            );

        if let Some(err_msg) = parse_error {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(20.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(540.0))
                                .child(bt.warning_strip(err_msg)),
                        )
                        .when(buf.is_text_editable, |el| {
                            el.child(
                                bt.button("Edit in Raw Mode", ButtonStyle::Prominent, None)
                                    .id(("glim-json-err-raw", pane_key))
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_active_view_mode(GlimViewMode::Source, cx);
                                    })),
                            )
                        }),
                )
                .into_any_element();
        }

        if truncated && all_nodes.is_empty() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(10.0))
                        .child(bt.empty_state(
                            glyph::FileBraces,
                            "Large JSON file (> 512 KB)",
                            "Structured tree inspection is bounded for speed. Open Raw mode to view or edit.",
                        ))
                        .when(buf.is_text_editable, |el| {
                            el.child(
                                bt.button("Open Raw Editor", ButtonStyle::Secondary, None)
                                    .id(("glim-json-large-raw", pane_key))
                                    .h(px(26.0))
                                    .px(px(12.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_active_view_mode(GlimViewMode::Source, cx);
                                    })),
                            )
                        }),
                )
                .into_any_element();
        }

        let row_h = compact_row_height();
        let zebra_bg = bt.ink(0.020);
        let mut tree_rows = div()
            .id(SharedString::from(format!("glim-json-rows-{pane_key}")))
            .w_full()
            .flex_1()
            .min_h_0()
            .py(px(4.0))
            .flex()
            .flex_col();

        if filtered.is_empty() {
            tree_rows = tree_rows.child(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(bt.text_muted)
                    .child(if has_query {
                        "No JSON nodes match the current search filter."
                    } else {
                        "Empty JSON document."
                    }),
            );
        } else {
            for (idx, node) in filtered.iter().enumerate() {
                let indent_px = (node.depth.min(24) as f32) * 16.0;
                let badge_label = json_kind_badge_label(&node.value_kind);
                let (badge_fg, badge_bg) = json_kind_badge_colors(&node.value_kind, bt);
                let is_odd = (idx & 1) == 1;
                let copy_snippet = format!("{}: {}", node.key, node.value_preview);
                let key_copy_label = node.key.clone();

                tree_rows = tree_rows.child(
                    div()
                        .id(SharedString::from(format!("glim-jnode-{pane_key}-{idx}")))
                        .w_full()
                        .h(row_h)
                        .flex_none()
                        .pl(px(12.0 + indent_px))
                        .pr(px(12.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .border_b_1()
                        .border_color(bt.border_faint.opacity(0.45))
                        .when(is_odd, |el| el.bg(zebra_bg))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_snippet.clone()));
                            this.show_notice(
                                NoticeKind::Success,
                                format!("Copied {key_copy_label}"),
                                true,
                                cx,
                            );
                        }))
                        .child(
                            div()
                                .w(px(34.0))
                                .flex_none()
                                .px(px(4.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(badge_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(font_mono.clone())
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_fg)
                                .child(badge_label),
                        )
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(260.0))
                                .truncate()
                                .font_family(font_mono.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(node.key.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .text_color(bt.text_faint)
                                .child(":"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(font_mono.clone())
                                .text_size(px(12.0))
                                .text_color(if node.child_count.is_some() {
                                    bt.text_muted
                                } else {
                                    badge_fg
                                })
                                .child(node.value_preview.clone()),
                        ),
                );
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .child(toolbar)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("glim-json-vp-{pane_key}")),
                    tree_rows,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_image_viewer(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let path_for_img = buf.path.clone();
        let path_for_reveal = buf.path.clone();

        let fallback_meta = GlimImageMeta {
            format: buf
                .path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_uppercase)
                .unwrap_or_else(|| "IMAGE".to_string()),
            width: None,
            height: None,
            file_size: buf.file_size,
        };
        let meta = buf
            .inspection
            .as_ref()
            .and_then(|i| i.image_meta.as_ref())
            .unwrap_or(&fallback_meta);
        let meta_pill = format_image_meta_pill(meta);

        let is_fit = matches!(buf.image_zoom, ImageZoomMode::Fit);
        let is_100 = matches!(buf.image_zoom, ImageZoomMode::Scale(s) if (s - 1.0).abs() < 0.01);
        let zoom_label = match buf.image_zoom {
            ImageZoomMode::Fit => "Fit".to_string(),
            ImageZoomMode::Scale(s) => format!("{}%", (s * 100.0).round() as i32),
        };

        let toolbar = div()
            .w_full()
            .min_h(px(34.0))
            .flex_shrink_0()
            .px(px(10.0))
            .py(px(5.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .bg(bt.ink(0.05))
                    .border_1()
                    .border_color(bt.border_faint)
                    .font_family(font_mono.clone())
                    .text_size(px(11.0))
                    .text_color(bt.text_muted)
                    .child(meta_pill),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bt.control_group()
                            .items_center()
                            .child(
                                bt.toggle_group_item("Fit", is_fit)
                                    .id(("glim-img-fit", pane_key))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .text_size(px(11.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_active_image_zoom(ImageZoomMode::Fit, cx);
                                    })),
                            )
                            .child(
                                bt.toggle_group_item("100%", is_100)
                                    .id(("glim-img-100", pane_key))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .font_family(font_mono.clone())
                                    .text_size(px(11.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_active_image_zoom(ImageZoomMode::Scale(1.0), cx);
                                    })),
                            )
                            .child(
                                bt.ghost(("glim-img-zoom-out", pane_key))
                                    .size(px(22.0))
                                    .justify_center()
                                    .tooltip(|window, cx| Tooltip::text("Zoom Out (-25%)", window, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_active_image_zoom(-IMAGE_ZOOM_STEP, cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::Minus)
                                            .size(px(11.5))
                                            .text_color(bt.text_muted),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .font_family(font_mono)
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child(zoom_label),
                            )
                            .child(
                                bt.ghost(("glim-img-zoom-in", pane_key))
                                    .size(px(22.0))
                                    .justify_center()
                                    .tooltip(|window, cx| Tooltip::text("Zoom In (+25%)", window, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.step_active_image_zoom(IMAGE_ZOOM_STEP, cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::Plus)
                                            .size(px(11.5))
                                            .text_color(bt.text_muted),
                                    ),
                            ),
                    )
                    .child(
                        bt.ghost(("glim-img-reveal", pane_key))
                            .h(px(22.0))
                            .px(px(8.0))
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| Tooltip::text("Reveal in Finder", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.spawn_reveal_in_finder(path_for_reveal.clone(), cx);
                            }))
                            .child(
                                bicons::icon(glyph::FolderOpen)
                                    .size(px(11.5))
                                    .text_color(bt.text_muted),
                            )
                            .child("Reveal in Finder"),
                    ),
            );

        let canvas_bg = if bt.appearance.is_dark() {
            bt.ink(0.04)
        } else {
            bt.surface
        };
        let frame_bg = if bt.appearance.is_dark() {
            bt.surface_card
        } else {
            bt.bg
        };

        let image_surface: AnyElement = match buf.image_zoom {
            ImageZoomMode::Fit => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(24.0))
                .bg(canvas_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w_full()
                        .max_h_full()
                        .p(px(8.0))
                        .rounded(px(BezelTheme::panel_radius()))
                        .bg(frame_bg)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(path_for_img)
                                .max_w_full()
                                .max_h_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .into_any_element(),
            ImageZoomMode::Scale(scale) => {
                let clamped = clamp_image_zoom(scale);
                let base_w = (meta.width.unwrap_or(640) as f32).clamp(16.0, 16384.0);
                let base_h = (meta.height.unwrap_or(480) as f32).clamp(16.0, 16384.0);
                let target_w = px(base_w * clamped);
                let target_h = px(base_h * clamped);

                let scroll_inner = div()
                    .id(SharedString::from(format!("glim-img-scroll-{pane_key}")))
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .p(px(24.0))
                    .bg(canvas_bg)
                    .flex()
                    .child(
                        div()
                            .m_auto()
                            .flex_shrink_0()
                            .p(px(8.0))
                            .rounded(px(BezelTheme::panel_radius()))
                            .bg(frame_bg)
                            .border_1()
                            .border_color(bt.border)
                            .child(
                                img(path_for_img)
                                    .w(target_w)
                                    .h(target_h)
                                    .object_fit(ObjectFit::Contain),
                            ),
                    );

                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::scrolls(scroll_inner, scroll::Axes::Both)
                            .track_scroll(&self.image_scroll_handle),
                    )
                    .child(scroll::Overlay::new(
                        SharedString::from(format!("glim-img-vp-v-{pane_key}")),
                        &self.image_scroll_handle,
                        Axis::Vertical,
                    ))
                    .child(scroll::Overlay::new(
                        SharedString::from(format!("glim-img-vp-h-{pane_key}")),
                        &self.image_scroll_handle,
                        Axis::Horizontal,
                    ))
                    .into_any_element()
            }
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(image_surface)
            .into_any_element()
    }

    fn render_sqlite_preview(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let file_name = file_name_str(&buf.path).to_string();
        let db_path_open = buf.path.clone();
        let db_path_reveal = buf.path.clone();
        let fallback_preview = GlimSqlitePreview {
            file_size: buf.file_size,
            tables: Vec::new(),
        };
        let preview = buf
            .inspection
            .as_ref()
            .and_then(|i| i.sqlite_preview.as_ref())
            .unwrap_or(&fallback_preview);
        let err_msg = buf.inspection.as_ref().and_then(|i| i.error.clone());
        let table_count = preview.tables.len();
        let size_str = format_file_size(preview.file_size.max(buf.file_size));
        let pad = gpui::px(rhythm_unit() * 5.0);
        let row_h = compact_row_height();
        let zebra_bg = bt.ink(0.022);

        let mut table_card = div()
            .w_full()
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bt.surface_card)
            .border_1()
            .border_color(bt.border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .h(px(30.0))
                    .px(px(12.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text_muted)
                            .child("Tables"),
                    )
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(format!(
                                "{table_count} {}",
                                if table_count == 1 { "table" } else { "tables" }
                            )),
                    ),
            );

        if buf.inspecting && buf.inspection.is_none() {
            table_card = table_card.child(
                div()
                    .w_full()
                    .py(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(bt.text_muted)
                    .child("Introspecting SQLite schema…"),
            );
        } else if preview.tables.is_empty() {
            table_card = table_card.child(
                div()
                    .w_full()
                    .py(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(bt.text_muted)
                    .child("No user tables found in this database."),
            );
        } else {
            for (idx, (name, count)) in preview.tables.iter().enumerate() {
                let count_label = match count {
                    Some(n) => format!("{n} {}", if *n == 1 { "row" } else { "rows" }),
                    None => "—".to_string(),
                };
                table_card = table_card.child(
                    div()
                        .w_full()
                        .h(row_h)
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(bt.border_faint.opacity(0.5))
                        .when((idx & 1) == 1, |el| el.bg(zebra_bg))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(
                                    bicons::icon(glyph::Grid3x3)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(font_mono.clone())
                                        .text_size(px(12.0))
                                        .text_color(bt.text)
                                        .child(name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(bt.ink(0.045))
                                .font_family(font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child(count_label),
                        ),
                );
            }
        }

        let card_scroll = div()
            .id(SharedString::from(format!("glim-sqlite-body-{pane_key}")))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(pad)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(680.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w_full()
                            .p(px(16.0))
                            .rounded(px(BezelTheme::surface_radius()))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .size(px(36.0))
                                                    .rounded(px(8.0))
                                                    .bg(bt.accent.opacity(0.14))
                                                    .border_1()
                                                    .border_color(bt.accent.opacity(0.32))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        bicons::icon(glyph::Database)
                                                            .size(px(18.0))
                                                            .text_color(bt.accent),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .text_size(px(14.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(bt.text)
                                                            .truncate()
                                                            .child(file_name),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(font_mono)
                                                            .text_size(px(11.0))
                                                            .text_color(bt.text_muted)
                                                            .child(format!(
                                                                "SQLite Database · {size_str} · {table_count} {}",
                                                                if table_count == 1 {
                                                                    "table"
                                                                } else {
                                                                    "tables"
                                                                }
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                bt.button(
                                                    "Open in DB Client",
                                                    ButtonStyle::Prominent,
                                                    None,
                                                )
                                                .id(("glim-sqlite-open-db", pane_key))
                                                .h(px(28.0))
                                                .px(px(12.0))
                                                .gap(px(6.0))
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.emit(CodeEditorEvent::OpenInDbClient(
                                                        db_path_open.clone(),
                                                    ));
                                                })),
                                            )
                                            .child(
                                                bt.ghost(("glim-sqlite-reveal", pane_key))
                                                    .h(px(28.0))
                                                    .px(px(8.0))
                                                    .gap(px(4.0))
                                                    .text_size(px(11.5))
                                                    .text_color(bt.text_muted)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.spawn_reveal_in_finder(
                                                            db_path_reveal.clone(),
                                                            cx,
                                                        );
                                                    }))
                                                    .child(
                                                        bicons::icon(glyph::FolderOpen)
                                                            .size(px(12.0))
                                                            .text_color(bt.text_muted),
                                                    )
                                                    .child("Finder"),
                                            ),
                                    ),
                            )
                            .when_some(err_msg, |el, msg| el.child(bt.warning_strip(msg))),
                    )
                    .child(table_card),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("glim-sqlite-vp-{pane_key}")),
                    card_scroll,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_pdf_preview(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let file_name = file_name_str(&buf.path).to_string();
        let ql_path = buf.path.clone();
        let preview_path = buf.path.clone();
        let reveal_path = buf.path.clone();

        let fallback_pdf = GlimPdfInfo {
            file_size: buf.file_size,
            page_count: None,
            title: None,
            text_preview: None,
        };
        let pdf = buf
            .inspection
            .as_ref()
            .and_then(|i| i.pdf_info.as_ref())
            .unwrap_or(&fallback_pdf);
        let display_title = pdf
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&file_name)
            .to_string();
        let page_str = match pdf.page_count {
            Some(1) => "1 page".to_string(),
            Some(n) => format!("{n} pages"),
            None => "Pages unknown".to_string(),
        };
        let size_str = format_file_size(pdf.file_size.max(buf.file_size));
        let pad = gpui::px(rhythm_unit() * 5.0);

        let text_preview_card: AnyElement = if buf.inspecting && buf.inspection.is_none() {
            div()
                .w_full()
                .p(px(20.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child("Extracting PDF metadata and text preview…")
                .into_any_element()
        } else if let Some(text) = pdf.text_preview.clone() {
            let copy_text = text.clone();
            div()
                .w_full()
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border)
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .h(px(30.0))
                        .px(px(12.0))
                        .bg(bt.surface)
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text_muted)
                                .child("Extracted Text Preview"),
                        )
                        .child(
                            bt.ghost(("glim-pdf-copy-text", pane_key))
                                .h(px(20.0))
                                .px(px(7.0))
                                .gap(px(4.0))
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    this.show_notice(
                                        NoticeKind::Success,
                                        "Copied extracted PDF text".to_string(),
                                        true,
                                        cx,
                                    );
                                }))
                                .child(
                                    bicons::icon(glyph::Copy)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                )
                                .child("Copy Text"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .p(px(16.0))
                        .text_size(px(12.5))
                        .line_height(prose_line_height())
                        .text_color(bt.text)
                        .child(text),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .p(px(20.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("Text preview unavailable for this PDF"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(bt.text_muted)
                        .child("Use Quick Look or Open in Preview above to read the full document."),
                )
                .into_any_element()
        };

        let pdf_scroll = div()
            .id(SharedString::from(format!("glim-pdf-body-{pane_key}")))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(pad)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(720.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w_full()
                            .p(px(16.0))
                            .rounded(px(BezelTheme::surface_radius()))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(36.0))
                                            .rounded(px(8.0))
                                            .bg(bt.danger.opacity(0.14))
                                            .border_1()
                                            .border_color(bt.danger.opacity(0.30))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                bicons::icon(glyph::FileText)
                                                    .size(px(18.0))
                                                    .text_color(bt.danger),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(14.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(display_title),
                                            )
                                            .child(
                                                div()
                                                    .font_family(font_mono)
                                                    .text_size(px(11.0))
                                                    .text_color(bt.text_muted)
                                                    .child(format!(
                                                        "PDF · {page_str} · {size_str}"
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("Quick Look", ButtonStyle::Prominent, None)
                                            .id(("glim-pdf-ql", pane_key))
                                            .h(px(28.0))
                                            .px(px(11.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.spawn_quick_look(ql_path.clone(), cx);
                                            })),
                                    )
                                    .child(
                                        bt.button("Open in Preview", ButtonStyle::Secondary, None)
                                            .id(("glim-pdf-preview", pane_key))
                                            .h(px(28.0))
                                            .px(px(11.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.spawn_open_in_preview(
                                                    preview_path.clone(),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        bt.ghost(("glim-pdf-reveal", pane_key))
                                            .h(px(28.0))
                                            .px(px(8.0))
                                            .gap(px(4.0))
                                            .text_size(px(11.5))
                                            .text_color(bt.text_muted)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.spawn_reveal_in_finder(
                                                    reveal_path.clone(),
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                bicons::icon(glyph::FolderOpen)
                                                    .size(px(12.0))
                                                    .text_color(bt.text_muted),
                                            )
                                            .child("Finder"),
                                    ),
                            ),
                    )
                    .child(text_preview_card),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("glim-pdf-vp-{pane_key}")),
                    pdf_scroll,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_binary_summary(
        &self,
        buf: &OpenBuffer,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let file_name = file_name_str(&buf.path).to_string();
        let size_str = format_file_size(buf.file_size);
        let ql_path = buf.path.clone();
        let reveal_path = buf.path.clone();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(480.0))
                    .p(px(20.0))
                    .rounded(px(BezelTheme::surface_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .size(px(40.0))
                            .rounded(px(10.0))
                            .bg(bt.ink(0.06))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                bicons::icon(glyph::Archive)
                                    .size(px(20.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child(file_name),
                    )
                    .child(
                        div()
                            .font_family(font_mono)
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .child(format!("Binary file · {size_str}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                bt.button("Quick Look", ButtonStyle::Secondary, None)
                                    .id(("glim-bin-ql", pane_key))
                                    .h(px(26.0))
                                    .px(px(12.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.spawn_quick_look(ql_path.clone(), cx);
                                    })),
                            )
                            .child(
                                bt.button("Reveal in Finder", ButtonStyle::Secondary, None)
                                    .id(("glim-bin-reveal", pane_key))
                                    .h(px(26.0))
                                    .px(px(12.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.spawn_reveal_in_finder(reveal_path.clone(), cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for CodeEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let font_mono = ui_font_mono(&bt);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let active_buf = self.buffers.get(self.active_buf_idx);
        let (cursor_line, cursor_col) = self.editor.read(cx).cursor_line_col();
        let line_count = self.editor.read(cx).line_count();
        let dirty_dot_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.warning
        };
        let workspace_name = self
            .root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Workspace")
            .to_string();
        let outer_width_px = self.root_width_px.get();
        let effective_sidebar_w = if self.sidebar_open {
            effective_sidebar_width(self.sidebar_width_px, outer_width_px)
        } else {
            0.0
        };
        let show_sidebar = self.sidebar_open && effective_sidebar_w > 0.0;
        let is_dragging_sidebar = self.sidebar_dragging && cx.has_active_drag();

        // Always-visible top VS Code Editor Tab Bar (`36px`) with far-left Explorer toggle +
        // scrollable Bezel tab strip (or subtle hint when 0 files are open).
        let toggle_sidebar_btn = bt
            .ghost(("ed-toggle-sidebar", pane_key))
            .size(px(24.0))
            .flex_none()
            .justify_center()
            .when(self.sidebar_open, |el| el.bg(bt.element_active))
            .tooltip(|window, cx| Tooltip::text("Toggle Explorer Sidebar (⌘⌥B)", window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_sidebar(cx);
            }))
            .child(
                bicons::icon(glyph::PanelLeft)
                    .size(px(13.5))
                    .text_color(if self.sidebar_open {
                        bt.text
                    } else {
                        bt.text_muted
                    }),
            );

        let tab_bar_center: AnyElement = if self.buffers.is_empty() {
            div()
                .flex_1()
                .min_w_0()
                .px(px(6.0))
                .text_size(px(11.5))
                .text_color(bt.text_faint)
                .truncate()
                .child("Select a file from Explorer or press ⌘P")
                .into_any_element()
        } else {
            let root_for_tip = self.root_dir.clone();
            let strip = tabs::bar(("ed-tab-strip", pane_key))
                .track_scroll(&self.tab_scroll_handle)
                .children(self.buffers.iter().enumerate().map(|(bi, buf)| {
                    let active = bi == self.active_buf_idx;
                    let name = file_name_str(&buf.path).to_string();
                    let tab_key = SharedString::from(format!("ed-{pane_key}-{bi}"));
                    let group_name = SharedString::from(format!("tab-{tab_key}"));
                    let state = if active {
                        tabs::State::Focused
                    } else {
                        tabs::State::Resting
                    };
                    let tip_path = SharedString::from(
                        buf.path
                            .strip_prefix(&root_for_tip)
                            .unwrap_or(&buf.path)
                            .display()
                            .to_string(),
                    );

                    let close_btn = tabs::close(&bt, tab_key.clone(), tabs::Close::OnHover)
                        .tooltip(|window, cx| Tooltip::text("Close Tab", window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_close_buffer(bi, cx);
                        }));

                    let close_slot: AnyElement = if buf.dirty {
                        div()
                            .relative()
                            .size(px(15.0))
                            .flex_none()
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .group_hover(group_name, |el| el.invisible())
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .rounded_full()
                                            .bg(dirty_dot_color),
                                    ),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(close_btn),
                            )
                            .into_any_element()
                    } else {
                        close_btn.into_any_element()
                    };

                    let label = tabs::Label::new(name)
                        .with_icon(file_type_glyph(&buf.path))
                        .with_close(close_slot);

                    tabs::tab(&bt, tab_key, label, state)
                        .tooltip(move |window, cx| Tooltip::text(tip_path.clone(), window, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_to_buffer(bi, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_close_buffer(bi, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_tab_context_menu(bi, event.position, window, cx);
                            }),
                        )
                }));

            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(strip)
                .into_any_element()
        };

        let tab_bar = div()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .overflow_hidden()
            .px(px(6.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(toggle_sidebar_btn)
            .child(div().w(px(1.0)).h(px(16.0)).flex_none().bg(bt.border_faint))
            .child(tab_bar_center);

        // Sleek 26px Bezel breadcrumbs bar + compact quick actions
        let breadcrumbs_bar = active_buf.map(|buf| {
            let rel = buf.path.strip_prefix(&self.root_dir).unwrap_or(&buf.path);
            let segments: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            let seg_count = segments.len();
            let full_path_str = buf.path.display().to_string();
            let file_glyph = file_type_glyph(&buf.path);

            let mut trail = bt
                .breadcrumb()
                .self_center()
                .items_center()
                .min_w_0()
                .overflow_hidden();
            for (si, seg) in segments.into_iter().enumerate() {
                let is_last = si + 1 == seg_count;
                if si > 0 {
                    trail = trail.child(bt.breadcrumb_separator().flex_shrink_0());
                }
                let copy_path = full_path_str.clone();
                trail = trail.child(
                    bt.breadcrumb_item(seg, is_last)
                        .id(SharedString::from(format!("ed-crumb-{pane_key}-{si}")))
                        .text_size(px(11.5))
                        .whitespace_nowrap()
                        .when(!is_last, |el| el.min_w_0().truncate())
                        .when(is_last, |el| {
                            el.flex_shrink_0()
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .tooltip(|window, cx| {
                                    Tooltip::text("Click to copy file path", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_path.clone(),
                                    ));
                                    this.show_notice(
                                        NoticeKind::Success,
                                        "Copied file path".to_string(),
                                        true,
                                        cx,
                                    );
                                }))
                        }),
                );
            }

            let format_badge = div()
                .flex_none()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(bt.accent.opacity(0.12))
                .border_1()
                .border_color(bt.accent.opacity(0.24))
                .font_family(font_mono.clone())
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.accent)
                .child(format_badge_label(buf));

            let modes = available_view_modes(
                buf.file_kind,
                buf.data_grid.is_some(),
                buf.is_text_editable,
            );
            let mode_pill_bar = (modes.len() > 1).then(|| {
                let mut bar = bt
                    .control_group()
                    .items_center()
                    .self_center()
                    .flex_none();
                for (mi, (mode, label)) in modes.into_iter().enumerate() {
                    let active = buf.view_mode == mode;
                    bar = bar.child(
                        bt.toggle_group_item(label, active)
                            .id(SharedString::from(format!("glim-mode-{pane_key}-{mi}")))
                            .px(px(7.0))
                            .py(px(1.5))
                            .text_size(px(10.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_active_view_mode(mode, cx);
                            })),
                    );
                }
                bar
            });

            let save_style = if buf.dirty {
                ButtonStyle::Prominent
            } else {
                ButtonStyle::Ghost
            };
            let save_btn = buf.is_text_editable.then(|| {
                if buf.dirty {
                    bt.button("Save", save_style, None)
                        .id(("ed-save", pane_key))
                        .h(px(20.0))
                        .px(px(8.0))
                        .text_size(px(11.0))
                        .gap(px(4.0))
                        .tooltip(|window, cx| Tooltip::text("Save File (⌘S)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_active_buffer(cx);
                        }))
                        .into_any_element()
                } else {
                    bt.ghost(("ed-save", pane_key))
                        .h(px(20.0))
                        .px(px(6.0))
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .tooltip(|window, cx| Tooltip::text("Save File (⌘S)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_active_buffer(cx);
                        }))
                        .child(
                            bicons::icon(glyph::Check)
                                .size(px(11.5))
                                .text_color(bt.text_faint),
                        )
                        .child("Saved")
                        .into_any_element()
                }
            });

            let show_find_btn = buf.is_text_editable
                || matches!(
                    buf.view_mode,
                    GlimViewMode::Table | GlimViewMode::JsonInspector
                );

            div()
                .w_full()
                .h(px(30.0))
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(10.0))
                .bg(bt.surface)
                .border_b_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            bicons::icon(file_glyph)
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(bt.text_muted),
                        )
                        .child(trail)
                        .child(format_badge),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .children(mode_pill_bar)
                        .when(show_find_btn, |el| {
                            el.child(
                                bt.ghost(("ed-find", pane_key))
                                    .size(px(20.0))
                                    .justify_center()
                                    .when(self.find.open, |el| el.bg(bt.element_active))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Find / Filter (⌘F)", window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_or_focus_find(window, cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::Search)
                                            .size(px(12.0))
                                            .text_color(if self.find.open {
                                                bt.text
                                            } else {
                                                bt.text_muted
                                            }),
                                    ),
                            )
                        })
                        .children(save_btn)
                        .child(
                            bt.ghost(("ed-ask-agent", pane_key))
                                .h(px(20.0))
                                .px(px(6.0))
                                .gap(px(4.0))
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .tooltip(|window, cx| {
                                    Tooltip::text("Ask Coding Agent about this file", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ask_agent_about_active(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Sparkles)
                                        .size(px(11.5))
                                        .text_color(bt.text_muted),
                                )
                                .child("Ask Agent"),
                        ),
                )
        });

        // External disk change warning strip (`bt.warning_strip`)
        let disk_change_strip = active_buf
            .filter(|buf| buf.disk_changed_externally)
            .map(|buf| {
                let name = file_name_str(&buf.path).to_string();
                div()
                    .w_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        bt.warning_strip(format!("File changed on disk — {name}"))
                            .mt_0()
                            .py(px(7.0))
                            .px(px(10.0))
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_none()
                                    .ml_auto()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("Reload", ButtonStyle::Prominent, None)
                                            .id(("ed-disk-reload", pane_key))
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reload_active_buffer_from_disk(cx);
                                            })),
                                    )
                                    .child(
                                        bt.button("Keep Mine", ButtonStyle::Secondary, None)
                                            .id(("ed-disk-keep", pane_key))
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.keep_local_active_buffer(cx);
                                            })),
                                    ),
                            ),
                    )
            });

        // Inline dirty-tab close confirmation bar
        let close_confirm_bar = self.pending_close_idx.and_then(|idx| {
            let buf = self.buffers.get(idx)?;
            let name = file_name_str(&buf.path).to_string();
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        bt.warning_strip(format!("Unsaved changes in {name}"))
                            .mt_0()
                            .py(px(7.0))
                            .px(px(10.0))
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_none()
                                    .ml_auto()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("Save & Close", ButtonStyle::Prominent, None)
                                            .id(("ed-confirm-save", pane_key))
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.save_buffer_at(idx, true, cx);
                                            })),
                                    )
                                    .child(
                                        bt.button("Discard", ButtonStyle::Destructive, None)
                                            .id(("ed-confirm-discard", pane_key))
                                            .h(px(22.0))
                                            .px(px(9.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.force_close_buffer(idx, cx);
                                            })),
                                    )
                                    .child(
                                        bt.ghost(("ed-confirm-cancel", pane_key))
                                            .h(px(22.0))
                                            .px(px(8.0))
                                            .text_size(px(11.0))
                                            .text_color(bt.text_muted)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_close_idx = None;
                                                cx.notify();
                                            }))
                                            .child("Cancel"),
                                    ),
                            ),
                    ),
            )
        });

        // Find & Replace Bar (`⌘F` / `⌥⌘F`) built on `bt.surface_overlay` + `bt.control_group()`
        let find_bar = self.find.open.then(|| {
            let has_query = !self.find.query.is_empty();
            let match_count = self.find.matches.len();
            let invalid_regex = match &self.find.status {
                FindPatternStatus::InvalidRegex(msg) => Some(msg.clone()),
                FindPatternStatus::Valid => None,
            };
            let is_no_matches = invalid_regex.is_none() && has_query && match_count == 0;
            let counter_label = if !has_query || invalid_regex.is_some() {
                String::new()
            } else if match_count == 0 {
                "0 / 0".to_string()
            } else {
                let current = self.find.current_idx.unwrap_or(0) + 1;
                format!("{current} / {match_count}")
            };
            let input_border = if invalid_regex.is_some() || is_no_matches {
                bt.danger.opacity(0.6)
            } else {
                bt.border
            };

            let replace_toggle_glyph = if self.find.replace_open {
                glyph::ChevronDown
            } else {
                glyph::ChevronRight
            };

            let find_row = div()
                .w_full()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    bt.ghost(("ed-toggle-replace", pane_key))
                        .size(px(22.0))
                        .justify_center()
                        .tooltip(|window, cx| Tooltip::text("Toggle Replace (⌥⌘F)", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.find.replace_open = !this.find.replace_open;
                            if this.find.replace_open {
                                this.replace_input.update(cx, |input, cx| {
                                    input.focus(window, cx);
                                });
                            }
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(replace_toggle_glyph)
                                .size(px(12.5))
                                .text_color(bt.text_muted),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .max_w(px(260.0))
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(input_border)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            bicons::icon(glyph::Search)
                                .size(px(12.0))
                                .text_color(if invalid_regex.is_some() {
                                    bt.danger
                                } else {
                                    bt.text_muted
                                }),
                        )
                        .child(div().flex_1().min_w_0().child(self.find_input.clone())),
                )
                .child(
                    bt.control_group()
                        .items_center()
                        .self_center()
                        .flex_none()
                        .child(
                            bt.toggle_group_item("Aa", self.find.case_sensitive)
                                .id(("ed-find-case", pane_key))
                                .px(px(6.0))
                                .py(px(2.0))
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .tooltip(|window, cx| Tooltip::text("Match Case", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.find.case_sensitive = !this.find.case_sensitive;
                                    this.recompute_find_matches(true, cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            bt.toggle_group_item(".*", self.find.use_regex)
                                .id(("ed-find-regex", pane_key))
                                .px(px(6.0))
                                .py(px(2.0))
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Use Regular Expression", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.find.use_regex = !this.find.use_regex;
                                    this.recompute_find_matches(true, cx);
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(invalid_regex, |el, err_msg| {
                    let tip = err_msg.clone();
                    el.child(
                        div()
                            .id(("ed-find-regex-err", pane_key))
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(bt.danger.opacity(0.12))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.danger)
                            .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                            .child("Invalid regex"),
                    )
                })
                .when(!counter_label.is_empty(), |el| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .when(is_no_matches, |d| d.bg(bt.danger.opacity(0.10)))
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_no_matches {
                                bt.danger
                            } else {
                                bt.text_muted
                            })
                            .child(counter_label),
                    )
                })
                .child(
                    bt.control_group()
                        .items_center()
                        .self_center()
                        .flex_none()
                        .child(
                            bt.ghost(("ed-find-prev", pane_key))
                                .size(px(22.0))
                                .justify_center()
                                .tooltip(|window, cx| {
                                    Tooltip::text("Previous Match (⇧↵)", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.find_step(-1, cx)))
                                .child(
                                    bicons::icon(glyph::ChevronUp)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                ),
                        )
                        .child(
                            bt.ghost(("ed-find-next", pane_key))
                                .size(px(22.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Next Match (↵)", window, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.find_step(1, cx)))
                                .child(
                                    bicons::icon(glyph::ChevronDown)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                )
                .child(
                    bt.ghost(("ed-find-close", pane_key))
                        .ml_auto()
                        .size(px(22.0))
                        .justify_center()
                        .tooltip(|window, cx| Tooltip::text("Close Find (Esc)", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_find(window, cx);
                        }))
                        .child(bicons::icon(glyph::X).size(px(12.0)).text_color(bt.text_muted)),
                );

            let replace_row = self.find.replace_open.then(|| {
                let can_replace = self.find.current_idx.is_some();
                let can_replace_all = !self.find.matches.is_empty();
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(22.0)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(140.0))
                            .max_w(px(260.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Replace)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(div().flex_1().min_w_0().child(self.replace_input.clone())),
                    )
                    .child(
                        bt.control_group()
                            .items_center()
                            .self_center()
                            .flex_none()
                            .child(
                                bt.ghost(("ed-replace-one", pane_key))
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .gap(px(4.0))
                                    .text_size(px(11.0))
                                    .text_color(if can_replace {
                                        bt.text
                                    } else {
                                        bt.text_faint
                                    })
                                    .when(!can_replace, |el| el.cursor_default().opacity(0.45))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Replace Current Match (↵)", window, cx)
                                    })
                                    .when(can_replace, |el| {
                                        el.on_click(cx.listener(|this, _, _, cx| {
                                            this.replace_current_match(cx);
                                        }))
                                    })
                                    .child(
                                        bicons::icon(glyph::Replace)
                                            .size(px(11.5))
                                            .text_color(if can_replace {
                                                bt.text_muted
                                            } else {
                                                bt.text_faint
                                            }),
                                    )
                                    .child("Replace"),
                            )
                            .child(
                                bt.ghost(("ed-replace-all", pane_key))
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .gap(px(4.0))
                                    .text_size(px(11.0))
                                    .text_color(if can_replace_all {
                                        bt.text
                                    } else {
                                        bt.text_faint
                                    })
                                    .when(!can_replace_all, |el| el.cursor_default().opacity(0.45))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Replace All Matches", window, cx)
                                    })
                                    .when(can_replace_all, |el| {
                                        el.on_click(cx.listener(|this, _, _, cx| {
                                            this.replace_all_matches_in_editor(cx);
                                        }))
                                    })
                                    .child(
                                        bicons::icon(glyph::ReplaceAll)
                                            .size(px(11.5))
                                            .text_color(if can_replace_all {
                                                bt.text_muted
                                            } else {
                                                bt.text_faint
                                            }),
                                    )
                                    .child("Replace All"),
                            ),
                    )
            });

            div()
                .w_full()
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(6.0))
                .bg(if bt.appearance.is_dark() {
                    bt.surface_overlay
                } else {
                    bt.surface
                })
                .border_b_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .gap(px(5.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" && event.keystroke.modifiers.shift {
                        this.find_step(-1, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(find_row)
                .children(replace_row)
        });

        // Optional status notice strip (save confirmation / errors / copy path)
        let notice_strip = self.status_notice.clone().map(|notice| {
            let dismiss_btn = bt
                .ghost(("ed-banner-dismiss", pane_key))
                .size(px(20.0))
                .justify_center()
                .ml_auto()
                .on_click(cx.listener(|this, _, _, cx| this.dismiss_notice(cx)))
                .child(bicons::icon(glyph::X).size(px(11.0)).text_color(bt.text_muted));

            let strip: AnyElement = match notice.kind {
                NoticeKind::Danger => bt
                    .error_strip(notice.message)
                    .mt_0()
                    .py(px(6.0))
                    .px(px(10.0))
                    .items_center()
                    .child(dismiss_btn)
                    .into_any_element(),
                NoticeKind::Warning => bt
                    .warning_strip(notice.message)
                    .mt_0()
                    .py(px(6.0))
                    .px(px(10.0))
                    .items_center()
                    .child(dismiss_btn)
                    .into_any_element(),
                NoticeKind::Success => div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(BezelTheme::surface_radius()))
                    .border_1()
                    .border_color(bt.success.opacity(0.24))
                    .bg(bt.success.opacity(0.08))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.success_muted)
                    .child(
                        bicons::icon(glyph::Check)
                            .size(px(13.0))
                            .text_color(bt.success),
                    )
                    .child(div().min_w_0().flex_1().child(notice.message))
                    .child(dismiss_btn)
                    .into_any_element(),
                NoticeKind::Info => div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(BezelTheme::surface_radius()))
                    .border_1()
                    .border_color(bt.border)
                    .bg(bt.surface_card)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child(div().min_w_0().flex_1().child(notice.message))
                    .child(dismiss_btn)
                    .into_any_element(),
            };

            div()
                .w_full()
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(10.0))
                .py(px(5.0))
                .bg(bt.surface)
                .border_b_1()
                .border_color(bt.border_faint)
                .child(strip)
        });

        // Main Glim multi-format viewer / editor surface OR Bezel empty state
        let body: AnyElement = if let Some(buf) = active_buf {
            self.render_glim_body(buf, pane_key, &bt, cx)
        } else if let Some(loading) = &self.loading_path {
            let name = file_name_str(loading).to_string();
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::Code,
                    format!("Opening {name}…"),
                    "Loading file contents asynchronously…",
                ))
                .into_any_element()
        } else {
            let quick_open_card: AnyElement = if self.quick_open_loading {
                div()
                    .py(px(10.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("Scanning project files…")
                    .into_any_element()
            } else if self.quick_open_files.is_empty() {
                div()
                    .py(px(8.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("No project files found in this folder.")
                    .into_any_element()
            } else if self.quick_open_results.is_empty() {
                div()
                    .py(px(8.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("No matching files. Try a different name or path.")
                    .into_any_element()
            } else {
                let root = self.root_dir.clone();
                let hover_bg = bt.element_hover;
                let list_rows = div()
                    .id(("ed-quick-open-list", pane_key))
                    .w_full()
                    .max_h(px(280.0))
                    .p(px(5.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .children(
                        self.quick_open_results
                            .iter()
                            .enumerate()
                            .map(|(fi, rel_path)| {
                                let abs_path = root.join(rel_path);
                                let rel_p = Path::new(rel_path);
                                let file_label = file_name_str(rel_p).to_string();
                                let parent_dir = rel_p
                                    .parent()
                                    .map(|p| p.display().to_string())
                                    .filter(|s| !s.is_empty());
                                let item_glyph = file_type_glyph(rel_p);

                                div()
                                    .id(SharedString::from(format!("ed-qo-{pane_key}-{fi}")))
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_file(abs_path.clone(), Some(1), cx);
                                    }))
                                    .child(
                                        bicons::icon(item_glyph)
                                            .size(px(13.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Callout)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text)
                                            .whitespace_nowrap()
                                            .child(file_label),
                                    )
                                    .when_some(parent_dir, |row, dir| {
                                        row.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_style(TextStyle::Caption)
                                                .font_family(font_mono.clone())
                                                .text_color(bt.text_faint)
                                                .child(dir),
                                        )
                                    })
                            }),
                    );

                div()
                    .w_full()
                    .max_w(px(460.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(bt.border)
                    .overflow_hidden()
                    .child(scroll::Viewport::new(
                        SharedString::from(format!("ed-qo-vp-{pane_key}")),
                        list_rows,
                        Axis::Vertical,
                    ))
                    .into_any_element()
            };

            div()
                .id(("ed-empty-scroll", pane_key))
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .px(px(20.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .my_auto()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bt.empty_state(
                                glyph::Code,
                                "No file open",
                                "Select a file in the Explorer sidebar, pick one below, or press ⌘P to fuzzy-open.",
                            )
                            .py(px(14.0)),
                        )
                        .child(
                            div()
                                .w_full()
                                .max_w(px(460.0))
                                .child(self.quick_open_input.clone()),
                        )
                        .child(quick_open_card),
                )
                .into_any_element()
        };

        // Full-width VS Code Bottom Status Bar spanning across BOTH sidebar + editor (always visible).
        let explorer_status_btn = bt
            .ghost(("ed-status-explorer", pane_key))
            .flex_shrink_0()
            .h(px(20.0))
            .px(px(6.0))
            .gap(px(5.0))
            .whitespace_nowrap()
            .font_family(font_mono.clone())
            .text_size(px(11.0))
            .text_color(if self.sidebar_open {
                bt.text
            } else {
                bt.text_muted
            })
            .tooltip(|window, cx| Tooltip::text("Toggle Explorer Sidebar (⌘⌥B)", window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_sidebar(cx);
            }))
            .child(
                bicons::icon(glyph::PanelLeft)
                    .size(px(11.5))
                    .text_color(if self.sidebar_open {
                        bt.text
                    } else {
                        bt.text_muted
                    }),
            )
            .child(workspace_name);

        let status_left_extra: AnyElement = if let Some(buf) = active_buf {
            if !buf.view_mode.shows_text_editor() {
                let left_summary = glim_status_summary(buf);
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .font_family(font_mono.clone())
                    .text_color(bt.text_muted)
                    .child(left_summary)
                    .into_any_element()
            } else {
                let line_col_control: AnyElement = if self.goto_line_open {
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child("Go to line:"),
                        )
                        .child(
                            div()
                                .w(px(68.0))
                                .h(px(20.0))
                                .px(px(6.0))
                                .rounded(px(4.0))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border_strong)
                                .flex()
                                .items_center()
                                .child(self.goto_line_input.clone()),
                        )
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child(format!("/ {line_count}")),
                        )
                        .into_any_element()
                } else {
                    bt.ghost(("ed-status-lncol", pane_key))
                        .flex_shrink_0()
                        .h(px(20.0))
                        .px(px(6.0))
                        .whitespace_nowrap()
                        .font_family(font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .tooltip(|window, cx| Tooltip::text("Go to Line (⌘G)", window, cx))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_goto_line(window, cx);
                        }))
                        .child(format!("Ln {cursor_line}, Col {cursor_col}"))
                        .into_any_element()
                };

                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(line_col_control)
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_color(bt.text_faint)
                            .child("·"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child(format!("{line_count} lines")),
                    )
                    .into_any_element()
            }
        } else {
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .font_family(font_mono.clone())
                .text_color(bt.text_faint)
                .child("Ready")
                .into_any_element()
        };

        let status_right: Option<AnyElement> = active_buf.map(|buf| {
            let size_label = format_file_size(buf.file_size);
            if !buf.view_mode.shows_text_editor() {
                let kind_label = format_badge_label(buf);
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child(kind_label),
                    )
                    .child(div().whitespace_nowrap().text_color(bt.text_faint).child("·"))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child(size_label),
                    )
                    .into_any_element()
            } else {
                let lang_label = buf.language.as_deref().unwrap_or("plain text").to_string();
                let eol_label = line_ending_label(buf.line_ending);
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child(lang_label),
                    )
                    .child(div().whitespace_nowrap().text_color(bt.text_faint).child("·"))
                    .child(
                        bt.ghost(("ed-status-eol", pane_key))
                            .h(px(20.0))
                            .px(px(6.0))
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .tooltip(|window, cx| {
                                Tooltip::text("Toggle line ending (LF / CRLF)", window, cx)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_active_line_ending(cx);
                            }))
                            .child(eol_label),
                    )
                    .child(div().whitespace_nowrap().text_color(bt.text_faint).child("·"))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child("UTF-8"),
                    )
                    .child(div().whitespace_nowrap().text_color(bt.text_faint).child("·"))
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family(font_mono.clone())
                            .text_color(bt.text_muted)
                            .child(size_label),
                    )
                    .into_any_element()
            }
        });

        let status_bar = bt
            .status_bar()
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(bt.surface)
            .justify_between()
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(explorer_status_btn)
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_color(bt.text_faint)
                            .child("·"),
                    )
                    .child(status_left_extra),
            )
            .children(status_right);

        // VS Code Left Sidebar Column: Collapsible OPEN EDITORS + Embedded FileExplorerView
        let sidebar_col: Option<AnyElement> = show_sidebar.then(|| {
            let hover_bg = bt.element_hover;
            let open_editors_section: Option<AnyElement> = (!self.buffers.is_empty()).then(|| {
                let mut name_counts: HashMap<&str, usize> = HashMap::new();
                for buf in &self.buffers {
                    *name_counts.entry(file_name_str(&buf.path)).or_insert(0) += 1;
                }
                let header_group = SharedString::from(format!("ed-oe-hdr-{pane_key}"));
                let chevron_glyph = if self.open_editors_expanded {
                    glyph::ChevronDown
                } else {
                    glyph::ChevronRight
                };

                let open_editors_header = div()
                    .w_full()
                    .h(px(26.0))
                    .flex_shrink_0()
                    .px(px(8.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .group(header_group.clone())
                    .child(
                        div()
                            .id(("ed-oe-toggle", pane_key))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_editors_expanded = !this.open_editors_expanded;
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(chevron_glyph)
                                    .size(px(11.0))
                                    .flex_none()
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text_muted)
                                    .truncate()
                                    .child("OPEN EDITORS"),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(4.5))
                                    .py(px(0.5))
                                    .rounded(px(4.0))
                                    .bg(bt.ink(0.06))
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_muted)
                                    .child(self.buffers.len().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id(("ed-oe-close-all", pane_key))
                            .flex_none()
                            .size(px(20.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(0.0)
                            .group_hover(header_group, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Close All Editors", window, cx))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_all_buffers(cx);
                            }))
                            .child(
                                bicons::icon(glyph::FileX)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    );

                let open_editors_list: Option<AnyElement> = self.open_editors_expanded.then(|| {
                    let root_for_hint = self.root_dir.clone();
                    let accent_bar = bt.accent;
                    let active_bg = bt.element_active;

                    let rows = div()
                        .id(("ed-oe-list", pane_key))
                        .w_full()
                        .max_h(px(160.0))
                        .py(px(3.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .children(self.buffers.iter().enumerate().map(|(bi, buf)| {
                            let active = bi == self.active_buf_idx;
                            let name = file_name_str(&buf.path).to_string();
                            let is_dup = name_counts.get(name.as_str()).copied().unwrap_or(0) > 1;
                            let parent_hint = is_dup.then(|| {
                                let rel = buf.path.strip_prefix(&root_for_hint).unwrap_or(&buf.path);
                                rel.parent()
                                    .and_then(|p| p.to_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("")
                                    .to_string()
                            }).filter(|s| !s.is_empty());
                            let row_group =
                                SharedString::from(format!("ed-oe-row-{pane_key}-{bi}"));
                            let icon_color = if active { bt.text } else { bt.text_muted };

                            let close_x_btn = div()
                                .id(SharedString::from(format!("ed-oe-x-{pane_key}-{bi}")))
                                .size(px(16.0))
                                .rounded(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .opacity(0.0)
                                .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                .hover(move |s| s.bg(hover_bg))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.request_close_buffer(bi, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                );

                            let right_slot: AnyElement = if buf.dirty {
                                div()
                                    .relative()
                                    .size(px(16.0))
                                    .flex_none()
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .group_hover(row_group.clone(), |s| s.invisible())
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(dirty_dot_color),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(close_x_btn),
                                    )
                                    .into_any_element()
                            } else {
                                close_x_btn.into_any_element()
                            };

                            div()
                                .id(SharedString::from(format!("ed-oe-item-{pane_key}-{bi}")))
                                .w_full()
                                .h(px(24.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .cursor_pointer()
                                .group(row_group)
                                .border_l_2()
                                .border_color(if active {
                                    accent_bar
                                } else {
                                    gpui::transparent_black()
                                })
                                .when(active, |el| el.bg(active_bg))
                                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.switch_to_buffer(bi, cx);
                                }))
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.request_close_buffer(bi, cx);
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_tab_context_menu(bi, event.position, window, cx);
                                    }),
                                )
                                .child(
                                    bicons::icon(file_type_glyph(&buf.path))
                                        .size(px(12.5))
                                        .flex_none()
                                        .text_color(icon_color),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if active { bt.text } else { bt.text_muted })
                                        .child(name),
                                )
                                .when_some(parent_hint, |el, hint| {
                                    el.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .child(hint),
                                    )
                                })
                                .when(!is_dup, |el| el.child(div().flex_1()))
                                .child(right_slot)
                        }));

                    div()
                        .w_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .child(
                            scroll::Viewport::new(
                                SharedString::from(format!("ed-oe-vp-{pane_key}")),
                                rows,
                                Axis::Vertical,
                            )
                            .track_scroll(&self.open_editors_scroll),
                        )
                        .into_any_element()
                });

                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(open_editors_header)
                    .children(open_editors_list)
                    .into_any_element()
            });

            div()
                .w(px(effective_sidebar_w))
                .h_full()
                .flex_shrink_0()
                .bg(bt.surface)
                .border_r_1()
                .border_color(bt.border)
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(open_editors_section)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(self.explorer.clone()),
                )
                .into_any_element()
        });

        // Vertical 4px resize sash between Explorer sidebar and Editor column
        let sidebar_sash: Option<AnyElement> = show_sidebar.then(|| {
            let drag_view = cx.entity().clone();
            let accent = bt.accent;
            let sash_group = SharedString::from(format!("ed-sash-{pane_key}"));

            div()
                .id(("ed-sidebar-sash", pane_key))
                .w(px(4.0))
                .h_full()
                .flex_shrink_0()
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .items_center()
                .justify_center()
                .group(sash_group.clone())
                .on_drag(EditorSidebarDrag { pane_key }, move |_, _, _, cx| {
                    drag_view.update(cx, |this, cx| {
                        this.sidebar_dragging = true;
                        cx.notify();
                    });
                    cx.new(|_| Empty)
                })
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    let is_double = match event {
                        ClickEvent::Mouse(mouse) => {
                            mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                        }
                        _ => false,
                    };
                    if is_double {
                        this.sidebar_width_px = DEFAULT_SIDEBAR_WIDTH_PX;
                        this.sidebar_dragging = false;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w(px(2.0))
                        .h_full()
                        .when(is_dragging_sidebar, move |s| s.bg(accent))
                        .group_hover(sash_group, move |s| s.bg(accent)),
                )
                .into_any_element()
        });

        // Right Editor Column
        let editor_col = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    let editor_visible = this
                        .buffers
                        .get(this.active_buf_idx)
                        .is_some_and(|b| b.is_text_editable && b.view_mode.shows_text_editor());
                    if editor_visible && !this.find.open && !this.goto_line_open {
                        this.editor.update(cx, |ed, cx| ed.focus(window, cx));
                    } else {
                        window.focus(&this.focus_handle, cx);
                    }
                    this.check_active_buffer_disk_change(cx);
                    cx.emit(CodeEditorEvent::Focused(pane_id));
                }),
            )
            .child(tab_bar)
            .children(breadcrumbs_bar)
            .children(disk_change_strip)
            .children(close_confirm_bar)
            .children(find_bar)
            .children(notice_strip)
            .child(body);

        // Non-oscillating outer width probe (same pattern as TerminalView::root_width_px)
        let root_width_probe = {
            let root_width_cell = Rc::clone(&self.root_width_px);
            let prev_effective_w = effective_sidebar_w;
            let desired_w = self.sidebar_width_px;
            let sidebar_open = self.sidebar_open;
            let weak_self = cx.entity().downgrade();
            canvas(
                move |bounds, _window, cx| {
                    let zoom = crate::theme::app_zoom().max(0.1);
                    let next_w = f32::from(bounds.size.width) / zoom;
                    let prev_w = root_width_cell.get();
                    if (next_w - prev_w).abs() > 1.0 {
                        root_width_cell.set(next_w);
                        if sidebar_open {
                            let next_effective_w = effective_sidebar_width(desired_w, next_w);
                            if (next_effective_w - prev_effective_w).abs() > 1.0 {
                                let _ = weak_self.update(cx, |_, cx| cx.notify());
                            }
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .w_full()
            .h(gpui::px(0.0))
            .flex_none()
        };

        let context_menu_el = if cx.try_global::<BezelTheme>().is_some() {
            self.context_menu.render(
                SharedString::from(format!("ed-tab-menu-{pane_key}")),
                |view| &mut view.context_menu,
                window,
                cx,
            )
        } else {
            None
        };

        div()
            .id(("code-editor-view", pane_key))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(font_sans)
            .track_focus(&self.focus_handle)
            .when(is_dragging_sidebar, |el| {
                el.cursor(CursorStyle::ResizeLeftRight)
            })
            .on_action(cx.listener(|this, _: &ToggleFind, window, cx| {
                this.toggle_or_focus_find(window, cx);
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_drag_move::<EditorSidebarDrag>(cx.listener(
                move |this, event: &DragMoveEvent<EditorSidebarDrag>, _, cx| {
                    if event.drag(cx).pane_key != pane_key {
                        return;
                    }
                    let zoom = crate::theme::app_zoom().max(0.1);
                    let outer_w = f32::from(event.bounds.size.width) / zoom;
                    let raw_w = f32::from(event.event.position.x - event.bounds.origin.x) / zoom;
                    let capped = effective_sidebar_width(raw_w, outer_w);
                    let next_w = if capped >= MIN_SIDEBAR_WIDTH_PX {
                        capped
                    } else {
                        MIN_SIDEBAR_WIDTH_PX
                    };
                    let width_changed = (this.sidebar_width_px - next_w).abs() > 0.5;
                    if !this.sidebar_dragging || width_changed {
                        this.sidebar_dragging = true;
                        if width_changed {
                            this.sidebar_width_px = next_w;
                        }
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.sidebar_dragging) {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if std::mem::take(&mut this.sidebar_dragging) {
                        cx.notify();
                    }
                }),
            )
            .child(root_width_probe)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .children(sidebar_col)
                    .children(sidebar_sash)
                    .child(editor_col),
            )
            .child(status_bar)
            .children(context_menu_el)
    }
}

/// Computes the rendered Explorer sidebar width in logical pixels, clamping to
/// `MIN_SIDEBAR_WIDTH_PX..=MAX_SIDEBAR_WIDTH_PX` (`170..=440`) and capping safely so the
/// editor column always keeps at least `MIN_EDITOR_BREATHING_ROOM_PX` (`280px`) of space.
fn effective_sidebar_width(desired_px: f32, outer_width_px: f32) -> f32 {
    let base = if desired_px.is_finite() {
        desired_px.clamp(MIN_SIDEBAR_WIDTH_PX, MAX_SIDEBAR_WIDTH_PX)
    } else {
        DEFAULT_SIDEBAR_WIDTH_PX
    };
    if !outer_width_px.is_finite() || outer_width_px <= 0.0 {
        return base;
    }
    let max_for_pane = (outer_width_px - MIN_EDITOR_BREATHING_ROOM_PX).max(0.0);
    base.min(max_for_pane)
}

/// Returns `true` only for `⌘⌥B` (platform + alt, without control or shift), leaving plain
/// `⌘B` untouched for the global workspace sidebar toggle.
fn is_toggle_sidebar_shortcut(key: &str, modifiers: Modifiers) -> bool {
    modifiers.platform
        && modifiers.alt
        && !modifiers.control
        && !modifiers.shift
        && key.eq_ignore_ascii_case("b")
}

fn file_name_str(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
}

fn file_type_glyph(path: &Path) -> &'static [u8] {
    match classify_file_kind(path) {
        GlimFileKind::Markdown => return glyph::BookOpen,
        GlimFileKind::Csv | GlimFileKind::Tsv => return glyph::Grid3x3,
        GlimFileKind::Json => return glyph::FileBraces,
        GlimFileKind::Image => return glyph::Image,
        GlimFileKind::Sqlite => return glyph::Database,
        GlimFileKind::Pdf => return glyph::FileText,
        GlimFileKind::Binary => return glyph::Archive,
        GlimFileKind::StructuredConfig => return glyph::FileCog,
        GlimFileKind::Code => {}
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "h" | "cpp" | "java" | "rb"
            | "swift" | "kt",
        ) => glyph::FileCode,
        Some("sh" | "bash" | "zsh" | "fish") => glyph::FileTerminal,
        Some("sql") => glyph::Database,
        Some("html" | "htm" | "xml") => glyph::CodeXml,
        Some("css" | "scss" | "sass" | "less") => glyph::Palette,
        Some("rst" | "adoc") => glyph::BookOpen,
        Some("lock") => glyph::FileCog,
        _ => glyph::FileText,
    }
}

fn normalize_external_path_syntax(path: &Path) -> Option<PathBuf> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() || bytes.iter().any(|&b| matches!(b, b'\0' | b'\r' | b'\n')) {
        return None;
    }
    if path.is_relative() && bytes.first() == Some(&b'-') {
        Some(Path::new(".").join(path))
    } else {
        Some(path.to_path_buf())
    }
}

fn sanitize_external_path(path: &Path) -> Option<PathBuf> {
    let normalized = normalize_external_path_syntax(path)?;
    normalized.exists().then_some(normalized)
}

fn reveal_path_in_explorer(path: &Path) {
    let Some(safe_path) = sanitize_external_path(path) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg("-R")
            .arg("--")
            .arg(&safe_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let target = safe_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(&safe_path);
        let safe_target = sanitize_external_path(target).unwrap_or_else(|| safe_path.clone());
        let _ = Command::new("xdg-open")
            .arg(&safe_target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer")
            .arg(format!("/select,{}", safe_path.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn open_with_quick_look(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let Some(safe_path) = sanitize_external_path(path) else {
            return;
        };
        let _ = Command::new("qlmanage")
            .arg("-p")
            .arg(&safe_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        open_with_system_default(path);
    }
}

fn open_with_system_default(path: &Path) {
    let Some(safe_path) = sanitize_external_path(path) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg("--")
            .arg(&safe_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open")
            .arg(&safe_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer")
            .arg(&safe_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn default_view_mode_for_kind(kind: GlimFileKind, is_text_editable: bool) -> GlimViewMode {
    match kind {
        GlimFileKind::Markdown => GlimViewMode::MarkdownPreview,
        GlimFileKind::Csv | GlimFileKind::Tsv => GlimViewMode::Table,
        GlimFileKind::Json => GlimViewMode::JsonInspector,
        GlimFileKind::Image => GlimViewMode::ImagePreview,
        GlimFileKind::Sqlite => GlimViewMode::SqlitePreview,
        GlimFileKind::Pdf => GlimViewMode::PdfPreview,
        GlimFileKind::Code | GlimFileKind::StructuredConfig => {
            if is_text_editable {
                GlimViewMode::Source
            } else {
                GlimViewMode::BinarySummary
            }
        }
        GlimFileKind::Binary => GlimViewMode::BinarySummary,
    }
}

fn available_view_modes(
    kind: GlimFileKind,
    has_data_grid: bool,
    is_text_editable: bool,
) -> Vec<(GlimViewMode, &'static str)> {
    match kind {
        GlimFileKind::Markdown => {
            let mut modes = vec![(GlimViewMode::MarkdownPreview, "Preview")];
            if is_text_editable {
                modes.push((GlimViewMode::MarkdownSplit, "Split"));
                modes.push((GlimViewMode::Source, "Source"));
            }
            modes
        }
        GlimFileKind::Csv | GlimFileKind::Tsv => {
            let mut modes = vec![(GlimViewMode::Table, "Table"), (GlimViewMode::Chart, "Chart")];
            if is_text_editable {
                modes.push((GlimViewMode::Source, "Raw"));
            }
            modes
        }
        GlimFileKind::Json => {
            let mut modes = vec![(GlimViewMode::JsonInspector, "Inspector")];
            if has_data_grid {
                modes.push((GlimViewMode::Table, "Table"));
            }
            if is_text_editable {
                modes.push((GlimViewMode::Source, "Raw"));
            }
            modes
        }
        GlimFileKind::Image => {
            let mut modes = vec![(GlimViewMode::ImagePreview, "Preview")];
            if is_text_editable {
                modes.push((GlimViewMode::Source, "Source"));
            }
            modes
        }
        GlimFileKind::Sqlite => vec![(GlimViewMode::SqlitePreview, "Database")],
        GlimFileKind::Pdf => vec![(GlimViewMode::PdfPreview, "PDF")],
        GlimFileKind::Code | GlimFileKind::StructuredConfig => {
            if is_text_editable {
                vec![(GlimViewMode::Source, "Code")]
            } else {
                vec![(GlimViewMode::BinarySummary, "Binary")]
            }
        }
        GlimFileKind::Binary => vec![(GlimViewMode::BinarySummary, "Binary")],
    }
}

fn clamp_image_zoom(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    ((scale.clamp(MIN_IMAGE_ZOOM, MAX_IMAGE_ZOOM) * 100.0).round()) / 100.0
}

fn step_image_zoom(current: ImageZoomMode, delta: f32) -> ImageZoomMode {
    let base = match current {
        ImageZoomMode::Fit => 1.0,
        ImageZoomMode::Scale(s) => clamp_image_zoom(s),
    };
    ImageZoomMode::Scale(clamp_image_zoom(base + delta))
}

fn filter_json_nodes<'a>(nodes: &'a [GlimJsonNode], query: &str) -> Vec<&'a GlimJsonNode> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return nodes.iter().collect();
    }
    nodes
        .iter()
        .filter(|node| {
            node.key.to_ascii_lowercase().contains(&needle)
                || node.value_preview.to_ascii_lowercase().contains(&needle)
                || node.value_kind.to_ascii_lowercase().contains(&needle)
                || json_kind_badge_label(&node.value_kind).contains(&needle)
        })
        .collect()
}

fn json_kind_badge_label(value_kind: &str) -> &'static str {
    match value_kind {
        "object" => "obj",
        "array" => "arr",
        "string" => "str",
        "number" => "num",
        "boolean" => "bool",
        "null" => "null",
        _ => "val",
    }
}

fn json_kind_badge_colors(value_kind: &str, bt: &BezelTheme) -> (Hsla, Hsla) {
    match value_kind {
        "object" => (bt.accent, bt.accent.opacity(0.14)),
        "array" => {
            let arr_c = bezel::theme::oklch(
                if bt.appearance.is_dark() { 0.74 } else { 0.52 },
                0.145,
                240.0,
            );
            (arr_c, arr_c.opacity(0.14))
        }
        "string" => (bt.success, bt.success.opacity(0.14)),
        "number" => (bt.warning, bt.warning.opacity(0.14)),
        "boolean" => (bt.danger, bt.danger.opacity(0.14)),
        "null" => (bt.text_faint, bt.ink(0.06)),
        _ => (bt.text_muted, bt.ink(0.06)),
    }
}

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        if b < 10.0 * KB {
            format!("{:.1} KB", b / KB)
        } else {
            format!("{:.0} KB", b / KB)
        }
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn format_image_meta_pill(meta: &GlimImageMeta) -> String {
    let size_str = format_file_size(meta.file_size);
    match (meta.width, meta.height) {
        (Some(w), Some(h)) => format!("{} · {w}×{h} · {size_str}", meta.format),
        _ => format!("{} · {size_str}", meta.format),
    }
}

fn format_badge_label(buf: &OpenBuffer) -> String {
    match buf.file_kind {
        GlimFileKind::Code | GlimFileKind::StructuredConfig => {
            if let Some(lang) = buf.language.as_deref() {
                format!("{} · {lang}", buf.file_kind.label())
            } else {
                buf.file_kind.label().to_string()
            }
        }
        other => other.label().to_string(),
    }
}

fn glim_status_summary(buf: &OpenBuffer) -> String {
    match buf.view_mode {
        GlimViewMode::MarkdownPreview => {
            let words = buf.content.split_whitespace().count();
            let lines = buf.content.lines().count();
            format!("Preview · {words} words · {lines} lines")
        }
        GlimViewMode::Table => {
            if let Some(grid) = buf.data_grid.as_ref() {
                format!("{} rows · {} cols", grid.rows.len(), grid.columns.len())
            } else {
                "Table view".to_string()
            }
        }
        GlimViewMode::Chart => {
            if let Some(grid) = buf.data_grid.as_ref() {
                format!("{} Chart · {} rows", buf.chart_kind.label(), grid.rows.len())
            } else {
                "Chart view".to_string()
            }
        }
        GlimViewMode::JsonInspector => {
            let count = buf
                .inspection
                .as_ref()
                .and_then(|i| i.json_nodes.as_ref())
                .map(Vec::len)
                .unwrap_or(0);
            format!("JSON Tree · {count} nodes")
        }
        GlimViewMode::ImagePreview => buf
            .inspection
            .as_ref()
            .and_then(|i| i.image_meta.as_ref())
            .map(format_image_meta_pill)
            .unwrap_or_else(|| "Image preview".to_string()),
        GlimViewMode::SqlitePreview => {
            let tables = buf
                .inspection
                .as_ref()
                .and_then(|i| i.sqlite_preview.as_ref())
                .map(|p| p.tables.len())
                .unwrap_or(0);
            format!(
                "SQLite · {tables} {}",
                if tables == 1 { "table" } else { "tables" }
            )
        }
        GlimViewMode::PdfPreview => match buf
            .inspection
            .as_ref()
            .and_then(|i| i.pdf_info.as_ref())
            .and_then(|p| p.page_count)
        {
            Some(1) => "PDF · 1 page".to_string(),
            Some(n) => format!("PDF · {n} pages"),
            None => "PDF Document".to_string(),
        },
        GlimViewMode::BinarySummary => "Binary file".to_string(),
        GlimViewMode::Source | GlimViewMode::MarkdownSplit => "Editor".to_string(),
    }
}

fn default_chart_columns(grid: &DataGridModel) -> (usize, usize) {
    if grid.columns.is_empty() {
        return (0, 0);
    }
    let col_count = grid.columns.len();
    let sample_limit = grid.rows.len().min(64);
    let is_numeric_col = |col_idx: usize| -> bool {
        let mut numeric_hits = 0usize;
        for row in grid.rows.iter().take(sample_limit) {
            if let Some(cell) = row.get(col_idx) {
                let trimmed = cell.trim();
                if !trimmed.is_empty() && trimmed.parse::<f64>().is_ok_and(f64::is_finite) {
                    numeric_hits += 1;
                }
            }
        }
        numeric_hits > 0
    };

    let y_col = (1..col_count)
        .find(|&c| is_numeric_col(c))
        .or_else(|| (0..col_count).find(|&c| is_numeric_col(c)))
        .unwrap_or_else(|| 1.min(col_count.saturating_sub(1)));
    let x_col = if y_col == 0 && col_count > 1 { 1 } else { 0 };
    (x_col, y_col)
}

fn prettify_json_text(raw: &str) -> Result<String, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|err| format!("Invalid JSON: {err}"))?;
    serde_json::to_string_pretty(&val).map_err(|err| format!("Failed to format JSON: {err}"))
}

fn refresh_in_memory_structured_views(buf: &mut OpenBuffer) {
    match buf.file_kind {
        GlimFileKind::Csv | GlimFileKind::Tsv => {
            let delimiter = if buf.file_kind == GlimFileKind::Csv {
                ','
            } else {
                '\t'
            };
            let prev_filter = buf
                .data_grid
                .as_ref()
                .map(|g| g.filter_query.clone())
                .unwrap_or_default();
            let prev_sort = buf.data_grid.as_ref().and_then(|g| g.sort);
            let mut next = DataGridModel::parse_delimited(&buf.content, delimiter);
            next.filter_query = prev_filter;
            if let Some(s) = prev_sort
                && s.column < next.columns.len()
            {
                next.sort = Some(s);
            }
            buf.data_grid = (!next.columns.is_empty()).then_some(next);
            buf.grid_page_offset = 0;
        }
        GlimFileKind::Json => {
            let (nodes, err) = match flatten_json_tree(&buf.content, DEFAULT_MAX_JSON_NODES) {
                Ok(n) => (Some(n), None),
                Err(e) => (None, Some(e)),
            };
            let mut next_grid = DataGridModel::from_json_array(&buf.content);
            if let (Some(g), Some(prev)) = (next_grid.as_mut(), buf.data_grid.as_ref()) {
                g.filter_query = prev.filter_query.clone();
                if let Some(s) = prev.sort
                    && s.column < g.columns.len()
                {
                    g.sort = Some(s);
                }
            }
            buf.data_grid = next_grid.clone();
            buf.grid_page_offset = 0;
            if let Some(insp) = buf.inspection.as_mut() {
                let insp = Arc::make_mut(insp);
                insp.json_nodes = nodes;
                insp.data_grid = next_grid;
                insp.error = err;
            }
        }
        _ => {}
    }
}

fn load_file_for_viewer(path: &Path) -> Result<LoadedViewerFile, String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", file_name_str(path)))?;
    if !meta.is_file() {
        return Err(if meta.is_dir() {
            format!("{} is a directory", file_name_str(path))
        } else {
            format!("{} is not a regular file", file_name_str(path))
        });
    }
    let file_size = meta.len();
    let disk_mtime = meta.modified().ok();
    let kind = classify_file_kind(path);

    // Non-text native Glim formats open cleanly without attempting UTF-8 decoding.
    if matches!(
        kind,
        GlimFileKind::Image | GlimFileKind::Sqlite | GlimFileKind::Pdf | GlimFileKind::Binary
    ) {
        let is_svg = kind == GlimFileKind::Image
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        if is_svg
            && file_size as usize <= MAX_EDITABLE_FILE_BYTES
            && let Ok(bytes) = fs::read(path)
            && let Ok(raw) = String::from_utf8(bytes)
        {
            return Ok(LoadedViewerFile {
                line_ending: detect_line_ending(&raw),
                content: normalize_for_editor(&raw),
                language: Some("xml".to_string()),
                disk_mtime,
                file_size,
                is_text_editable: true,
                file_kind: GlimFileKind::Image,
            });
        }
        return Ok(LoadedViewerFile {
            content: String::new(),
            line_ending: "\n",
            language: None,
            disk_mtime,
            file_size,
            is_text_editable: false,
            file_kind: kind,
        });
    }

    if file_size as usize > MAX_EDITABLE_FILE_BYTES {
        return Ok(LoadedViewerFile {
            content: String::new(),
            line_ending: "\n",
            language: None,
            disk_mtime,
            file_size,
            is_text_editable: false,
            file_kind: GlimFileKind::Binary,
        });
    }

    let bytes =
        fs::read(path).map_err(|e| format!("Cannot open {}: {e}", file_name_str(path)))?;
    let probe_len = bytes.len().min(4096);
    if bytes.get(..probe_len).is_some_and(|head| head.contains(&0)) {
        return Ok(LoadedViewerFile {
            content: String::new(),
            line_ending: "\n",
            language: None,
            disk_mtime,
            file_size,
            is_text_editable: false,
            file_kind: GlimFileKind::Binary,
        });
    }

    match String::from_utf8(bytes) {
        Ok(raw) => {
            let line_ending = detect_line_ending(&raw);
            let content = normalize_for_editor(&raw);
            let language = detect_language(path);
            Ok(LoadedViewerFile {
                content,
                line_ending,
                language,
                disk_mtime,
                file_size,
                is_text_editable: true,
                file_kind: kind,
            })
        }
        Err(_) => Ok(LoadedViewerFile {
            content: String::new(),
            line_ending: "\n",
            language: None,
            disk_mtime,
            file_size,
            is_text_editable: false,
            file_kind: GlimFileKind::Binary,
        }),
    }
}

fn detect_language(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match language_for_extension(ext.as_deref()) {
        "text" => None,
        lang => Some(lang.to_string()),
    }
}

fn detect_line_ending(raw: &str) -> &'static str {
    if raw.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn line_ending_label(line_ending: &str) -> &'static str {
    if line_ending == "\r\n" {
        "CRLF"
    } else {
        "LF"
    }
}

fn normalize_for_editor(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

fn encode_for_disk(normalized: &str, line_ending: &str) -> String {
    if line_ending == "\r\n" {
        normalized.replace('\n', "\r\n")
    } else {
        normalized.to_string()
    }
}

fn read_disk_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

fn has_disk_mtime_changed(recorded: Option<SystemTime>, current: Option<SystemTime>) -> bool {
    match (recorded, current) {
        (Some(prev), Some(now)) => prev != now,
        _ => false,
    }
}

fn parse_goto_line(raw: &str, max_line: usize) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = trimmed.parse::<usize>().ok()?;
    Some(parsed.clamp(1, max_line.max(1)))
}

#[cfg_attr(not(test), allow(dead_code))]
fn read_text_file_safe(path: &Path) -> Result<LoadedFile, String> {
    let meta = fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", file_name_str(path)))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", file_name_str(path)));
    }
    if meta.len() as usize > MAX_EDITABLE_FILE_BYTES {
        return Err(format!(
            "{} is too large to edit ({:.1} MB)",
            file_name_str(path),
            meta.len() as f64 / (1024.0 * 1024.0)
        ));
    }
    let disk_mtime = meta.modified().ok();
    let bytes =
        fs::read(path).map_err(|e| format!("Cannot open {}: {e}", file_name_str(path)))?;
    let probe_len = bytes.len().min(4096);
    if bytes.get(..probe_len).is_some_and(|head| head.contains(&0)) {
        return Err(format!(
            "Cannot open binary file: {}",
            file_name_str(path)
        ));
    }
    let raw = String::from_utf8(bytes)
        .map_err(|_| format!("{} is not valid UTF-8 text", file_name_str(path)))?;
    let line_ending = detect_line_ending(&raw);
    let content = normalize_for_editor(&raw);
    let language = detect_language(path);
    Ok(LoadedFile {
        content,
        line_ending,
        language,
        disk_mtime,
    })
}

fn next_active_index_after_close(active: usize, closed: usize, new_len: usize) -> usize {
    if new_len == 0 {
        0
    } else if closed < active {
        active.saturating_sub(1)
    } else if active >= new_len {
        new_len - 1
    } else {
        active
    }
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut idx = offset.min(text.len());
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Replaces a single byte range in `text`, returning the updated string and the byte offset
/// immediately following the inserted replacement.
fn replace_single_match(text: &str, range: Range<usize>, replacement: &str) -> (String, usize) {
    let start = clamp_char_boundary(text, range.start);
    let end = clamp_char_boundary(text, range.end).max(start);
    let mut out = String::with_capacity(text.len().saturating_sub(end - start) + replacement.len());
    if let Some(head) = text.get(..start) {
        out.push_str(head);
    }
    out.push_str(replacement);
    let cursor_after = out.len();
    if let Some(tail) = text.get(end..) {
        out.push_str(tail);
    }
    (out, cursor_after)
}

/// Replaces all non-overlapping match byte ranges in `text`, returning the updated string and the
/// count of replacements performed.
fn replace_all_matches(
    text: &str,
    matches: &[Range<usize>],
    replacement: &str,
) -> (String, usize) {
    if matches.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut replaced = 0usize;
    for range in matches {
        let start = clamp_char_boundary(text, range.start);
        let end = clamp_char_boundary(text, range.end).max(start);
        if start < cursor || start >= end {
            continue;
        }
        if let Some(prefix) = text.get(cursor..start) {
            out.push_str(prefix);
        }
        out.push_str(replacement);
        cursor = end;
        replaced += 1;
    }
    if let Some(tail) = text.get(cursor..) {
        out.push_str(tail);
    }
    (out, replaced)
}

/// Unified UTF-8-safe search supporting literal case-sensitive, literal case-insensitive, and
/// regular expression modes (backed by a zero-dependency linear-time Thompson NFA engine).
fn find_matches(
    haystack: &str,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<Vec<Range<usize>>, String> {
    if query.is_empty() || haystack.is_empty() {
        return Ok(Vec::new());
    }
    if use_regex {
        let compiled = EditorRegex::compile(query, !case_sensitive)?;
        return Ok(compiled.find_all(haystack));
    }
    if case_sensitive {
        return Ok(find_all_case_sensitive(haystack, query));
    }
    Ok(find_all_case_insensitive(haystack, query))
}

fn find_all_case_sensitive(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    haystack
        .match_indices(needle)
        .map(|(start, slice)| start..(start + slice.len()))
        .collect()
}

/// UTF-8-safe case-insensitive search returning guaranteed valid byte ranges in `haystack`.
fn find_all_case_insensitive(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }

    if haystack.is_ascii() && needle.is_ascii() {
        let hay = haystack.as_bytes();
        let pat: Vec<u8> = needle.bytes().map(|b| b.to_ascii_lowercase()).collect();
        let pat_len = pat.len();
        if pat_len > hay.len() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i + pat_len <= hay.len() {
            if let Some(window) = hay.get(i..i + pat_len)
                && window
                    .iter()
                    .zip(&pat)
                    .all(|(h, p)| h.to_ascii_lowercase() == *p)
            {
                out.push(i..(i + pat_len));
                i += pat_len;
            } else {
                i += 1;
            }
        }
        return out;
    }

    let needle_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_lower.is_empty() {
        return Vec::new();
    }

    let mut lowered_chars: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_start, ch) in haystack.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lower_ch in ch.to_lowercase() {
            lowered_chars.push((lower_ch, byte_start, byte_end));
        }
    }

    let pat_len = needle_lower.len();
    if pat_len > lowered_chars.len() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut i = 0;
    while i + pat_len <= lowered_chars.len() {
        let matched = lowered_chars
            .get(i..i + pat_len)
            .is_some_and(|slice| slice.iter().zip(&needle_lower).all(|((c, _, _), p)| c == p));
        if matched
            && let (Some(&(_, start_byte, _)), Some(&(_, _, end_byte))) =
                (lowered_chars.get(i), lowered_chars.get(i + pat_len - 1))
        {
            out.push(start_byte..end_byte);
            i += pat_len;
        } else {
            i += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Zero-dependency linear-time Thompson NFA regex engine for Find & Replace
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum RegexClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

#[derive(Debug, Clone)]
enum RegexMatcher {
    AnyNonNewline,
    Literal(char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
    Class {
        negated: bool,
        items: Vec<RegexClassItem>,
    },
}

#[derive(Debug, Clone, Copy)]
enum RegexAssertion {
    LineStart,
    LineEnd,
    WordBoundary,
    NonWordBoundary,
}

#[derive(Debug, Clone)]
enum RegexNode {
    Empty,
    Matcher(RegexMatcher),
    Assertion(RegexAssertion),
    Concat(Vec<RegexNode>),
    Alt(Vec<RegexNode>),
    Repeat {
        inner: Box<RegexNode>,
        min: usize,
        max: Option<usize>,
    },
}

#[derive(Debug, Clone)]
enum NfaInst {
    Char {
        matcher: RegexMatcher,
        next: usize,
    },
    Assert {
        kind: RegexAssertion,
        next: usize,
    },
    Jump(usize),
    Split(usize, usize),
    Match,
}

struct EditorRegex {
    insts: Vec<NfaInst>,
    start: usize,
    case_insensitive: bool,
}

impl EditorRegex {
    fn compile(pattern: &str, case_insensitive: bool) -> Result<Self, String> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut parser = RegexParser {
            chars: &chars,
            pos: 0,
            depth: 0,
        };
        let ast = parser.parse_alternation()?;
        if parser.pos < parser.chars.len() {
            let ch = parser.chars.get(parser.pos).copied().unwrap_or('?');
            if ch == ')' {
                return Err("Invalid regex: unmatched closing ')'".to_string());
            }
            return Err(format!("Invalid regex: unexpected character '{ch}'"));
        }

        let mut compiler = NfaCompiler { insts: Vec::new() };
        let (start, end) = compiler.compile_node(&ast)?;
        let match_state = compiler.emit(NfaInst::Match)?;
        compiler.patch(end, match_state);

        Ok(Self {
            insts: compiler.insts,
            start,
            case_insensitive,
        })
    }

    fn find_all(&self, haystack: &str) -> Vec<Range<usize>> {
        let chars: Vec<(usize, char)> = haystack.char_indices().collect();
        let total = chars.len();
        let mut out = Vec::new();
        let mut idx = 0usize;

        while idx < total {
            if let Some(end_char_idx) = self.match_from(&chars, idx)
                && end_char_idx > idx
            {
                let start_byte = chars.get(idx).map(|(b, _)| *b).unwrap_or(haystack.len());
                let end_byte = chars
                    .get(end_char_idx)
                    .map(|(b, _)| *b)
                    .unwrap_or(haystack.len());
                if start_byte < end_byte
                    && haystack.is_char_boundary(start_byte)
                    && haystack.is_char_boundary(end_byte)
                {
                    out.push(start_byte..end_byte);
                }
                idx = end_char_idx;
                continue;
            }
            idx += 1;
        }
        out
    }

    fn match_from(&self, chars: &[(usize, char)], start_idx: usize) -> Option<usize> {
        let n_states = self.insts.len();
        let mut current = Vec::with_capacity(32);
        let mut next = Vec::with_capacity(32);
        let mut seen = vec![0usize; n_states];
        let mut stamp = 1usize;

        self.add_epsilon_closure(self.start, chars, start_idx, &mut current, &mut seen, stamp);
        let mut longest_match = current
            .iter()
            .any(|&s| matches!(self.insts.get(s), Some(NfaInst::Match)))
            .then_some(start_idx);

        let mut pos = start_idx;
        while pos < chars.len() && !current.is_empty() {
            let ch = chars.get(pos).map(|&(_, c)| c).unwrap_or('\0');
            stamp += 1;
            next.clear();

            for &state in &current {
                if let Some(NfaInst::Char {
                    matcher,
                    next: target,
                }) = self.insts.get(state)
                    && matcher_matches(matcher, ch, self.case_insensitive)
                {
                    self.add_epsilon_closure(
                        *target,
                        chars,
                        pos + 1,
                        &mut next,
                        &mut seen,
                        stamp,
                    );
                }
            }

            pos += 1;
            std::mem::swap(&mut current, &mut next);
            if current
                .iter()
                .any(|&s| matches!(self.insts.get(s), Some(NfaInst::Match)))
            {
                longest_match = Some(pos);
            }
        }

        longest_match
    }

    fn add_epsilon_closure(
        &self,
        start_state: usize,
        chars: &[(usize, char)],
        char_pos: usize,
        out: &mut Vec<usize>,
        seen: &mut [usize],
        stamp: usize,
    ) {
        let mut stack = vec![start_state];
        while let Some(state) = stack.pop() {
            if state >= seen.len() || seen[state] == stamp {
                continue;
            }
            seen[state] = stamp;
            match self.insts.get(state) {
                Some(NfaInst::Jump(target)) => stack.push(*target),
                Some(NfaInst::Split(a, b)) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Some(NfaInst::Assert { kind, next }) => {
                    if assertion_holds(*kind, chars, char_pos) {
                        stack.push(*next);
                    }
                }
                Some(NfaInst::Char { .. } | NfaInst::Match) => out.push(state),
                None => {}
            }
        }
    }
}

struct RegexParser<'a> {
    chars: &'a [char],
    pos: usize,
    depth: usize,
}

impl<'a> RegexParser<'a> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_alternation(&mut self) -> Result<RegexNode, String> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(RegexNode::Empty))
        } else {
            Ok(RegexNode::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<RegexNode, String> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            let atom = self.parse_atom()?;
            let quantified = self.parse_quantifier(atom)?;
            seq.push(quantified);
        }
        match seq.len() {
            0 => Ok(RegexNode::Empty),
            1 => Ok(seq.pop().unwrap_or(RegexNode::Empty)),
            _ => Ok(RegexNode::Concat(seq)),
        }
    }

    fn parse_atom(&mut self) -> Result<RegexNode, String> {
        let Some(ch) = self.peek() else {
            return Ok(RegexNode::Empty);
        };
        match ch {
            '*' | '+' | '?' => Err(format!("Invalid regex: quantifier '{ch}' has nothing to repeat")),
            '.' => {
                self.pos += 1;
                Ok(RegexNode::Matcher(RegexMatcher::AnyNonNewline))
            }
            '^' => {
                self.pos += 1;
                Ok(RegexNode::Assertion(RegexAssertion::LineStart))
            }
            '$' => {
                self.pos += 1;
                Ok(RegexNode::Assertion(RegexAssertion::LineEnd))
            }
            '\\' => self.parse_escape(),
            '[' => self.parse_char_class(),
            '(' => self.parse_group(),
            _ => {
                self.pos += 1;
                Ok(RegexNode::Matcher(RegexMatcher::Literal(ch)))
            }
        }
    }

    fn parse_quantifier(&mut self, atom: RegexNode) -> Result<RegexNode, String> {
        let Some(ch) = self.peek() else {
            return Ok(atom);
        };
        let (min, max) = match ch {
            '*' => {
                self.pos += 1;
                (0, None)
            }
            '+' => {
                self.pos += 1;
                (1, None)
            }
            '?' => {
                self.pos += 1;
                (0, Some(1))
            }
            '{' => {
                let Some(bounds) = self.try_parse_brace_quantifier()? else {
                    return Ok(atom);
                };
                bounds
            }
            _ => return Ok(atom),
        };
        // Consume optional lazy '?' modifier (leftmost-longest semantics still safe)
        if self.peek() == Some('?') {
            self.pos += 1;
        }
        if matches!(atom, RegexNode::Assertion(_)) {
            return Err("Invalid regex: quantifier has nothing to repeat".to_string());
        }
        Ok(RegexNode::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    fn try_parse_brace_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let saved = self.pos;
        self.pos += 1; // consume '{'
        let Some(min) = self.parse_uint() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = match self.peek() {
            Some('}') => {
                self.pos += 1;
                Some(min)
            }
            Some(',') => {
                self.pos += 1;
                if self.peek() == Some('}') {
                    self.pos += 1;
                    None
                } else {
                    let Some(hi) = self.parse_uint() else {
                        return Err("Invalid regex: invalid upper bound in '{...}'".to_string());
                    };
                    if self.peek() != Some('}') {
                        return Err("Invalid regex: unclosed '{' quantifier".to_string());
                    }
                    self.pos += 1;
                    if hi < min {
                        return Err("Invalid regex: repetition range min > max".to_string());
                    }
                    Some(hi)
                }
            }
            _ => {
                self.pos = saved;
                return Ok(None);
            }
        };
        if min > MAX_REGEX_REPEAT || max.is_some_and(|m| m > MAX_REGEX_REPEAT) {
            return Err(format!(
                "Invalid regex: repetition count exceeds limit ({MAX_REGEX_REPEAT})"
            ));
        }
        Ok(Some((min, max)))
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val = 0usize;
        while let Some(ch) = self.peek() {
            if let Some(d) = ch.to_digit(10) {
                val = val.saturating_mul(10).saturating_add(d as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        (self.pos > start).then_some(val)
    }

    fn parse_escape(&mut self) -> Result<RegexNode, String> {
        self.pos += 1; // consume '\'
        let Some(ch) = self.peek() else {
            return Err("Invalid regex: trailing backslash".to_string());
        };
        self.pos += 1;
        Ok(match ch {
            'd' => RegexNode::Matcher(RegexMatcher::Digit),
            'D' => RegexNode::Matcher(RegexMatcher::NonDigit),
            'w' => RegexNode::Matcher(RegexMatcher::Word),
            'W' => RegexNode::Matcher(RegexMatcher::NonWord),
            's' => RegexNode::Matcher(RegexMatcher::Space),
            'S' => RegexNode::Matcher(RegexMatcher::NonSpace),
            'b' => RegexNode::Assertion(RegexAssertion::WordBoundary),
            'B' => RegexNode::Assertion(RegexAssertion::NonWordBoundary),
            'n' => RegexNode::Matcher(RegexMatcher::Literal('\n')),
            'r' => RegexNode::Matcher(RegexMatcher::Literal('\r')),
            't' => RegexNode::Matcher(RegexMatcher::Literal('\t')),
            other => RegexNode::Matcher(RegexMatcher::Literal(other)),
        })
    }

    fn parse_char_class(&mut self) -> Result<RegexNode, String> {
        self.pos += 1; // consume '['
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(ch) = self.peek() {
            if ch == ']' && !first {
                self.pos += 1;
                return Ok(RegexNode::Matcher(RegexMatcher::Class { negated, items }));
            }
            first = false;
            let item = self.parse_class_item()?;
            if let RegexClassItem::Single(lo) = item
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|&c| c != ']')
            {
                self.pos += 1; // consume '-'
                let hi_item = self.parse_class_item()?;
                if let RegexClassItem::Single(hi) = hi_item {
                    if hi < lo {
                        return Err(format!(
                            "Invalid regex: reversed character class range '{lo}-{hi}'"
                        ));
                    }
                    items.push(RegexClassItem::Range(lo, hi));
                } else {
                    items.push(RegexClassItem::Single(lo));
                    items.push(RegexClassItem::Single('-'));
                    items.push(hi_item);
                }
            } else {
                items.push(item);
            }
        }
        Err("Invalid regex: unclosed character class '['".to_string())
    }

    fn parse_class_item(&mut self) -> Result<RegexClassItem, String> {
        let Some(ch) = self.peek() else {
            return Err("Invalid regex: unclosed character class '['".to_string());
        };
        self.pos += 1;
        if ch != '\\' {
            return Ok(RegexClassItem::Single(ch));
        }
        let Some(esc) = self.peek() else {
            return Err("Invalid regex: trailing backslash in character class".to_string());
        };
        self.pos += 1;
        Ok(match esc {
            'd' => RegexClassItem::Digit,
            'D' => RegexClassItem::NonDigit,
            'w' => RegexClassItem::Word,
            'W' => RegexClassItem::NonWord,
            's' => RegexClassItem::Space,
            'S' => RegexClassItem::NonSpace,
            'n' => RegexClassItem::Single('\n'),
            'r' => RegexClassItem::Single('\r'),
            't' => RegexClassItem::Single('\t'),
            other => RegexClassItem::Single(other),
        })
    }

    fn parse_group(&mut self) -> Result<RegexNode, String> {
        self.depth += 1;
        if self.depth > MAX_REGEX_GROUP_DEPTH {
            return Err("Invalid regex: group nesting depth exceeded".to_string());
        }
        self.pos += 1; // consume '('
        if self.peek() == Some('?') {
            self.pos += 1;
            match self.peek() {
                Some(':') => {
                    self.pos += 1;
                }
                Some(other) => {
                    return Err(format!(
                        "Invalid regex: unsupported group syntax '(?{other}'"
                    ));
                }
                None => return Err("Invalid regex: unclosed group '(?'".to_string()),
            }
        }
        let inner = self.parse_alternation()?;
        if self.peek() != Some(')') {
            return Err("Invalid regex: unclosed group '('".to_string());
        }
        self.pos += 1;
        self.depth = self.depth.saturating_sub(1);
        Ok(inner)
    }
}

struct NfaCompiler {
    insts: Vec<NfaInst>,
}

impl NfaCompiler {
    fn emit(&mut self, inst: NfaInst) -> Result<usize, String> {
        if self.insts.len() >= MAX_REGEX_STATES {
            return Err("Invalid regex: pattern too complex".to_string());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn patch(&mut self, state: usize, target: usize) {
        if let Some(inst) = self.insts.get_mut(state) {
            match inst {
                NfaInst::Char { next, .. }
                | NfaInst::Assert { next, .. }
                | NfaInst::Jump(next) => *next = target,
                NfaInst::Split(_, b) => *b = target,
                NfaInst::Match => {}
            }
        }
    }

    fn compile_node(&mut self, node: &RegexNode) -> Result<(usize, usize), String> {
        match node {
            RegexNode::Empty => {
                let s = self.emit(NfaInst::Jump(0))?;
                Ok((s, s))
            }
            RegexNode::Matcher(m) => {
                let s = self.emit(NfaInst::Char {
                    matcher: m.clone(),
                    next: 0,
                })?;
                Ok((s, s))
            }
            RegexNode::Assertion(kind) => {
                let s = self.emit(NfaInst::Assert {
                    kind: *kind,
                    next: 0,
                })?;
                Ok((s, s))
            }
            RegexNode::Concat(nodes) => {
                let mut iter = nodes.iter();
                let Some(first) = iter.next() else {
                    return self.compile_node(&RegexNode::Empty);
                };
                let (head, mut tail) = self.compile_node(first)?;
                for n in iter {
                    let (n_head, n_tail) = self.compile_node(n)?;
                    self.patch(tail, n_head);
                    tail = n_tail;
                }
                Ok((head, tail))
            }
            RegexNode::Alt(branches) => {
                let mut iter = branches.iter();
                let Some(first) = iter.next() else {
                    return self.compile_node(&RegexNode::Empty);
                };
                let join = self.emit(NfaInst::Jump(0))?;
                let (mut cur_head, first_tail) = self.compile_node(first)?;
                self.patch(first_tail, join);
                for branch in iter {
                    let (b_head, b_tail) = self.compile_node(branch)?;
                    self.patch(b_tail, join);
                    cur_head = self.emit(NfaInst::Split(cur_head, b_head))?;
                }
                Ok((cur_head, join))
            }
            RegexNode::Repeat { inner, min, max } => {
                let mut parts: Vec<(usize, usize)> = Vec::new();
                for _ in 0..*min {
                    parts.push(self.compile_node(inner)?);
                }
                match max {
                    None => {
                        let (body_head, body_tail) = self.compile_node(inner)?;
                        let split = self.emit(NfaInst::Split(body_head, 0))?;
                        self.patch(body_tail, split);
                        parts.push((split, split));
                    }
                    Some(hi) => {
                        let optional_count = hi.saturating_sub(*min);
                        for _ in 0..optional_count {
                            let (body_head, body_tail) = self.compile_node(inner)?;
                            let join = self.emit(NfaInst::Jump(0))?;
                            let split = self.emit(NfaInst::Split(body_head, join))?;
                            self.patch(body_tail, join);
                            parts.push((split, join));
                        }
                    }
                }
                if parts.is_empty() {
                    return self.compile_node(&RegexNode::Empty);
                }
                let mut iter = parts.into_iter();
                let (head, mut tail) = iter.next().unwrap_or((0, 0));
                for (p_head, p_tail) in iter {
                    self.patch(tail, p_head);
                    tail = p_tail;
                }
                Ok((head, tail))
            }
        }
    }
}

fn is_regex_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn chars_eq(a: char, b: char, case_insensitive: bool) -> bool {
    if a == b {
        return true;
    }
    if !case_insensitive {
        return false;
    }
    a.to_lowercase().eq(b.to_lowercase())
}

fn matcher_matches(matcher: &RegexMatcher, ch: char, case_insensitive: bool) -> bool {
    match matcher {
        RegexMatcher::AnyNonNewline => ch != '\n',
        RegexMatcher::Literal(target) => chars_eq(ch, *target, case_insensitive),
        RegexMatcher::Digit => ch.is_ascii_digit(),
        RegexMatcher::NonDigit => !ch.is_ascii_digit(),
        RegexMatcher::Word => is_regex_word_char(ch),
        RegexMatcher::NonWord => !is_regex_word_char(ch),
        RegexMatcher::Space => ch.is_whitespace(),
        RegexMatcher::NonSpace => !ch.is_whitespace(),
        RegexMatcher::Class { negated, items } => {
            let matched = items.iter().any(|item| match item {
                RegexClassItem::Single(c) => chars_eq(ch, *c, case_insensitive),
                RegexClassItem::Range(lo, hi) => {
                    if !case_insensitive {
                        ch >= *lo && ch <= *hi
                    } else {
                        let ch_l = ch.to_ascii_lowercase();
                        let lo_l = lo.to_ascii_lowercase();
                        let hi_l = hi.to_ascii_lowercase();
                        (ch >= *lo && ch <= *hi) || (ch_l >= lo_l && ch_l <= hi_l)
                    }
                }
                RegexClassItem::Digit => ch.is_ascii_digit(),
                RegexClassItem::NonDigit => !ch.is_ascii_digit(),
                RegexClassItem::Word => is_regex_word_char(ch),
                RegexClassItem::NonWord => !is_regex_word_char(ch),
                RegexClassItem::Space => ch.is_whitespace(),
                RegexClassItem::NonSpace => !ch.is_whitespace(),
            });
            if *negated { !matched } else { matched }
        }
    }
}

fn assertion_holds(kind: RegexAssertion, chars: &[(usize, char)], pos: usize) -> bool {
    match kind {
        RegexAssertion::LineStart => {
            pos == 0 || chars.get(pos.saturating_sub(1)).is_some_and(|&(_, c)| c == '\n')
        }
        RegexAssertion::LineEnd => {
            pos >= chars.len() || chars.get(pos).is_some_and(|&(_, c)| c == '\n')
        }
        RegexAssertion::WordBoundary => {
            let before = pos > 0
                && chars
                    .get(pos - 1)
                    .is_some_and(|&(_, c)| is_regex_word_char(c));
            let after = chars
                .get(pos)
                .is_some_and(|&(_, c)| is_regex_word_char(c));
            before != after
        }
        RegexAssertion::NonWordBoundary => {
            let before = pos > 0
                && chars
                    .get(pos - 1)
                    .is_some_and(|&(_, c)| is_regex_word_char(c));
            let after = chars
                .get(pos)
                .is_some_and(|&(_, c)| is_regex_word_char(c));
            before == after
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_open_ranks_the_full_index_before_limiting_rows() {
        let mut files: Vec<_> = (0..50).map(|i| format!("src/main.rs.{i}")).collect();
        files.push("z/main.rs".into());
        files.push("README.md".into());
        let rows = ranked_quick_open_files(&files, "MAIN.rs");
        assert_eq!(rows.len(), QUICK_OPEN_RESULT_LIMIT);
        assert_eq!(rows[0], "z/main.rs");
        assert_eq!(ranked_quick_open_files(&files, "")[0], "README.md");
        assert!(ranked_quick_open_files(&files, "missing").is_empty());
    }

    #[test]
    fn line_ending_detection_and_roundtrip_preserve_crlf_and_lf() {
        let crlf_raw = "fn main() {\r\n    println!(\"hi\");\r\n}\r\n";
        assert_eq!(detect_line_ending(crlf_raw), "\r\n");
        assert_eq!(line_ending_label("\r\n"), "CRLF");
        let normalized = normalize_for_editor(crlf_raw);
        assert!(!normalized.contains('\r'));
        assert_eq!(encode_for_disk(&normalized, "\r\n"), crlf_raw);

        let lf_raw = "line1\nline2\n";
        assert_eq!(detect_line_ending(lf_raw), "\n");
        assert_eq!(line_ending_label("\n"), "LF");
        assert_eq!(encode_for_disk(&normalize_for_editor(lf_raw), "\n"), lf_raw);
    }

    #[test]
    fn next_active_index_after_close_handles_all_positions() {
        assert_eq!(next_active_index_after_close(2, 0, 2), 1);
        assert_eq!(next_active_index_after_close(2, 1, 2), 1);
        assert_eq!(next_active_index_after_close(2, 2, 2), 1);
        assert_eq!(next_active_index_after_close(1, 1, 2), 1);
        assert_eq!(next_active_index_after_close(0, 2, 2), 0);
        assert_eq!(next_active_index_after_close(0, 0, 0), 0);
    }

    #[test]
    fn case_insensitive_find_is_utf8_safe_for_ascii_and_unicode() {
        let ascii = "Hello world, hello RUST, HELLO!";
        let matches = find_all_case_insensitive(ascii, "hello");
        assert_eq!(matches.len(), 3);
        assert_eq!(ascii.get(matches[0].clone()), Some("Hello"));
        assert_eq!(ascii.get(matches[1].clone()), Some("hello"));
        assert_eq!(ascii.get(matches[2].clone()), Some("HELLO"));

        let uni = "Café 🚀 İstanbul café";
        let cafe_matches = find_all_case_insensitive(uni, "CAFÉ");
        assert_eq!(cafe_matches.len(), 2);
        for r in &cafe_matches {
            assert!(uni.is_char_boundary(r.start));
            assert!(uni.is_char_boundary(r.end));
        }
        assert_eq!(uni.get(cafe_matches[0].clone()), Some("Café"));
        assert_eq!(uni.get(cafe_matches[1].clone()), Some("café"));

        assert!(find_all_case_insensitive(uni, "").is_empty());
        assert!(find_all_case_insensitive("", "abc").is_empty());
    }

    #[test]
    fn find_matches_supports_case_sensitive_insensitive_and_regex_patterns() {
        let src = "fn alpha_1() {}\nfn Alpha_22() {}\n// ERROR[E042]: café";

        // Case-sensitive literal
        let exact = find_matches(src, "alpha", true, false).unwrap_or_default();
        assert_eq!(exact.len(), 1);
        assert_eq!(src.get(exact[0].clone()), Some("alpha"));

        // Case-insensitive literal
        let insensitive = find_matches(src, "alpha", false, false).unwrap_or_default();
        assert_eq!(insensitive.len(), 2);

        // Regex case-insensitive with character class, quantifier & word boundary
        let re_ci = find_matches(src, r"\balpha_\d{1,2}\b", false, true).unwrap_or_default();
        assert_eq!(re_ci.len(), 2);
        assert_eq!(src.get(re_ci[0].clone()), Some("alpha_1"));
        assert_eq!(src.get(re_ci[1].clone()), Some("Alpha_22"));

        // Regex case-sensitive with alternation & escapes
        let re_cs = find_matches(src, r"ERROR\[E\d+\]|alpha_\d+", true, true).unwrap_or_default();
        assert_eq!(re_cs.len(), 2);
        assert_eq!(src.get(re_cs[0].clone()), Some("alpha_1"));
        assert_eq!(src.get(re_cs[1].clone()), Some("ERROR[E042]"));

        // Invalid regex returns clean Err instead of panicking
        assert!(find_matches(src, "(unclosed", false, true).is_err());
        assert!(find_matches(src, "[z-a]", false, true).is_err());
        assert!(find_matches(src, "*leading", false, true).is_err());
    }

    #[test]
    fn replace_single_and_replace_all_preserve_utf8_boundaries_and_counts() {
        let text = "let café_1 = 10;\nlet café_2 = 20;\n";
        let matches = find_matches(text, r"café_\d", true, true).unwrap_or_default();
        assert_eq!(matches.len(), 2);

        let (single, cursor_after) = replace_single_match(text, matches[0].clone(), "tea_one");
        assert_eq!(single, "let tea_one = 10;\nlet café_2 = 20;\n");
        assert!(single.is_char_boundary(cursor_after));
        assert_eq!(single.get(..cursor_after), Some("let tea_one"));

        let (all, count) = replace_all_matches(text, &matches, "mocha");
        assert_eq!(count, 2);
        assert_eq!(all, "let mocha = 10;\nlet mocha = 20;\n");

        // Replacing with empty string deletes all matches cleanly
        let (deleted, del_count) = replace_all_matches(text, &matches, "");
        assert_eq!(del_count, 2);
        assert_eq!(deleted, "let  = 10;\nlet  = 20;\n");
    }

    #[test]
    fn parse_goto_line_clamps_and_rejects_invalid_input() {
        assert_eq!(parse_goto_line("42", 100), Some(42));
        assert_eq!(parse_goto_line(" 0 ", 100), Some(1));
        assert_eq!(parse_goto_line("999", 50), Some(50));
        assert_eq!(parse_goto_line("", 50), None);
        assert_eq!(parse_goto_line("abc", 50), None);
    }

    #[test]
    fn disk_mtime_change_detection_identifies_external_modifications() {
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_005);
        let t3 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_010);
        assert!(!has_disk_mtime_changed(Some(t1), Some(t1)));
        assert!(has_disk_mtime_changed(Some(t1), Some(t2)));
        assert!(!has_disk_mtime_changed(None, Some(t2)));
        assert!(!has_disk_mtime_changed(Some(t1), None));

        // Recording external disk change & synchronously accepting local updates disk_mtime
        // immediately so follow-up saves/clicks against `t2` do not re-trigger a conflict.
        let mut buf = OpenBuffer {
            path: PathBuf::from("src/lib.rs"),
            content: "local edit".to_string(),
            line_ending: "\n",
            dirty: true,
            language: Some("rust".to_string()),
            cursor_line: 1,
            disk_mtime: Some(t1),
            pending_disk_mtime: None,
            disk_changed_externally: false,
            file_size: 10,
            is_text_editable: true,
            file_kind: GlimFileKind::Code,
            view_mode: GlimViewMode::Source,
            inspection: None,
            inspecting: false,
            data_grid: None,
            grid_selected_row: None,
            grid_page_offset: 0,
            chart_kind: GridChartKind::Bar,
            chart_x_col: 0,
            chart_y_col: 0,
            json_filter_query: String::new(),
            image_zoom: ImageZoomMode::Fit,
        };
        buf.record_external_disk_change(Some(t2));
        assert!(buf.disk_changed_externally);
        assert_eq!(buf.pending_disk_mtime, Some(t2));
        assert_eq!(buf.disk_mtime, Some(t1));

        buf.accept_local_over_disk();
        assert!(!buf.disk_changed_externally);
        assert_eq!(buf.pending_disk_mtime, None);
        assert_eq!(buf.disk_mtime, Some(t2));
        assert!(!has_disk_mtime_changed(buf.disk_mtime, Some(t2)));
        assert!(has_disk_mtime_changed(buf.disk_mtime, Some(t3)));
    }

    #[test]
    fn detect_language_maps_known_extensions_and_plain_text() {
        assert_eq!(
            detect_language(Path::new("src/main.rs")),
            Some("rust".to_string())
        );
        assert_eq!(
            detect_language(Path::new("App.TSX")),
            Some("tsx".to_string())
        );
        assert_eq!(detect_language(Path::new("notes.txt")), None);
        assert_eq!(detect_language(Path::new("LICENSE")), None);
    }

    #[test]
    fn read_text_file_safe_handles_large_multiline_and_rejects_binary() {
        let dir = std::env::temp_dir().join(format!(
            "term_emu_code_editor_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);

        let rs_path = dir.join("big.rs");
        let mut big_content = String::new();
        for i in 1..=750 {
            big_content.push_str(&format!("let line_{i} = {i};\r\n"));
        }
        assert!(fs::write(&rs_path, &big_content).is_ok());
        let loaded = read_text_file_safe(&rs_path);
        assert!(loaded.is_ok());
        if let Ok(file) = loaded {
            assert_eq!(file.line_ending, "\r\n");
            assert_eq!(file.language.as_deref(), Some("rust"));
            assert_eq!(file.content.lines().count(), 750);
            assert!(file.disk_mtime.is_some());
            assert_eq!(encode_for_disk(&file.content, file.line_ending), big_content);
        }

        let bin_path = dir.join("blob.bin");
        assert!(fs::write(&bin_path, b"\x7fELF\x00\x01\x02").is_ok());
        assert!(read_text_file_safe(&bin_path).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_view_mode_and_available_modes_match_every_glim_file_kind() {
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Markdown, true),
            GlimViewMode::MarkdownPreview
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Csv, true),
            GlimViewMode::Table
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Tsv, true),
            GlimViewMode::Table
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Json, true),
            GlimViewMode::JsonInspector
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Image, false),
            GlimViewMode::ImagePreview
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Sqlite, false),
            GlimViewMode::SqlitePreview
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Pdf, false),
            GlimViewMode::PdfPreview
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Code, true),
            GlimViewMode::Source
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::StructuredConfig, true),
            GlimViewMode::Source
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Code, false),
            GlimViewMode::BinarySummary
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::StructuredConfig, false),
            GlimViewMode::BinarySummary
        );
        assert_eq!(
            default_view_mode_for_kind(GlimFileKind::Binary, false),
            GlimViewMode::BinarySummary
        );

        let md_modes = available_view_modes(GlimFileKind::Markdown, false, true);
        assert_eq!(
            md_modes,
            vec![
                (GlimViewMode::MarkdownPreview, "Preview"),
                (GlimViewMode::MarkdownSplit, "Split"),
                (GlimViewMode::Source, "Source"),
            ]
        );

        let csv_modes = available_view_modes(GlimFileKind::Csv, true, true);
        assert_eq!(
            csv_modes,
            vec![
                (GlimViewMode::Table, "Table"),
                (GlimViewMode::Chart, "Chart"),
                (GlimViewMode::Source, "Raw"),
            ]
        );

        let json_obj_modes = available_view_modes(GlimFileKind::Json, false, true);
        assert_eq!(
            json_obj_modes,
            vec![
                (GlimViewMode::JsonInspector, "Inspector"),
                (GlimViewMode::Source, "Raw"),
            ]
        );

        let json_arr_modes = available_view_modes(GlimFileKind::Json, true, true);
        assert_eq!(
            json_arr_modes,
            vec![
                (GlimViewMode::JsonInspector, "Inspector"),
                (GlimViewMode::Table, "Table"),
                (GlimViewMode::Source, "Raw"),
            ]
        );
    }

    #[test]
    fn non_editable_files_never_offer_source_or_split_modes() {
        let all_kinds = [
            GlimFileKind::Markdown,
            GlimFileKind::Csv,
            GlimFileKind::Tsv,
            GlimFileKind::Json,
            GlimFileKind::StructuredConfig,
            GlimFileKind::Image,
            GlimFileKind::Sqlite,
            GlimFileKind::Pdf,
            GlimFileKind::Code,
            GlimFileKind::Binary,
        ];
        for kind in all_kinds {
            assert!(
                !default_view_mode_for_kind(kind, false).shows_text_editor(),
                "non-editable default mode for {kind:?} should never show text editor"
            );
            for has_grid in [false, true] {
                let modes = available_view_modes(kind, has_grid, false);
                assert!(!modes.is_empty());
                for (mode, _) in modes {
                    assert!(
                        !mode.shows_text_editor(),
                        "non-editable {kind:?} (has_grid={has_grid}) unexpectedly exposed {mode:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn sanitize_external_path_neutralizes_dash_prefix_and_rejects_control_chars() {
        // Control characters and empty paths must always be rejected.
        assert_eq!(sanitize_external_path(Path::new("")), None);
        assert_eq!(sanitize_external_path(Path::new("foo\0bar.txt")), None);
        assert_eq!(sanitize_external_path(Path::new("foo\nbar.txt")), None);
        assert_eq!(sanitize_external_path(Path::new("foo\rbar.txt")), None);
        assert_eq!(normalize_external_path_syntax(Path::new("-a\0b")), None);
        assert_eq!(normalize_external_path_syntax(Path::new("-a\nb")), None);
        assert_eq!(normalize_external_path_syntax(Path::new("-a\rb")), None);
        assert_eq!(
            sanitize_external_path(Path::new("/definitely/does/not/exist/term-emu-test")),
            None
        );

        // Relative `-`-prefixed paths must be normalized with `./` so external tools cannot treat them as flags.
        assert_eq!(
            normalize_external_path_syntax(Path::new("-rf")),
            Some(PathBuf::from("./-rf"))
        );
        assert_eq!(
            normalize_external_path_syntax(Path::new("--exec=evil/file.txt")),
            Some(PathBuf::from("./--exec=evil/file.txt"))
        );
        // Non-existent `-`-prefixed paths are still rejected by `sanitize_external_path`.
        assert_eq!(sanitize_external_path(Path::new("-definitely-missing-flag")), None);

        // Existing regular files pass through safely.
        let dir = std::env::temp_dir().join(format!(
            "term_emu_sanitize_ext_path_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let normal_file = dir.join("normal.txt");
        assert!(fs::write(&normal_file, b"ok").is_ok());
        assert_eq!(
            sanitize_external_path(&normal_file),
            Some(normal_file.clone())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_zoom_clamping_and_stepping_respect_bounds() {
        assert!((clamp_image_zoom(0.05) - MIN_IMAGE_ZOOM).abs() < 1e-5);
        assert!((clamp_image_zoom(10.0) - MAX_IMAGE_ZOOM).abs() < 1e-5);
        assert!((clamp_image_zoom(f32::NAN) - 1.0).abs() < 1e-5);
        assert!((clamp_image_zoom(f32::INFINITY) - 1.0).abs() < 1e-5);
        assert!((clamp_image_zoom(1.5) - 1.5).abs() < 1e-5);

        assert_eq!(
            step_image_zoom(ImageZoomMode::Fit, IMAGE_ZOOM_STEP),
            ImageZoomMode::Scale(1.25)
        );
        assert_eq!(
            step_image_zoom(ImageZoomMode::Fit, -IMAGE_ZOOM_STEP),
            ImageZoomMode::Scale(0.75)
        );
        assert_eq!(
            step_image_zoom(ImageZoomMode::Scale(0.25), -IMAGE_ZOOM_STEP),
            ImageZoomMode::Scale(0.25)
        );
        assert_eq!(
            step_image_zoom(ImageZoomMode::Scale(4.0), IMAGE_ZOOM_STEP),
            ImageZoomMode::Scale(4.0)
        );
    }

    #[test]
    fn filter_json_nodes_matches_keys_values_and_types_case_insensitively() {
        let nodes = flatten_json_tree(
            r#"{"service":"term-emu","retries":3,"enabled":true,"extra":null,"tags":["gpu"]}"#,
            100,
        )
        .unwrap_or_default();
        assert!(!nodes.is_empty());

        // Empty query returns every node
        assert_eq!(filter_json_nodes(&nodes, "   ").len(), nodes.len());

        // Key match
        let by_key = filter_json_nodes(&nodes, "SERVICE");
        assert_eq!(by_key.len(), 1);
        assert_eq!(by_key[0].key, "service");

        // Value match
        let by_val = filter_json_nodes(&nodes, "GPU");
        assert_eq!(by_val.len(), 1);
        assert_eq!(by_val[0].key, "[0]");

        // Badge/type match
        let by_type = filter_json_nodes(&nodes, "bool");
        assert_eq!(by_type.len(), 1);
        assert_eq!(by_type[0].key, "enabled");

        // No matches
        assert!(filter_json_nodes(&nodes, "nonexistent_token").is_empty());
    }

    #[test]
    fn load_file_for_viewer_opens_binary_image_sqlite_pdf_and_non_utf8_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "term_emu_glim_viewer_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);

        let png_path = dir.join("hero.png");
        assert!(fs::write(&png_path, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR").is_ok());
        let png_loaded = load_file_for_viewer(&png_path);
        assert!(png_loaded.is_ok());
        if let Ok(file) = png_loaded {
            assert_eq!(file.file_kind, GlimFileKind::Image);
            assert!(!file.is_text_editable);
        }

        let db_path = dir.join("app.sqlite3");
        assert!(fs::write(&db_path, b"SQLite format 3\x00\xff\xfe").is_ok());
        let db_loaded = load_file_for_viewer(&db_path);
        assert!(db_loaded.is_ok());
        if let Ok(file) = db_loaded {
            assert_eq!(file.file_kind, GlimFileKind::Sqlite);
            assert!(!file.is_text_editable);
        }

        let pdf_path = dir.join("spec.pdf");
        assert!(fs::write(&pdf_path, b"%PDF-1.4\n\x00\xff%%EOF").is_ok());
        let pdf_loaded = load_file_for_viewer(&pdf_path);
        assert!(pdf_loaded.is_ok());
        if let Ok(file) = pdf_loaded {
            assert_eq!(file.file_kind, GlimFileKind::Pdf);
            assert!(!file.is_text_editable);
        }

        let raw_non_utf8 = dir.join("mystery.txt");
        assert!(fs::write(&raw_non_utf8, [0xFFu8, 0xFE, 0x80, 0x81]).is_ok());
        let non_utf8_loaded = load_file_for_viewer(&raw_non_utf8);
        assert!(non_utf8_loaded.is_ok());
        if let Ok(file) = non_utf8_loaded {
            assert_eq!(file.file_kind, GlimFileKind::Binary);
            assert!(!file.is_text_editable);
        }

        let meta_pill = format_image_meta_pill(&GlimImageMeta {
            format: "PNG".to_string(),
            width: Some(1920),
            height: Some(1080),
            file_size: 245 * 1024,
        });
        assert_eq!(meta_pill, "PNG · 1920×1080 · 245 KB");

        let pretty = prettify_json_text(r#"{"b":2,"a":1}"#);
        assert!(pretty.is_ok());
        assert!(pretty.unwrap_or_default().contains('\n'));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_sidebar_width_clamps_range_and_protects_editor_breathing_room() {
        // Wide pane respects 170..=440 clamping
        assert!((effective_sidebar_width(100.0, 1200.0) - MIN_SIDEBAR_WIDTH_PX).abs() < 1e-5);
        assert!((effective_sidebar_width(240.0, 1200.0) - 240.0).abs() < 1e-5);
        assert!((effective_sidebar_width(600.0, 1200.0) - MAX_SIDEBAR_WIDTH_PX).abs() < 1e-5);

        // Unmeasured (0px) and non-finite inputs fall back cleanly
        assert!((effective_sidebar_width(240.0, 0.0) - 240.0).abs() < 1e-5);
        assert!((effective_sidebar_width(f32::NAN, 1200.0) - DEFAULT_SIDEBAR_WIDTH_PX).abs() < 1e-5);
        assert!((effective_sidebar_width(300.0, f32::INFINITY) - 300.0).abs() < 1e-5);

        // Narrow split pane caps sidebar so editor always keeps >= 280px breathing room
        let narrow_w = effective_sidebar_width(360.0, 520.0);
        assert!((narrow_w - 240.0).abs() < 1e-5);
        assert!(520.0 - narrow_w >= MIN_EDITOR_BREATHING_ROOM_PX);

        let tighter_w = effective_sidebar_width(240.0, 420.0);
        assert!((tighter_w - 140.0).abs() < 1e-5);
        assert!(420.0 - tighter_w >= MIN_EDITOR_BREATHING_ROOM_PX);

        // Ultra-narrow pane (< 280px) collapses sidebar cleanly to 0
        assert!((effective_sidebar_width(240.0, 260.0) - 0.0).abs() < 1e-5);
    }

    #[test]
    fn toggle_sidebar_shortcut_matches_only_cmd_alt_b() {
        let cmd_alt = Modifiers {
            platform: true,
            alt: true,
            ..Modifiers::default()
        };
        assert!(is_toggle_sidebar_shortcut("b", cmd_alt));
        assert!(is_toggle_sidebar_shortcut("B", cmd_alt));
        assert!(!is_toggle_sidebar_shortcut("e", cmd_alt));

        // Plain ⌘B must NOT match so global workspace sidebar shortcut stays untouched
        let cmd_only = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        assert!(!is_toggle_sidebar_shortcut("b", cmd_only));

        // Extra control or shift modifiers must NOT match
        let cmd_alt_shift = Modifiers {
            platform: true,
            alt: true,
            shift: true,
            ..Modifiers::default()
        };
        assert!(!is_toggle_sidebar_shortcut("b", cmd_alt_shift));

        let cmd_alt_ctrl = Modifiers {
            platform: true,
            alt: true,
            control: true,
            ..Modifiers::default()
        };
        assert!(!is_toggle_sidebar_shortcut("b", cmd_alt_ctrl));
    }
}
