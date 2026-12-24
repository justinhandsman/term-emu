//! DBDelve-inspired native GPU Database Client pane (`DbClientView`).
//!
//! Features multi-engine connections (SQLite, PostgreSQL, MySQL, DuckDB, Redis),
//! floating Bezel connection picker, 1-click Sample SQLite Playground DB,
//! read-only safety guard toggle, collapsible Schema / Saved / History sidebar,
//! SQL editor with `⌘Enter` execution & formatting, instant cold-start result
//! snapshot restore, shared `gpui-kit-grid` GPU DataGrid + Vega-Lite GPU Chart +
//! JSON view, Row/JSON Inspector side drawer, and New Connection URL parser modal.

use crate::components::data_grid::{
    DEFAULT_DATA_GRID_PAGE_SIZE, DataGridProps, render_data_grid, render_grid_chart_view,
};
use crate::components::{SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::Theme as BezelTheme;
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::status_dot;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClipboardItem, Context, CursorStyle, DragMoveEvent, Empty,
    Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, relative,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use term_core::{
    DataGridModel, DbConnection, DbEngine, DbQueryCancelHandle, DbQueryHistoryEntry,
    DbQueryResult, DbSavedQuery, DbSchemaSnapshot, DbTableInfo, DbWorkspaceStore, GridChartKind,
    PaneId, create_sample_playground_sqlite, detect_chartable_columns, execute_db_query,
    format_sql_basic, introspect_db_schema, load_db_store, now_unix_ms, parse_connection_url,
    save_db_store, test_db_connection,
};

const SIDEBAR_WIDTH: f32 = 244.0;
const INSPECTOR_WIDTH: f32 = 304.0;
const SQL_EDITOR_HEIGHT: f32 = 188.0;
const SQL_EDITOR_MIN_HEIGHT: f32 = 96.0;
const SQL_EDITOR_MAX_FRACTION: f32 = 0.7;
const SQL_SPLITTER_HEIGHT: f32 = 8.0;
const MAX_PERSISTED_SNAPSHOT_ROWS: usize = 500;
const TOAST_DURATION_MS: u64 = 2600;
const AUTOSAVE_SQL_DEBOUNCE_MS: u64 = 450;

const SAMPLE_PLAYGROUND_STARTER_SQL: &str = "\
SELECT day, requests, error_rate, p95_ms, revenue_usd
FROM metrics
ORDER BY day ASC;";

// ============================================================================
// Public Events & Internal UI State Enums
// ============================================================================

#[derive(Debug, Clone)]
pub enum DbClientViewEvent {
    Focused(PaneId),
    TitleChanged { pane_id: PaneId, title: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SidebarTab {
    #[default]
    Schema,
    Saved,
    History,
}

impl SidebarTab {
    const ALL: &'static [SidebarTab] = &[Self::Schema, Self::Saved, Self::History];

    fn label(self) -> &'static str {
        match self {
            Self::Schema => "Schema",
            Self::Saved => "Saved",
            Self::History => "History",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ResultsViewMode {
    #[default]
    Grid,
    Chart,
    Json,
}

impl ResultsViewMode {
    const ALL: &'static [ResultsViewMode] = &[Self::Grid, Self::Chart, Self::Json];

    fn label(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::Chart => "Chart",
            Self::Json => "JSON",
        }
    }
}

#[derive(Debug, Clone)]
struct DbToast {
    message: String,
    is_error: bool,
}

// ============================================================================
// DbClientView Entity
// ============================================================================

pub struct DbClientView {
    pane_id: PaneId,
    root_dir: PathBuf,
    focus_handle: FocusHandle,

    store: DbWorkspaceStore,
    schema: DbSchemaSnapshot,
    expanded_tables: HashSet<String>,

    sidebar_open: bool,
    sidebar_tab: SidebarTab,
    inspector_open: bool,

    // Results & DataGrid state
    last_result: Option<DbQueryResult>,
    grid: DataGridModel,
    selected_row: Option<usize>,
    page_offset: usize,
    results_mode: ResultsViewMode,
    chart_kind: GridChartKind,
    chart_x_col: usize,
    chart_y_col: usize,

    // Async execution / cancellation generations
    query_generation: u64,
    active_query_cancel: Option<DbQueryCancelHandle>,
    is_running_query: bool,
    schema_generation: u64,
    active_schema_cancel: Option<DbQueryCancelHandle>,
    is_loading_schema: bool,

    // Popups & New Connection Modal
    connection_popup: Popup<()>,
    new_conn_modal_open: bool,
    engine_cli_available: [bool; 5],
    modal_engine: DbEngine,
    modal_read_only: bool,
    modal_ssl_mode: String,
    modal_last_parsed_url: Option<String>,
    modal_error: Option<String>,
    test_conn_generation: u64,
    active_test_cancel: Option<DbQueryCancelHandle>,
    is_testing_conn: bool,
    test_conn_status: Option<Result<String, String>>,

    // Transient toast & debounced SQL save
    toast: Option<DbToast>,
    toast_generation: u64,
    _autosave_task: Option<Task<()>>,

    // Inputs
    sql_editor: Entity<TextArea>,
    sidebar_search_input: Entity<TextInput>,
    result_filter_input: Entity<TextInput>,
    save_query_name_input: Entity<TextInput>,

    // Modal inputs
    conn_url_input: Entity<TextInput>,
    conn_name_input: Entity<TextInput>,
    conn_path_input: Entity<TextInput>,
    conn_host_input: Entity<TextInput>,
    conn_port_input: Entity<TextInput>,
    conn_db_input: Entity<TextInput>,
    conn_user_input: Entity<TextInput>,
    conn_pass_input: Entity<TextInput>,

    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DbClientViewEvent> for DbClientView {}

impl Focusable for DbClientView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for DbClientView {
    fn drop(&mut self) {
        self.cancel_in_flight_tasks();
    }
}

impl DbClientView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        initial_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mut store = load_db_store(&root_dir);
        let mut store_dirty = false;

        if let Some(path) = initial_path
            && ensure_file_connection_in_store(&mut store, &path)
        {
            store_dirty = true;
        }

        if store_dirty {
            let _ = save_db_store(&root_dir, &store);
        }

        // Restore cold-start result snapshot immediately without re-executing!
        let last_result = store.last_result_snapshot.clone();
        let (grid, chart_x_col, chart_y_col) = match last_result.as_ref() {
            Some(res) if res.error.is_none() => {
                let model = DataGridModel::new(res.columns.clone(), res.rows.clone());
                let (x, y) = detect_chartable_columns(&model.columns, &model.rows).unwrap_or((0, 1));
                (model, x, y)
            }
            _ => (DataGridModel::default(), 0, 1),
        };

        let initial_sql = store.last_sql.clone();
        let sql_editor = cx.new(|cx| {
            let mut area = TextArea::new("Enter SQL · ⌘↵ to run", cx)
                .with_font_size(px(12.5))
                .monospace(true)
                .show_line_numbers(true)
                .submit_mode(SubmitMode::CmdEnter)
                .syntax_language(Some("sql".to_string()))
                .fill_height(true);
            if !initial_sql.is_empty() {
                area.set_value(initial_sql, cx);
            }
            area
        });

        let sidebar_search_input = cx.new(|cx| {
            TextInput::new("Filter…", cx).with_font_size(px(11.5))
        });
        let result_filter_input = cx.new(|cx| {
            TextInput::new("Filter results…", cx).with_font_size(px(11.5))
        });
        let save_query_name_input = cx.new(|cx| {
            TextInput::new("Query name…", cx).with_font_size(px(11.5))
        });

        let conn_url_input = cx.new(|cx| {
            TextInput::new(
                "sqlite:///path/to.db or postgres://user:pass@localhost:5432/db",
                cx,
            )
            .with_font_size(px(12.0))
        });
        let conn_name_input = cx.new(|cx| {
            TextInput::new("e.g. Local Playground", cx).with_font_size(px(12.0))
        });
        let conn_path_input = cx.new(|cx| {
            TextInput::new("/path/to/database.sqlite", cx).with_font_size(px(12.0))
        });
        let conn_host_input = cx.new(|cx| {
            let mut input = TextInput::new("127.0.0.1", cx).with_font_size(px(12.0));
            input.set_value("127.0.0.1", cx);
            input
        });
        let conn_port_input = cx.new(|cx| {
            TextInput::new("5432", cx).with_font_size(px(12.0))
        });
        let conn_db_input = cx.new(|cx| {
            TextInput::new("postgres / 0", cx).with_font_size(px(12.0))
        });
        let conn_user_input = cx.new(|cx| {
            TextInput::new("postgres", cx).with_font_size(px(12.0))
        });
        let conn_pass_input = cx.new(|cx| {
            TextInput::new("Optional password", cx)
                .with_font_size(px(12.0))
                .masked(true)
        });

        let mut subscriptions = Vec::new();
        if cx.has_global::<AppThemeState>() {
            subscriptions.push(cx.observe_global::<AppThemeState>(|_, cx| cx.notify()));
        }
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        subscriptions.push(cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(DbClientViewEvent::Focused(this.pane_id));
            cx.notify();
        }));

        subscriptions.push(cx.subscribe_in(
            &sql_editor,
            window,
            |this, _, event, _window, cx| match event {
                TextAreaEvent::Submit => {
                    this.run_current_query(cx);
                }
                TextAreaEvent::Changed => {
                    this.store.last_sql = this.sql_editor.read(cx).value().to_string();
                    this.schedule_debounced_store_save(cx);
                    cx.notify();
                }
                TextAreaEvent::Cancel if this.is_running_query => {
                    this.cancel_running_query(cx);
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &sidebar_search_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Cancel => {
                    this.sidebar_search_input.update(cx, |i, cx| i.clear(cx));
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &result_filter_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.grid.filter_query = this.result_filter_input.read(cx).value().to_string();
                    this.page_offset = 0;
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    this.result_filter_input.update(cx, |i, cx| i.clear(cx));
                    this.grid.filter_query.clear();
                    this.page_offset = 0;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &save_query_name_input,
            window,
            |this, _, event, _window, cx| {
                if matches!(event, TextInputEvent::Submit) {
                    this.save_current_query(cx);
                } else if matches!(event, TextInputEvent::Changed) {
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &conn_url_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => {
                    this.apply_parsed_modal_url(cx);
                }
                TextInputEvent::Cancel => {
                    this.close_new_connection_modal(window, cx);
                }
                _ => {}
            },
        ));

        let mut view = Self {
            pane_id,
            root_dir,
            focus_handle,
            store,
            schema: DbSchemaSnapshot::default(),
            expanded_tables: HashSet::new(),
            sidebar_open: true,
            sidebar_tab: SidebarTab::Schema,
            inspector_open: false,
            last_result,
            grid,
            selected_row: None,
            page_offset: 0,
            results_mode: ResultsViewMode::Grid,
            chart_kind: GridChartKind::Bar,
            chart_x_col,
            chart_y_col,
            query_generation: 0,
            active_query_cancel: None,
            is_running_query: false,
            schema_generation: 0,
            active_schema_cancel: None,
            is_loading_schema: false,
            connection_popup: Popup::default(),
            new_conn_modal_open: false,
            engine_cli_available: [false; 5],
            modal_engine: DbEngine::Sqlite,
            modal_read_only: true,
            modal_ssl_mode: String::new(),
            modal_last_parsed_url: None,
            modal_error: None,
            test_conn_generation: 0,
            active_test_cancel: None,
            is_testing_conn: false,
            test_conn_status: None,
            toast: None,
            toast_generation: 0,
            _autosave_task: None,
            sql_editor,
            sidebar_search_input,
            result_filter_input,
            save_query_name_input,
            conn_url_input,
            conn_name_input,
            conn_path_input,
            conn_host_input,
            conn_port_input,
            conn_db_input,
            conn_user_input,
            conn_pass_input,
            _subscriptions: subscriptions,
        };

        if view.store.active_connection().is_some() {
            view.refresh_schema(cx);
        }

        view
    }

    #[allow(dead_code)]
    pub fn pane_id(&self) -> PaneId {
        self.pane_id
    }

    #[allow(dead_code)]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_conn_modal_open {
            self.conn_url_input.update(cx, |i, cx| i.focus(window, cx));
        } else {
            self.sql_editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_root_dir(&mut self, root_dir: PathBuf, cx: &mut Context<Self>) {
        if self.root_dir == root_dir {
            return;
        }
        self.cancel_in_flight_tasks();
        self.root_dir = root_dir;
        self.store = load_db_store(&self.root_dir);
        self.schema = DbSchemaSnapshot::default();
        self.expanded_tables.clear();
        self.selected_row = None;
        self.inspector_open = false;
        self.page_offset = 0;

        let last_sql = self.store.last_sql.clone();
        self.sql_editor
            .update(cx, |ed, cx| ed.set_value(last_sql, cx));
        self.result_filter_input.update(cx, |i, cx| i.clear(cx));

        self.last_result = self.store.last_result_snapshot.clone();
        if let Some(res) = self.last_result.as_ref()
            && res.error.is_none()
        {
            self.grid = DataGridModel::new(res.columns.clone(), res.rows.clone());
            if let Some((x, y)) = detect_chartable_columns(&self.grid.columns, &self.grid.rows) {
                self.chart_x_col = x;
                self.chart_y_col = y;
            }
        } else {
            self.grid = DataGridModel::default();
        }

        self.emit_title_changed(cx);
        if self.store.active_connection().is_some() {
            self.refresh_schema(cx);
        }
        cx.notify();
    }

    pub fn open_sqlite_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.cancel_in_flight_tasks();
        let changed = ensure_file_connection_in_store(&mut self.store, &path);
        if changed {
            self.persist_store();
        }
        self.schema = DbSchemaSnapshot::default();
        self.expanded_tables.clear();
        self.emit_title_changed(cx);
        self.refresh_schema(cx);
        self.show_toast(
            format!(
                "Opened {}",
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("database")
            ),
            false,
            cx,
        );
        cx.notify();
    }

    pub fn summary_title(&self) -> String {
        match self.store.active_connection() {
            Some(conn) if !conn.name.trim().is_empty() => format!("DB — {}", conn.name.trim()),
            _ => "DB Client".to_string(),
        }
    }

    // ========================================================================
    // Internal Actions & Background Tasks
    // ========================================================================

    fn emit_title_changed(&self, cx: &mut Context<Self>) {
        cx.emit(DbClientViewEvent::TitleChanged {
            pane_id: self.pane_id,
            title: self.summary_title(),
        });
    }

    fn persist_store(&self) {
        let _ = save_db_store(&self.root_dir, &self.store);
    }

    fn set_editor_height(&mut self, height: Option<f32>, cx: &mut Context<Self>) {
        if self.store.sql_editor_height != height {
            self.store.sql_editor_height = height;
            self.schedule_debounced_store_save(cx);
            cx.notify();
        }
    }

    fn schedule_debounced_store_save(&mut self, cx: &mut Context<Self>) {
        self._autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTOSAVE_SQL_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |view, _| {
                view.persist_store();
            });
        }));
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self.toast = Some(DbToast {
            message: message.into(),
            is_error,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TOAST_DURATION_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_generation == generation {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn cancel_test_connection(&mut self) {
        self.test_conn_generation = self.test_conn_generation.wrapping_add(1);
        if let Some(handle) = self.active_test_cancel.take() {
            handle.cancel();
        }
        self.is_testing_conn = false;
    }

    fn cancel_in_flight_tasks(&mut self) {
        self.query_generation = self.query_generation.wrapping_add(1);
        if let Some(handle) = self.active_query_cancel.take() {
            handle.cancel();
        }
        self.is_running_query = false;

        self.schema_generation = self.schema_generation.wrapping_add(1);
        if let Some(handle) = self.active_schema_cancel.take() {
            handle.cancel();
        }
        self.is_loading_schema = false;

        self.cancel_test_connection();
    }

    fn cancel_running_query(&mut self, cx: &mut Context<Self>) {
        self.query_generation = self.query_generation.wrapping_add(1);
        if let Some(handle) = self.active_query_cancel.take() {
            handle.cancel();
        }
        self.is_running_query = false;
        self.show_toast("Query cancelled", false, cx);
        cx.notify();
    }

    fn select_connection(&mut self, conn_id: String, cx: &mut Context<Self>) {
        if self.store.active_connection_id.as_deref() == Some(conn_id.as_str()) {
            return;
        }
        self.cancel_in_flight_tasks();
        self.store.active_connection_id = Some(conn_id);
        self.store.sanitize();
        self.schema = DbSchemaSnapshot::default();
        self.expanded_tables.clear();
        self.persist_store();
        self.emit_title_changed(cx);
        self.refresh_schema(cx);
        cx.notify();
    }

    fn delete_connection(&mut self, conn_id: &str, cx: &mut Context<Self>) {
        let was_active = self.store.active_connection_id.as_deref() == Some(conn_id);
        self.store.connections.retain(|c| c.id != conn_id);
        self.store.sanitize();
        self.persist_store();
        if was_active {
            self.cancel_in_flight_tasks();
            self.schema = DbSchemaSnapshot::default();
            self.expanded_tables.clear();
            self.emit_title_changed(cx);
            if self.store.active_connection().is_some() {
                self.refresh_schema(cx);
            }
        }
        cx.notify();
    }

    fn toggle_active_read_only(&mut self, cx: &mut Context<Self>) {
        let active_id = self.store.active_connection().map(|c| c.id.clone());
        let Some(id) = active_id else {
            return;
        };
        let mut now_read_only = true;
        if let Some(conn) = self.store.connections.iter_mut().find(|c| c.id == id) {
            conn.read_only = !conn.read_only;
            now_read_only = conn.read_only;
        }
        self.persist_store();
        let msg = if now_read_only {
            "Read-Only enabled (write statements blocked)"
        } else {
            "Read/Write enabled (mutations permitted)"
        };
        self.show_toast(msg, false, cx);
        cx.notify();
    }

    fn create_and_open_sample_db(&mut self, cx: &mut Context<Self>) {
        let expected_root_dir = self.root_dir.clone();
        let root_dir = expected_root_dir.clone();
        self.show_toast("Creating sample SQLite playground DB…", false, cx);
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_executor()
                .spawn(async move { create_sample_playground_sqlite(&root_dir) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.root_dir != expected_root_dir {
                    return;
                }
                match created {
                    Ok(db_path) => {
                        view.cancel_in_flight_tasks();
                        ensure_file_connection_in_store(&mut view.store, &db_path);
                        view.store.last_sql = SAMPLE_PLAYGROUND_STARTER_SQL.to_string();
                        view.sql_editor.update(cx, |ed, cx| {
                            ed.set_value(SAMPLE_PLAYGROUND_STARTER_SQL, cx);
                        });
                        view.persist_store();
                        view.emit_title_changed(cx);
                        view.refresh_schema(cx);
                        view.run_sql_statement(SAMPLE_PLAYGROUND_STARTER_SQL.to_string(), cx);
                        view.show_toast("Sample playground SQLite DB ready", false, cx);
                    }
                    Err(err) => {
                        view.show_toast(err, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn refresh_schema(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.store.active_connection().cloned() else {
            self.schema = DbSchemaSnapshot::default();
            self.is_loading_schema = false;
            cx.notify();
            return;
        };

        self.schema_generation = self.schema_generation.wrapping_add(1);
        let generation = self.schema_generation;
        if let Some(prev) = self.active_schema_cancel.take() {
            prev.cancel();
        }
        let cancel = DbQueryCancelHandle::new();
        self.active_schema_cancel = Some(cancel.clone());
        self.is_loading_schema = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let snapshot = cx
                .background_executor()
                .spawn(async move { introspect_db_schema(&conn, Some(&cancel)) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.schema_generation != generation {
                    return;
                }
                view.is_loading_schema = false;
                view.active_schema_cancel = None;
                view.schema = snapshot;
                cx.notify();
            });
        })
        .detach();
    }

    fn run_current_query(&mut self, cx: &mut Context<Self>) {
        let sql = self.sql_editor.read(cx).value().to_string();
        self.run_sql_statement(sql, cx);
    }

    fn run_sql_statement(&mut self, sql: String, cx: &mut Context<Self>) {
        let trimmed = sql.trim().to_string();
        if trimmed.is_empty() {
            self.show_toast("Enter a SQL query or command to run", true, cx);
            return;
        }
        let Some(conn) = self.store.active_connection().cloned() else {
            self.show_toast("Select or create a database connection first", true, cx);
            return;
        };

        self.query_generation = self.query_generation.wrapping_add(1);
        let generation = self.query_generation;
        if let Some(prev) = self.active_query_cancel.take() {
            prev.cancel();
        }
        let cancel = DbQueryCancelHandle::new();
        self.active_query_cancel = Some(cancel.clone());
        self.is_running_query = true;
        self.store.last_sql = sql;
        cx.notify();

        let conn_id = conn.id.clone();
        let sql_for_run = trimmed.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { execute_db_query(&conn, &sql_for_run, Some(&cancel)) })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.query_generation != generation {
                    return;
                }
                view.is_running_query = false;
                view.active_query_cancel = None;

                let ok = result.error.is_none();
                let error_preview = result
                    .error
                    .as_deref()
                    .map(|e| truncate_single_line(e, 140));

                view.store.push_history(DbQueryHistoryEntry {
                    id: PaneId::new().0.to_string(),
                    timestamp_ms: now_unix_ms(),
                    connection_id: conn_id,
                    sql: trimmed,
                    row_count: result.row_count,
                    elapsed_ms: result.elapsed_ms,
                    ok,
                    error_preview,
                });

                if ok {
                    let same_shape =
                        !view.grid.columns.is_empty() && view.grid.columns == result.columns;
                    if same_shape {
                        view.grid
                            .update_rows_with_diff(result.columns.clone(), result.rows.clone());
                    } else {
                        let prev_filter = view.grid.filter_query.clone();
                        let mut next_grid =
                            DataGridModel::new(result.columns.clone(), result.rows.clone());
                        next_grid.filter_query = prev_filter;
                        view.grid = next_grid;
                        view.selected_row = None;
                        view.page_offset = 0;
                    }

                    // Keep chart column indices valid and sensible
                    if view.chart_x_col >= view.grid.columns.len()
                        || view.chart_y_col >= view.grid.columns.len()
                        || !same_shape
                    {
                        if let Some((x, y)) =
                            detect_chartable_columns(&view.grid.columns, &view.grid.rows)
                        {
                            view.chart_x_col = x;
                            view.chart_y_col = y;
                        } else {
                            view.chart_x_col = 0;
                            view.chart_y_col = view.grid.columns.len().saturating_sub(1);
                        }
                    }

                    if let Some(sel) = view.selected_row
                        && sel >= view.grid.rows.len()
                    {
                        view.selected_row = None;
                    }

                    view.store.last_result_snapshot =
                        Some(cap_snapshot_for_persistence(&result, MAX_PERSISTED_SNAPSHOT_ROWS));
                }

                view.last_result = Some(result);
                view.persist_store();
                cx.notify();
            });
        })
        .detach();
    }

    fn format_sql_in_editor(&mut self, cx: &mut Context<Self>) {
        let current = self.sql_editor.read(cx).value().to_string();
        if current.trim().is_empty() {
            return;
        }
        let formatted = format_sql_basic(&current);
        let cursor_end = formatted.len();
        self.sql_editor
            .update(cx, |ed, cx| ed.replace_all_text(formatted.clone(), cursor_end, cx));
        self.store.last_sql = formatted;
        self.persist_store();
        self.show_toast("Formatted SQL", false, cx);
        cx.notify();
    }

    fn load_table_preview(&mut self, table: &DbTableInfo, cx: &mut Context<Self>) {
        let engine = self
            .store
            .active_connection()
            .map(|c| c.engine)
            .unwrap_or(DbEngine::Sqlite);
        let sql = build_table_preview_query(engine, table);
        self.sql_editor
            .update(cx, |ed, cx| ed.set_value(sql.clone(), cx));
        self.store.last_sql = sql.clone();
        self.run_sql_statement(sql, cx);
    }

    fn save_current_query(&mut self, cx: &mut Context<Self>) {
        let sql = self.sql_editor.read(cx).value().trim().to_string();
        if sql.is_empty() {
            self.show_toast("SQL editor is empty", true, cx);
            return;
        }
        let raw_name = self.save_query_name_input.read(cx).value().trim().to_string();
        let name = if raw_name.is_empty() {
            derive_saved_query_name(&sql)
        } else {
            raw_name
        };
        let entry = DbSavedQuery {
            id: PaneId::new().0.to_string(),
            name: name.clone(),
            connection_id: self.store.active_connection().map(|c| c.id.clone()),
            sql,
            updated_at_ms: now_unix_ms(),
        };
        self.store.saved_queries.insert(0, entry);
        self.save_query_name_input.update(cx, |i, cx| i.clear(cx));
        self.persist_store();
        self.show_toast(format!("Saved query \"{name}\""), false, cx);
        cx.notify();
    }

    fn delete_saved_query(&mut self, query_id: &str, cx: &mut Context<Self>) {
        self.store.saved_queries.retain(|q| q.id != query_id);
        self.persist_store();
        cx.notify();
    }

    fn copy_csv_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let csv = self.grid.export_csv();
        if csv.is_empty() {
            self.show_toast("No rows to export", true, cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(csv));
        self.show_toast("Copied CSV to clipboard", false, cx);
    }

    fn copy_json_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let json = self.grid.export_json();
        if self.grid.rows.is_empty() {
            self.show_toast("No rows to export", true, cx);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        self.show_toast("Copied JSON to clipboard", false, cx);
    }

    fn copy_selected_row_json(&mut self, cx: &mut Context<Self>) {
        let Some(row_idx) = self.selected_row else {
            return;
        };
        let Some(row) = self.grid.rows.get(row_idx) else {
            return;
        };
        let json = format_row_as_pretty_json(&self.grid.columns, row);
        cx.write_to_clipboard(ClipboardItem::new_string(json));
        self.show_toast(format!("Copied Row #{} JSON", row_idx + 1), false, cx);
    }

    // ========================================================================
    // New Connection Modal State & Actions
    // ========================================================================

    fn refresh_engine_cli_availability(&mut self) {
        for (idx, &engine) in DbEngine::ALL.iter().enumerate() {
            if let Some(slot) = self.engine_cli_available.get_mut(idx) {
                *slot = engine.is_cli_available();
            }
        }
    }

    fn open_new_connection_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        popover::close_popup(self, cx, |v| &mut v.connection_popup);
        self.cancel_test_connection();
        self.refresh_engine_cli_availability();
        self.new_conn_modal_open = true;
        self.modal_engine = DbEngine::Sqlite;
        self.modal_read_only = true;
        self.modal_ssl_mode.clear();
        self.modal_last_parsed_url = None;
        self.modal_error = None;
        self.test_conn_status = None;

        self.conn_url_input.update(cx, |i, cx| i.clear(cx));
        self.conn_name_input.update(cx, |i, cx| i.clear(cx));
        self.conn_path_input.update(cx, |i, cx| i.clear(cx));
        self.conn_host_input
            .update(cx, |i, cx| i.set_value("127.0.0.1", cx));
        self.conn_port_input.update(cx, |i, cx| i.clear(cx));
        self.conn_db_input.update(cx, |i, cx| i.clear(cx));
        self.conn_user_input.update(cx, |i, cx| i.clear(cx));
        self.conn_pass_input.update(cx, |i, cx| i.clear(cx));

        self.conn_url_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn close_new_connection_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_test_connection();
        self.new_conn_modal_open = false;
        self.modal_ssl_mode.clear();
        self.modal_last_parsed_url = None;
        self.modal_error = None;
        self.test_conn_status = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn set_modal_engine(&mut self, engine: DbEngine, cx: &mut Context<Self>) {
        self.modal_engine = engine;
        self.modal_error = None;
        self.test_conn_status = None;
        if !engine.is_file_based() {
            let port_str = engine.default_port().to_string();
            self.conn_port_input
                .update(cx, |i, cx| i.set_value(port_str, cx));
        }
        cx.notify();
    }

    fn populate_modal_from_parsed(
        &mut self,
        parsed: DbConnection,
        preserve_existing_name: bool,
        cx: &mut Context<Self>,
    ) {
        self.modal_engine = parsed.engine;
        self.modal_read_only = parsed.read_only;
        self.modal_ssl_mode = parsed.ssl_mode;
        self.modal_error = None;
        self.test_conn_status = None;

        let keep_name = preserve_existing_name
            && !self.conn_name_input.read(cx).value().trim().is_empty();
        if !keep_name {
            self.conn_name_input
                .update(cx, |i, cx| i.set_value(parsed.name, cx));
        }
        self.conn_path_input
            .update(cx, |i, cx| i.set_value(parsed.file_path, cx));
        self.conn_host_input
            .update(cx, |i, cx| i.set_value(parsed.host, cx));
        let port_str = if parsed.port > 0 {
            parsed.port.to_string()
        } else {
            String::new()
        };
        self.conn_port_input
            .update(cx, |i, cx| i.set_value(port_str, cx));
        self.conn_db_input
            .update(cx, |i, cx| i.set_value(parsed.database, cx));
        self.conn_user_input
            .update(cx, |i, cx| i.set_value(parsed.username, cx));
        self.conn_pass_input
            .update(cx, |i, cx| i.set_value(parsed.password, cx));
    }

    fn apply_parsed_modal_url(&mut self, cx: &mut Context<Self>) {
        let raw = self.conn_url_input.read(cx).value().trim().to_string();
        match parse_connection_url(&raw) {
            Ok(parsed) => {
                self.populate_modal_from_parsed(parsed, false, cx);
                self.modal_last_parsed_url = Some(raw);
                self.show_toast("Parsed connection URL", false, cx);
            }
            Err(err) => {
                self.modal_error = Some(err);
            }
        }
        cx.notify();
    }

    fn maybe_auto_parse_modal_url(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let raw_url = self.conn_url_input.read(cx).value().trim().to_string();
        if raw_url.is_empty()
            || self.modal_last_parsed_url.as_deref() == Some(raw_url.as_str())
        {
            return Ok(());
        }

        let is_unpopulated = if self.modal_engine.is_file_based() {
            self.conn_path_input.read(cx).value().trim().is_empty()
        } else {
            let host = self.conn_host_input.read(cx).value().trim().to_string();
            let db = self.conn_db_input.read(cx).value().trim().to_string();
            let user = self.conn_user_input.read(cx).value().trim().to_string();
            (host.is_empty() || host == "127.0.0.1") && db.is_empty() && user.is_empty()
        };

        if !is_unpopulated {
            return Ok(());
        }

        let parsed = parse_connection_url(&raw_url)?;
        self.populate_modal_from_parsed(parsed, true, cx);
        self.modal_last_parsed_url = Some(raw_url);
        Ok(())
    }

    fn build_modal_connection(&self, cx: &App) -> Result<DbConnection, String> {
        let engine = self.modal_engine;
        let name_raw = self.conn_name_input.read(cx).value().trim().to_string();
        let file_path = self.conn_path_input.read(cx).value().trim().to_string();
        let host = self.conn_host_input.read(cx).value().trim().to_string();
        let port_raw = self.conn_port_input.read(cx).value().trim().to_string();
        let database = self.conn_db_input.read(cx).value().trim().to_string();
        let username = self.conn_user_input.read(cx).value().trim().to_string();
        let password = self.conn_pass_input.read(cx).value().to_string();

        if engine.is_file_based() {
            if file_path.is_empty() {
                return Err(format!("{} requires a database file path.", engine.label()));
            }
            let name = if name_raw.is_empty() {
                Path::new(&file_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(engine.label())
                    .to_string()
            } else {
                name_raw
            };
            return Ok(DbConnection {
                id: PaneId::new().0.to_string(),
                name,
                engine,
                host: String::new(),
                port: 0,
                database: String::new(),
                username: String::new(),
                password: String::new(),
                file_path,
                read_only: self.modal_read_only,
                ssl_mode: String::new(),
                color_tag: default_engine_color_tag(engine).to_string(),
            });
        }

        let resolved_host = if host.is_empty() {
            "127.0.0.1".to_string()
        } else {
            host
        };
        let port = if port_raw.is_empty() {
            engine.default_port()
        } else {
            port_raw
                .parse::<u16>()
                .map_err(|_| format!("Invalid port number \"{port_raw}\"."))?
        };
        let name = if name_raw.is_empty() {
            if database.is_empty() {
                format!("{} ({resolved_host})", engine.label())
            } else {
                format!("{resolved_host}/{database}")
            }
        } else {
            name_raw
        };

        Ok(DbConnection {
            id: PaneId::new().0.to_string(),
            name,
            engine,
            host: resolved_host,
            port,
            database,
            username,
            password,
            file_path: String::new(),
            read_only: self.modal_read_only,
            ssl_mode: self.modal_ssl_mode.clone(),
            color_tag: default_engine_color_tag(engine).to_string(),
        })
    }

    fn run_modal_test_connection(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = self.maybe_auto_parse_modal_url(cx) {
            self.modal_error = Some(err);
            self.test_conn_status = None;
            cx.notify();
            return;
        }
        let conn = match self.build_modal_connection(cx) {
            Ok(c) => c,
            Err(err) => {
                self.modal_error = Some(err);
                self.test_conn_status = None;
                cx.notify();
                return;
            }
        };

        self.cancel_test_connection();
        self.modal_error = None;
        self.test_conn_status = None;
        let cancel = DbQueryCancelHandle::new();
        self.active_test_cancel = Some(cancel.clone());
        self.is_testing_conn = true;
        let generation = self.test_conn_generation;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { test_db_connection(&conn, Some(&cancel)) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.test_conn_generation != generation {
                    return;
                }
                view.is_testing_conn = false;
                view.active_test_cancel = None;
                view.test_conn_status = Some(outcome);
                cx.notify();
            });
        })
        .detach();
    }

    fn save_modal_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.maybe_auto_parse_modal_url(cx) {
            self.modal_error = Some(err);
            cx.notify();
            return;
        }
        let conn = match self.build_modal_connection(cx) {
            Ok(c) => c,
            Err(err) => {
                self.modal_error = Some(err);
                cx.notify();
                return;
            }
        };
        let conn_name = conn.name.clone();
        let conn_id = conn.id.clone();
        self.cancel_in_flight_tasks();
        self.store.connections.push(conn);
        self.store.active_connection_id = Some(conn_id);
        self.store.sanitize();
        self.persist_store();

        self.new_conn_modal_open = false;
        self.modal_ssl_mode.clear();
        self.modal_last_parsed_url = None;
        self.modal_error = None;
        self.test_conn_status = None;
        self.schema = DbSchemaSnapshot::default();
        self.expanded_tables.clear();
        self.emit_title_changed(cx);
        self.refresh_schema(cx);
        self.show_toast(format!("Connected to {conn_name}"), false, cx);
        self.sql_editor.update(cx, |ed, cx| ed.focus(window, cx));
        cx.notify();
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        if ks.key == "escape"
            && !ks.modifiers.platform
            && !ks.modifiers.control
            && !ks.modifiers.alt
        {
            if self.connection_popup.is_open() {
                popover::close_popup(self, cx, |v| &mut v.connection_popup);
                cx.stop_propagation();
            } else if self.new_conn_modal_open {
                self.close_new_connection_modal(window, cx);
                cx.stop_propagation();
            }
        } else if ks.key == "enter"
            && (ks.modifiers.platform || ks.modifiers.control)
            && !self.new_conn_modal_open
        {
            self.run_current_query(cx);
            cx.stop_propagation();
        }
    }

    // ========================================================================
    // Rendering: Top Toolbar + Floating Connection Picker Popover
    // ========================================================================

    fn render_toolbar(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let active_conn = self.store.active_connection();
        let has_conn = active_conn.is_some();

        // Sidebar toggle
        let sidebar_btn = div()
            .id(("db-sidebar-toggle", pane_key))
            .size(px(28.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(self.sidebar_open, |el| el.bg(bt.element_active))
            .when(!self.sidebar_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .tooltip(|w, cx| Tooltip::text("Toggle Schema Sidebar", w, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
            }))
            .child(
                bicons::icon(glyph::PanelLeft)
                    .size(px(14.5))
                    .text_color(if self.sidebar_open {
                        bt.text
                    } else {
                        bt.text_muted
                    }),
            );

        // Connection picker trigger button
        let conn_trigger_inner = div()
            .id(("db-conn-picker-btn", pane_key))
            .h(px(28.0))
            .max_w(px(260.0))
            .px(px(8.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(if self.connection_popup.is_open() {
                bt.border_strong
            } else {
                bt.border
            })
            .bg(if self.connection_popup.is_open() {
                bt.element_active
            } else {
                bt.surface_raised
            })
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .when(!self.connection_popup.is_open(), |el| {
                el.hover(move |s| s.bg(hover_bg))
            })
            .when_some(active_conn, |el, conn| {
                el.child(render_engine_badge(conn.engine, bt)).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(conn.name.clone()),
                )
            })
            .when(active_conn.is_none(), |el| {
                el.child(
                    bicons::icon(glyph::Database)
                        .size(px(13.0))
                        .text_color(bt.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text_muted)
                        .child("Select Connection…"),
                )
            })
            .child(
                bicons::icon(glyph::ChevronDown)
                    .size(px(12.0))
                    .text_color(bt.text_muted),
            );

        let conn_trigger = popover::menu_trigger(
            conn_trigger_inner,
            |v: &mut Self| &mut v.connection_popup,
            |_| (),
            cx,
        );

        let conn_picker_wrap = div()
            .relative()
            .child(conn_trigger)
            .when(self.connection_popup.get().is_some(), |el| {
                el.child(self.render_connection_popover(bt, cx))
            });

        // Read-Only safety toggle pill
        let read_only_pill = active_conn.map(|conn| {
            let ro = conn.read_only;
            let (bg, border, fg) = if ro {
                (
                    bt.success.opacity(0.13),
                    bt.success.opacity(0.32),
                    bt.success_muted,
                )
            } else {
                (
                    bt.warning.opacity(0.15),
                    bt.warning.opacity(0.36),
                    bt.warning_muted,
                )
            };
            let tip_text = if ro {
                "Read-Only mode active — mutating SQL/Redis commands are blocked. Click to unlock."
            } else {
                "Read/Write mode — write statements are permitted. Click to enable Read-Only safety."
            };
            div()
                .id(("db-readonly-pill", pane_key))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.86))
                .tooltip(move |w, cx| Tooltip::text(tip_text, w, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_active_read_only(cx);
                }))
                .child(
                    bicons::icon(if ro { glyph::Lock } else { glyph::LockOpen })
                        .size(px(11.5))
                        .text_color(fg),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(if ro { "Read-Only" } else { "Read/Write" }),
                )
        });

        // Right controls: Refresh Schema, Format SQL, Run / Cancel
        let refresh_btn = div()
            .id(("db-refresh-schema-btn", pane_key))
            .h(px(26.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .when(has_conn, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_schema(cx);
                    }))
            })
            .tooltip(|w, cx| Tooltip::text("Refresh Database Schema", w, cx))
            .child(if self.is_loading_schema {
                mini_gradient_spinner(
                    format!("db-schema-spin-{pane_key}"),
                    2.0,
                    Painter::of(cx),
                    cx,
                )
                .into_any_element()
            } else {
                bicons::icon(glyph::RefreshCw)
                    .size(px(12.5))
                    .text_color(if has_conn { bt.text_muted } else { bt.text_faint })
                    .into_any_element()
            })
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if has_conn { bt.text_muted } else { bt.text_faint })
                    .child("Schema"),
            );

        let format_btn = div()
            .id(("db-format-sql-btn", pane_key))
            .h(px(26.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(|w, cx| Tooltip::text("Format SQL Clauses", w, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.format_sql_in_editor(cx);
            }))
            .child(
                bicons::icon(glyph::Sparkles)
                    .size(px(12.0))
                    .text_color(bt.text_muted),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(bt.text_muted)
                    .child("Format"),
            );

        let run_or_cancel_btn = if self.is_running_query {
            div()
                .id(("db-cancel-query-btn", pane_key))
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(bt.danger_strong)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_running_query(cx);
                }))
                .child(mini_gradient_spinner(
                    format!("db-run-spin-{pane_key}"),
                    2.0,
                    Painter::of(cx),
                    cx,
                ))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.on_accent)
                        .child("Cancel"),
                )
        } else {
            div()
                .id(("db-run-query-btn", pane_key))
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(if has_conn {
                    bt.accent_strong
                } else {
                    bt.ink(0.08)
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .when(has_conn, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_current_query(cx);
                        }))
                })
                .child(
                    bicons::icon(glyph::Play)
                        .size(px(11.5))
                        .text_color(if has_conn { bt.on_accent } else { bt.text_faint }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if has_conn { bt.on_accent } else { bt.text_faint })
                        .child("Run"),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(if has_conn {
                            bt.on_accent.opacity(0.18)
                        } else {
                            bt.ink(0.06)
                        })
                        .font_family(ui_font_mono(bt))
                        .text_size(px(10.0))
                        .text_color(if has_conn {
                            bt.on_accent.opacity(0.9)
                        } else {
                            bt.text_faint
                        })
                        .child("⌘↵"),
                )
        };

        div()
            .w_full()
            .min_h(px(42.0))
            .flex_wrap()
            .py(px(6.0))
            .flex_none()
            .px(px(10.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .min_w_0()
                    .flex_wrap()
                    .gap(px(7.0))
                    .child(sidebar_btn)
                    .child(conn_picker_wrap)
                    .when_some(read_only_pill, |el, pill| el.child(pill)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .gap(px(6.0))
                    .child(refresh_btn)
                    .child(format_btn)
                    .child(run_or_cancel_btn),
            )
            .into_any_element()
    }

    fn render_connection_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let active_id = self.store.active_connection().map(|c| c.id.as_str());

        let conn_rows: Vec<AnyElement> = self
            .store
            .connections
            .iter()
            .enumerate()
            .map(|(idx, conn)| {
                let is_active = active_id == Some(conn.id.as_str());
                let conn_id_select = conn.id.clone();
                let conn_id_delete = conn.id.clone();
                let subtitle = connection_subtitle(conn);

                popover::menu_row(bt, is_active, None)
                    .id(SharedString::from(format!("db-conn-opt-{pane_key}-{idx}")))
                    .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_connection(conn_id_select.clone(), cx);
                        popover::close_popup(this, cx, |v| &mut v.connection_popup);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .child(render_engine_badge(conn.engine, bt))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text)
                                            .child(conn.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(ui_font_mono(bt))
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .when(conn.read_only, |el| {
                                el.child(
                                    bicons::icon(glyph::Lock)
                                        .size(px(11.0))
                                        .text_color(bt.success_muted),
                                )
                            })
                            .when(is_active, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(12.5))
                                        .text_color(bt.accent),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "db-conn-del-{pane_key}-{idx}"
                                    )))
                                    .size(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.75))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_connection(&conn_id_delete, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(11.0))
                                            .text_color(bt.text_faint),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("db-conn-popover-card", pane_key))
                .w(px(300.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(popover::menu_heading(bt, "Connections"))
                .when(conn_rows.is_empty(), |el| {
                    el.child(popover::menu_note(
                        bt,
                        "No saved connections yet. Create a sample DB or add one below.",
                    ))
                })
                .children(conn_rows)
                .child(popover::divider(bt))
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("db-pop-new-conn", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_connection_modal(window, cx);
                        }))
                        .child(
                            bicons::icon(glyph::Plus)
                                .size(px(13.0))
                                .text_color(bt.accent),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("New Connection…"),
                        ),
                )
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("db-pop-sample-db", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            popover::close_popup(this, cx, |v| &mut v.connection_popup);
                            this.create_and_open_sample_db(cx);
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::Sparkles)
                                .size(px(13.0))
                                .text_color(bt.success),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(bt.text)
                                        .child("Create Sample SQLite DB"),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child(".term-emu/playground.sqlite (4 tables)"),
                                ),
                        ),
                ),
            |v: &mut Self| &mut v.connection_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("db-conn-pop-{pane_key}")),
            card.into_any_element(),
            self.connection_popup.closing_since(),
        )
    }

    // ========================================================================
    // Rendering: Left Collapsible Sidebar (Schema | Saved | History)
    // ========================================================================

    fn render_sidebar(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);
        let search_query = self.sidebar_search_input.read(cx).value().trim().to_lowercase();

        // Segmented switch
        let mut tabs_bar = div()
            .w_full()
            .p(px(2.0))
            .rounded(px(7.0))
            .bg(bt.ink(0.045))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0));

        for &tab in SidebarTab::ALL {
            let active = tab == self.sidebar_tab;
            tabs_bar = tabs_bar.child(
                div()
                    .id(SharedString::from(format!(
                        "db-side-tab-{pane_key}-{}",
                        tab.label()
                    )))
                    .flex_1()
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { bt.text } else { bt.text_muted })
                    .when(active, |el| el.bg(bt.surface_raised).border_1().border_color(bt.border_faint))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sidebar_tab = tab;
                        cx.notify();
                    }))
                    .child(tab.label()),
            );
        }

        // Search input box
        let search_box = div()
            .w_full()
            .h(px(27.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(bt.input_bg)
            .border_1()
            .border_color(bt.border)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                bicons::icon(glyph::Search)
                    .size(px(12.0))
                    .text_color(bt.text_faint),
            )
            .child(div().flex_1().min_w_0().child(self.sidebar_search_input.clone()))
            .when(!search_query.is_empty(), |el| {
                el.child(
                    div()
                        .id(("db-side-search-clear", pane_key))
                        .size(px(16.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_search_input.update(cx, |i, cx| i.clear(cx));
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(10.5))
                                .text_color(bt.text_muted),
                        ),
                )
            });

        // Scrollable list body
        let mut body = div()
            .id(("db-sidebar-list", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(3.0));

        match self.sidebar_tab {
            SidebarTab::Schema => {
                body = self.populate_schema_sidebar(body, &search_query, bt, cx);
            }
            SidebarTab::Saved => {
                body = self.populate_saved_sidebar(body, &search_query, bt, &font_mono, cx);
            }
            SidebarTab::History => {
                body = self.populate_history_sidebar(body, &search_query, bt, &font_mono, cx);
            }
        }

        div()
            .w(px(SIDEBAR_WIDTH))
            .min_w(px(158.0))
            .max_w(relative(0.3))
            .overflow_hidden()
            .h_full()
            .flex_shrink_0()
            .bg(bt.surface)
            .border_r_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .min_h_0()
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(tabs_bar)
                    .child(search_box),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("db-sidebar-vp-{pane_key}")),
                    body,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn populate_schema_sidebar(
        &self,
        mut body: gpui::Stateful<gpui::Div>,
        search_query: &str,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        if self.store.active_connection().is_none() {
            return body.child(
                div()
                    .w_full()
                    .mt(px(8.0))
                    .flex_none()
                    .p(px(8.0))
                    .rounded(px(10.0))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Database)
                                    .size(px(15.0))
                                    .text_color(bt.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Connect"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child("Try a sample or add a connection. Read-only by default."),
                    )
                    .child(
                        div()
                            .id(("db-welcome-sample-btn", pane_key))
                            .w_full()
                            .h(px(28.0))
                            .tooltip(|w, cx| Tooltip::text("Create Sample SQLite DB", w, cx))
                            .rounded(px(7.0))
                            .bg(bt.accent_strong)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_and_open_sample_db(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(12.0))
                                    .text_color(bt.on_accent),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.on_accent)
                                    .child("Sample SQLite"),
                            ),
                    )
                    .child(
                        div()
                            .id(("db-welcome-new-conn-btn", pane_key))
                            .w_full()
                            .h(px(28.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(bt.border)
                            .bg(bt.surface_raised)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_connection_modal(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::Plus)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child("New Connection"),
                            ),
                    ),
            );
        }

        if let Some(err) = self.schema.error.as_deref() {
            body = body.child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(bt.danger.opacity(0.1))
                    .border_1()
                    .border_color(bt.danger.opacity(0.28))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.danger_muted)
                            .child(err.to_string()),
                    )
                    .child(
                        div()
                            .id(("db-schema-retry-btn", pane_key))
                            .self_start()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(bt.danger.opacity(0.35))
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .text_color(bt.danger_muted)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_schema(cx);
                            }))
                            .child("Retry Introspection"),
                    ),
            );
        }

        if self.is_loading_schema && self.schema.tables.is_empty() {
            return body.child(
                div()
                    .w_full()
                    .py(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(mini_gradient_spinner(
                        format!("db-side-load-spin-{pane_key}"),
                        2.0,
                        Painter::of(cx),
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(bt.text_muted)
                            .child("Introspecting schema…"),
                    ),
            );
        }

        let filtered_tables: Vec<&DbTableInfo> = self
            .schema
            .tables
            .iter()
            .filter(|tbl| {
                if search_query.is_empty() {
                    return true;
                }
                tbl.name.to_lowercase().contains(search_query)
                    || tbl
                        .columns
                        .iter()
                        .any(|c| c.name.to_lowercase().contains(search_query))
            })
            .collect();

        if filtered_tables.is_empty() {
            return body.child(
                div()
                    .w_full()
                    .py(px(18.0))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(bt.text_faint)
                    .child(if self.schema.tables.is_empty() {
                        "No tables found in this database."
                    } else {
                        "No matching tables or columns."
                    }),
            );
        }

        for (t_idx, table) in filtered_tables.into_iter().enumerate() {
            let table_key = format!("{}.{}", table.schema, table.name);
            let is_expanded = self.expanded_tables.contains(&table_key);
            let toggle_key = table_key.clone();
            let table_for_click = table.clone();
            let is_view = table.kind.eq_ignore_ascii_case("view");

            let table_row = div()
                .w_full()
                .h(px(27.0))
                .px(px(5.0))
                .rounded(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .hover(move |s| s.bg(hover_bg))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "db-tbl-exp-{pane_key}-{t_idx}"
                        )))
                        .size(px(18.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.expanded_tables.remove(&toggle_key) {
                                this.expanded_tables.insert(toggle_key.clone());
                            }
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(if is_expanded {
                                glyph::ChevronDown
                            } else {
                                glyph::ChevronRight
                            })
                            .size(px(11.5))
                            .text_color(bt.text_faint),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "db-tbl-open-{pane_key}-{t_idx}"
                        )))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_table_preview(&table_for_click, cx);
                        }))
                        .child(
                            bicons::icon(if is_view {
                                glyph::Layers
                            } else {
                                glyph::Grid3x3
                            })
                            .size(px(12.0))
                            .text_color(if is_view { bt.warning_muted } else { bt.accent }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(table.name.clone()),
                        )
                        .when_some(table.row_count, |el, count| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(bt.ink(0.055))
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(count.to_string()),
                            )
                        }),
                );

            body = body.child(table_row);

            if is_expanded {
                let mut col_list = div()
                    .w_full()
                    .pl(px(22.0))
                    .pr(px(4.0))
                    .pb(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));

                for col in &table.columns {
                    col_list = col_list.child(
                        div()
                            .w_full()
                            .h(px(22.0))
                            .px(px(5.0))
                            .rounded(px(4.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(col.primary_key, |el| {
                                        el.child(
                                            div()
                                                .flex_none()
                                                .px(px(3.5))
                                                .py(px(0.5))
                                                .rounded(px(3.0))
                                                .bg(bt.accent.opacity(0.16))
                                                .font_family(font_mono.clone())
                                                .text_size(px(8.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.accent)
                                                .child("PK"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(bt.text.opacity(0.88))
                                            .child(col.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .when(!col.data_type.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .font_family(font_mono.clone())
                                                .text_size(px(9.5))
                                                .text_color(bt.text_faint)
                                                .child(col.data_type.to_ascii_lowercase()),
                                        )
                                    })
                                    .when(col.nullable, |el| {
                                        el.child(
                                            div()
                                                .size(px(5.0))
                                                .rounded_full()
                                                .bg(bt.text_faint.opacity(0.55)),
                                        )
                                    }),
                            ),
                    );
                }

                body = body.child(col_list);
            }
        }

        body
    }

    fn populate_saved_sidebar(
        &self,
        mut body: gpui::Stateful<gpui::Div>,
        search_query: &str,
        bt: &BezelTheme,
        font_mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;

        // Compact save-current bar at top of Saved tab
        body = body.child(
            div()
                .w_full()
                .mb(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(26.0))
                        .px(px(7.0))
                        .rounded(px(6.0))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .child(self.save_query_name_input.clone()),
                )
                .child(
                    div()
                        .id(("db-save-query-side-btn", pane_key))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(bt.accent.opacity(0.16))
                        .border_1()
                        .border_color(bt.accent.opacity(0.32))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.accent)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_current_query(cx);
                        }))
                        .child("+ Save"),
                ),
        );

        let filtered: Vec<&DbSavedQuery> = self
            .store
            .saved_queries
            .iter()
            .filter(|q| {
                search_query.is_empty()
                    || q.name.to_lowercase().contains(search_query)
                    || q.sql.to_lowercase().contains(search_query)
            })
            .collect();

        if filtered.is_empty() {
            return body.child(
                div()
                    .w_full()
                    .py(px(20.0))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(bt.text_faint)
                    .child(if self.store.saved_queries.is_empty() {
                        "No saved queries yet. Save your active SQL above."
                    } else {
                        "No saved queries match your filter."
                    }),
            );
        }

        for (idx, saved) in filtered.into_iter().enumerate() {
            let sql_load = saved.sql.clone();
            let id_del = saved.id.clone();

            body = body.child(
                div()
                    .id(SharedString::from(format!("db-saved-row-{pane_key}-{idx}")))
                    .w_full()
                    .p(px(7.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(bt.border_faint)
                    .bg(bt.surface_card)
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.sql_editor
                            .update(cx, |ed, cx| ed.set_value(sql_load.clone(), cx));
                        this.store.last_sql = sql_load.clone();
                        this.sql_editor.update(cx, |ed, cx| ed.focus(window, cx));
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child(saved.name.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "db-saved-del-{pane_key}-{idx}"
                                    )))
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.75))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_saved_query(&id_del, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Trash)
                                            .size(px(11.0))
                                            .text_color(bt.text_faint),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .font_family(font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child(truncate_single_line(&saved.sql, 64)),
                    ),
            );
        }

        body
    }

    fn populate_history_sidebar(
        &self,
        mut body: gpui::Stateful<gpui::Div>,
        search_query: &str,
        bt: &BezelTheme,
        font_mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;

        let filtered: Vec<&DbQueryHistoryEntry> = self
            .store
            .history
            .iter()
            .filter(|h| search_query.is_empty() || h.sql.to_lowercase().contains(search_query))
            .collect();

        if filtered.is_empty() {
            return body.child(
                div()
                    .w_full()
                    .py(px(20.0))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(bt.text_faint)
                    .child(if self.store.history.is_empty() {
                        "Executed queries will appear here."
                    } else {
                        "No history entries match your filter."
                    }),
            );
        }

        for (idx, entry) in filtered.into_iter().enumerate() {
            let sql_restore = entry.sql.clone();
            let dot_color = if entry.ok { bt.success } else { bt.danger };
            let meta_str = if entry.ok {
                format!("{} rows · {} ms", entry.row_count, entry.elapsed_ms)
            } else {
                format!("Error · {} ms", entry.elapsed_ms)
            };

            body = body.child(
                div()
                    .id(SharedString::from(format!("db-hist-row-{pane_key}-{idx}")))
                    .w_full()
                    .p(px(7.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(bt.border_faint)
                    .bg(bt.surface_card)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.sql_editor
                            .update(cx, |ed, cx| ed.set_value(sql_restore.clone(), cx));
                        this.store.last_sql = sql_restore.clone();
                        this.sql_editor.update(cx, |ed, cx| ed.focus(window, cx));
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(status_dot(dot_color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text)
                                    .child(truncate_single_line(&entry.sql, 60)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.0))
                            .text_color(if entry.ok {
                                bt.text_faint
                            } else {
                                bt.danger_muted
                            })
                            .child(meta_str),
                    ),
            );
        }

        body
    }

    // ========================================================================
    // Rendering: SQL Editor + Results Panel + Right Row/JSON Inspector
    // ========================================================================

    fn render_sql_editor_panel(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        let breadcrumb = match self.store.active_connection() {
            Some(conn) => format!(
                "{} · {}",
                conn.engine.short_code(),
                connection_subtitle(conn)
            ),
            None => "Not connected".to_string(),
        };

        let header = div()
            .w_full()
            .h(px(30.0))
            .flex_none()
            .px(px(10.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Code)
                            .size(px(12.0))
                            .text_color(bt.text_faint),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(font_mono)
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(breadcrumb),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .id(("db-ed-save-btn", pane_key))
                            .h(px(21.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_current_query(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Save)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child("Save Query"),
                            ),
                    )
                    .child(
                        div()
                            .id(("db-ed-format-btn", pane_key))
                            .h(px(21.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.format_sql_in_editor(cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child("Format"),
                            ),
                    ),
            );

        div()
            .w_full()
            .h(px(preferred_editor_height(self.store.sql_editor_height)))
            .max_h(relative(SQL_EDITOR_MAX_FRACTION))
            .overflow_hidden()
            .flex_none()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .border_b_1()
            .border_color(bt.border)
            .child(header)
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .child(self.sql_editor.clone()),
            )
            .into_any_element()
    }

    fn render_results_panel(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);
        let filter_val = self.result_filter_input.read(cx).value().to_string();

        // Telemetry left cluster
        let mut telemetry = div()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(7.0));

        if self.is_running_query {
            telemetry = telemetry
                .child(mini_gradient_spinner(
                    format!("db-res-spin-{pane_key}"),
                    2.0,
                    Painter::of(cx),
                    cx,
                ))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(bt.accent)
                        .child("Executing query…"),
                );
        } else if let Some(res) = self.last_result.as_ref() {
            let ok = res.error.is_none();
            telemetry = telemetry.child(status_dot(if ok { bt.success } else { bt.danger }));
            if ok {
                let rows_label = if let Some(affected) = res.affected_rows {
                    format!("{affected} affected")
                } else {
                    format!("{} rows", res.row_count)
                };
                telemetry = telemetry
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(rows_label),
                    )
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(format!("{} ms", res.elapsed_ms)),
                    );

                if res.truncated {
                    telemetry = telemetry.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(bt.warning.opacity(0.15))
                            .text_size(px(10.0))
                            .text_color(bt.warning_muted)
                            .child("Truncated"),
                    );
                }

                let changed_count = self.grid.changed_cells.len();
                if changed_count > 0 {
                    telemetry = telemetry.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(bt.accent.opacity(0.16))
                            .border_1()
                            .border_color(bt.accent.opacity(0.32))
                            .font_family(font_mono.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.accent)
                            .child(format!("{changed_count} changed")),
                    );
                }
            } else {
                telemetry = telemetry.child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.danger_muted)
                        .child(format!("Query failed ({} ms)", res.elapsed_ms)),
                );
            }
        } else {
            telemetry = telemetry.child(
                div()
                    .text_size(px(11.0))
                    .text_color(bt.text_faint)
                    .child("Ready"),
            );
        }

        // Filter results input
        let filter_box = div()
            .w(px(164.0))
            .h(px(24.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .bg(bt.input_bg)
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                bicons::icon(glyph::Search)
                    .size(px(11.0))
                    .text_color(bt.text_faint),
            )
            .child(div().flex_1().min_w_0().child(self.result_filter_input.clone()))
            .when(!filter_val.is_empty(), |el| {
                el.child(
                    div()
                        .id(("db-res-filter-clear", pane_key))
                        .size(px(15.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.result_filter_input.update(cx, |i, cx| i.clear(cx));
                            this.grid.filter_query.clear();
                            this.page_offset = 0;
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(10.0))
                                .text_color(bt.text_muted),
                        ),
                )
            });

        // View mode segmented tabs: Grid | Chart | JSON
        let mut mode_tabs = div()
            .p(px(2.0))
            .rounded(px(6.0))
            .bg(bt.ink(0.045))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0));

        for &mode in ResultsViewMode::ALL {
            let active = mode == self.results_mode;
            mode_tabs = mode_tabs.child(
                div()
                    .id(SharedString::from(format!(
                        "db-res-mode-{pane_key}-{}",
                        mode.label()
                    )))
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { bt.text } else { bt.text_muted })
                    .when(active, |el| el.bg(bt.surface_raised))
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.results_mode = mode;
                        cx.notify();
                    }))
                    .child(mode.label()),
            );
        }

        // Export CSV / JSON + Inspector toggle
        let export_csv_btn = div()
            .id(("db-export-csv", pane_key))
            .h(px(24.0))
            .px(px(7.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(|w, cx| Tooltip::text("Copy Visible Rows as CSV", w, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.copy_csv_to_clipboard(cx);
            }))
            .child(
                bicons::icon(glyph::Download)
                    .size(px(11.0))
                    .text_color(bt.text_muted),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(bt.text_muted)
                    .child("CSV"),
            );

        let export_json_btn = div()
            .id(("db-export-json", pane_key))
            .h(px(24.0))
            .px(px(7.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(|w, cx| Tooltip::text("Copy Visible Rows as JSON", w, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.copy_json_to_clipboard(cx);
            }))
            .child(
                bicons::icon(glyph::FileBraces)
                    .size(px(11.0))
                    .text_color(bt.text_muted),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(bt.text_muted)
                    .child("JSON"),
            );

        let inspector_toggle = div()
            .id(("db-inspector-toggle", pane_key))
            .size(px(24.0))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(self.inspector_open, |el| el.bg(bt.element_active))
            .when(!self.inspector_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .tooltip(|w, cx| Tooltip::text("Toggle Row / JSON Inspector", w, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.inspector_open = !this.inspector_open;
                cx.notify();
            }))
            .child(
                bicons::icon(glyph::PanelRight)
                    .size(px(13.5))
                    .text_color(if self.inspector_open {
                        bt.text
                    } else {
                        bt.text_muted
                    }),
            );

        let telemetry_bar = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(telemetry)
            .child(filter_box)
            .child(mode_tabs)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(export_csv_btn)
                    .child(export_json_btn)
                    .child(inspector_toggle),
            );

        // Error banner if query returned an error
        let error_banner = self.last_result.as_ref().and_then(|res| {
            let err = res.error.as_deref()?;
            let is_ro_block = err.contains("Read-only mode blocked");
            Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(12.0))
                    .py(px(9.0))
                    .bg(bt.danger.opacity(0.11))
                    .border_b_1()
                    .border_color(bt.danger.opacity(0.28))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(7.0))
                            .child(
                                bicons::icon(glyph::TriangleAlert)
                                    .size(px(14.0))
                                    .text_color(bt.danger),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(font_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(bt.danger_muted)
                                    .child(err.to_string()),
                            ),
                    )
                    .when(is_ro_block, |el| {
                        el.child(
                            div()
                                .id(("db-unlock-ro-btn", pane_key))
                                .flex_none()
                                .h(px(24.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .bg(bt.warning.opacity(0.18))
                                .border_1()
                                .border_color(bt.warning.opacity(0.38))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.warning_muted)
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_active_read_only(cx);
                                }))
                                .child("Unlock Read/Write"),
                        )
                    })
                    .into_any_element(),
            )
        });

        let results_body: AnyElement = match self.results_mode {
            ResultsViewMode::Grid => {
                let entity_sort = cx.entity().downgrade();
                let entity_sel = cx.entity().downgrade();
                let entity_page = cx.entity().downgrade();

                render_data_grid(
                    DataGridProps {
                        id_prefix: SharedString::from(format!("db-grid-{pane_key}")),
                        grid: &self.grid,
                        selected_row: self.selected_row,
                        page_offset: self.page_offset,
                        page_size: DEFAULT_DATA_GRID_PAGE_SIZE,
                        bt,
                    },
                    move |col_idx, _, cx| {
                        let _ = entity_sort.update(cx, |view, cx| {
                            view.grid.toggle_sort(col_idx);
                            view.page_offset = 0;
                            cx.notify();
                        });
                    },
                    move |row_idx, _, cx| {
                        let _ = entity_sel.update(cx, |view, cx| {
                            view.selected_row = Some(row_idx);
                            view.inspector_open = true;
                            cx.notify();
                        });
                    },
                    move |next_offset, _, cx| {
                        let _ = entity_page.update(cx, |view, cx| {
                            view.page_offset = next_offset;
                            cx.notify();
                        });
                    },
                )
            }
            ResultsViewMode::Chart => {
                let entity_kind = cx.entity().downgrade();
                let entity_x = cx.entity().downgrade();
                let entity_y = cx.entity().downgrade();

                render_grid_chart_view(
                    SharedString::from(format!("db-chart-{pane_key}")),
                    &self.grid,
                    self.chart_kind,
                    self.chart_x_col,
                    self.chart_y_col,
                    bt,
                    move |kind, _, cx| {
                        let _ = entity_kind.update(cx, |view, cx| {
                            view.chart_kind = kind;
                            cx.notify();
                        });
                    },
                    move |x_col, _, cx| {
                        let _ = entity_x.update(cx, |view, cx| {
                            view.chart_x_col = x_col;
                            cx.notify();
                        });
                    },
                    move |y_col, _, cx| {
                        let _ = entity_y.update(cx, |view, cx| {
                            view.chart_y_col = y_col;
                            cx.notify();
                        });
                    },
                )
            }
            ResultsViewMode::Json => {
                let json_text = if self.grid.rows.is_empty() {
                    "[]".to_string()
                } else {
                    self.grid.export_json()
                };
                let json_content = div()
                    .id(("db-json-body", pane_key))
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .font_family(font_mono)
                            .text_size(px(11.5))
                            .line_height(px(17.5))
                            .text_color(bt.text.opacity(0.9))
                            .child(json_text),
                    );

                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .bg(bt.bg)
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("db-json-vp-{pane_key}")),
                            json_content,
                            Axis::Vertical,
                        )
                        .fill(),
                    )
                    .into_any_element()
            }
        };

        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .child(telemetry_bar)
            .when_some(error_banner, |el, banner| el.child(banner))
            .child(results_body)
            .into_any_element()
    }

    fn render_row_inspector(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        let selected_row_data = self
            .selected_row
            .and_then(|idx| self.grid.rows.get(idx).map(|row| (idx, row)));

        let header_title = match selected_row_data {
            Some((idx, _)) => format!("Row #{} Inspector", idx + 1),
            None => "Row Inspector".to_string(),
        };

        let header = div()
            .w_full()
            .h(px(34.0))
            .flex_none()
            .px(px(10.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(bt.text)
                    .child(header_title),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .when(selected_row_data.is_some(), |el| {
                        el.child(
                            div()
                                .id(("db-insp-copy-row", pane_key))
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(bt.border_faint)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.copy_selected_row_json(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Copy)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .child("JSON"),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(("db-insp-close", pane_key))
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector_open = false;
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            );

        let mut fields_col = div()
            .id(("db-insp-fields", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        if let Some((_, row)) = selected_row_data {
            for (col_idx, col_name) in self.grid.columns.iter().enumerate() {
                let raw_val = row.get(col_idx).map(String::as_str).unwrap_or("");
                let pretty_json = try_pretty_format_json(raw_val);
                let is_json = pretty_json.is_some();
                let copy_val = pretty_json.clone().unwrap_or_else(|| raw_val.to_string());
                let col_label_copy = col_name.clone();

                let value_body: AnyElement = if raw_val.is_empty() {
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .self_start()
                        .bg(bt.ink(0.055))
                        .font_family(font_mono.clone())
                        .text_size(px(10.5))
                        .italic()
                        .text_color(bt.text_faint)
                        .child("NULL")
                        .into_any_element()
                } else if let Some(pretty) = pretty_json {
                    div()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(bt.bg)
                        .border_1()
                        .border_color(bt.border_faint)
                        .font_family(font_mono.clone())
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(bt.text.opacity(0.92))
                        .child(pretty)
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .font_family(font_mono.clone())
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(bt.text.opacity(0.92))
                        .child(raw_val.to_string())
                        .into_any_element()
                };

                fields_col = fields_col.child(
                    div()
                        .w_full()
                        .p(px(8.0))
                        .rounded(px(8.0))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family(font_mono.clone())
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text_muted)
                                                .child(col_name.clone()),
                                        )
                                        .when(is_json, |el| {
                                            el.child(
                                                div()
                                                    .flex_none()
                                                    .px(px(4.0))
                                                    .py(px(0.5))
                                                    .rounded(px(3.0))
                                                    .bg(bt.accent.opacity(0.15))
                                                    .text_size(px(9.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(bt.accent)
                                                    .child("JSON"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "db-insp-copy-{pane_key}-{col_idx}"
                                        )))
                                        .size(px(20.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .tooltip(|w, cx| Tooltip::text("Copy cell value", w, cx))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_val.clone(),
                                            ));
                                            this.show_toast(
                                                format!("Copied {col_label_copy}"),
                                                false,
                                                cx,
                                            );
                                        }))
                                        .child(
                                            bicons::icon(glyph::Copy)
                                                .size(px(10.5))
                                                .text_color(bt.text_faint),
                                        ),
                                ),
                        )
                        .child(value_body),
                );
            }
        } else {
            fields_col = fields_col.child(
                div()
                    .w_full()
                    .py(px(28.0))
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(bt.text_faint)
                    .child("Click any row in the Grid to inspect its columns and nested JSON."),
            );
        }

        div()
            .w(px(INSPECTOR_WIDTH))
            .max_w(relative(0.3))
            .overflow_hidden()
            .h_full()
            .flex_shrink_0()
            .bg(bt.surface)
            .border_l_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .min_h_0()
            .child(header)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("db-insp-vp-{pane_key}")),
                    fields_col,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    // ========================================================================
    // Rendering: New Connection Modal Overlay
    // ========================================================================

    fn render_new_connection_modal(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);
        let is_file = self.modal_engine.is_file_based();

        // Engine selector pills with live CLI availability badge
        let mut engine_pills = div()
            .w_full()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));

        for (idx, &engine) in DbEngine::ALL.iter().enumerate() {
            let selected = engine == self.modal_engine;
            let available = self.engine_cli_available.get(idx).copied().unwrap_or(false);
            engine_pills = engine_pills.child(
                div()
                    .id(SharedString::from(format!(
                        "db-modal-eng-{pane_key}-{}",
                        engine.short_code()
                    )))
                    .h(px(28.0))
                    .px(px(9.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(if selected {
                        bt.accent.opacity(0.45)
                    } else {
                        bt.border
                    })
                    .bg(if selected {
                        bt.accent.opacity(0.14)
                    } else {
                        bt.surface_raised
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_modal_engine(engine, cx);
                    }))
                    .child(status_dot(if available {
                        bt.success
                    } else {
                        bt.warning
                    }))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected { bt.accent } else { bt.text })
                            .child(engine.label()),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(if available {
                                bt.success_muted
                            } else {
                                bt.warning_muted
                            })
                            .child(if available { "Ready" } else { "CLI missing" }),
                    ),
            );
        }

        // Quick URL bar
        let url_bar = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(modal_field_label("Quick Paste Connection URL", bt))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(modal_input_frame(self.conn_url_input.clone(), bt))
                    .child(
                        div()
                            .id(("db-modal-parse-url", pane_key))
                            .h(px(32.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(bt.border)
                            .bg(bt.surface_raised)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_parsed_modal_url(cx);
                            }))
                            .child("Parse URL"),
                    ),
            );

        // Connection fields
        let mut form_body = div()
            .id(("db-modal-form-body", pane_key))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(url_bar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(modal_field_label("Engine", bt))
                    .child(engine_pills),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(modal_field_label("Connection Name", bt))
                    .child(modal_input_frame(self.conn_name_input.clone(), bt)),
            );

        if is_file {
            form_body = form_body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(modal_field_label("Database File Path", bt))
                    .child(modal_input_frame(self.conn_path_input.clone(), bt)),
            );
        } else {
            form_body = form_body
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(modal_field_label("Host", bt))
                                .child(modal_input_frame(self.conn_host_input.clone(), bt)),
                        )
                        .child(
                            div()
                                .w(px(108.0))
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(modal_field_label("Port", bt))
                                .child(modal_input_frame(self.conn_port_input.clone(), bt)),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(modal_field_label(
                            if self.modal_engine == DbEngine::Redis {
                                "DB Index (optional)"
                            } else {
                                "Database"
                            },
                            bt,
                        ))
                        .child(modal_input_frame(self.conn_db_input.clone(), bt)),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(modal_field_label("Username", bt))
                                .child(modal_input_frame(self.conn_user_input.clone(), bt)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(modal_field_label("Password", bt))
                                .child(modal_input_frame(self.conn_pass_input.clone(), bt)),
                        ),
                );
        }

        // Read-Only safety checkbox row
        form_body = form_body.child(
            div()
                .id(("db-modal-ro-toggle", pane_key))
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(if self.modal_read_only {
                    bt.success.opacity(0.32)
                } else {
                    bt.border_faint
                })
                .bg(if self.modal_read_only {
                    bt.success.opacity(0.08)
                } else {
                    bt.surface_card
                })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.modal_read_only = !this.modal_read_only;
                    cx.notify();
                }))
                .child(
                    div()
                        .size(px(16.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if self.modal_read_only {
                            bt.success
                        } else {
                            bt.border_strong
                        })
                        .bg(if self.modal_read_only {
                            bt.success
                        } else {
                            bt.bg
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(self.modal_read_only, |el| {
                            el.child(
                                bicons::icon(glyph::Check)
                                    .size(px(11.0))
                                    .text_color(bt.on_accent),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child("Read-Only Safety Mode (Recommended)"),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child("Blocks INSERT, UPDATE, DELETE, DROP, and mutating commands."),
                        ),
                ),
        );

        // Feedback banners (validation error or test connection result)
        if let Some(err) = self.modal_error.as_deref() {
            form_body = form_body.child(
                div()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(7.0))
                    .bg(bt.danger.opacity(0.11))
                    .border_1()
                    .border_color(bt.danger.opacity(0.3))
                    .text_size(px(11.5))
                    .text_color(bt.danger_muted)
                    .child(err.to_string()),
            );
        } else if let Some(status) = self.test_conn_status.as_ref() {
            let (ok, msg) = match status {
                Ok(m) => (true, m.as_str()),
                Err(e) => (false, e.as_str()),
            };
            form_body = form_body.child(
                div()
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(7.0))
                    .bg(if ok {
                        bt.success.opacity(0.11)
                    } else {
                        bt.danger.opacity(0.11)
                    })
                    .border_1()
                    .border_color(if ok {
                        bt.success.opacity(0.3)
                    } else {
                        bt.danger.opacity(0.3)
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        bicons::icon(if ok {
                            glyph::CircleCheck
                        } else {
                            glyph::TriangleAlert
                        })
                        .size(px(13.0))
                        .text_color(if ok { bt.success } else { bt.danger }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(if ok {
                                bt.success_muted
                            } else {
                                bt.danger_muted
                            })
                            .child(msg.to_string()),
                    ),
            );
        }

        let modal_header = div()
            .w_full()
            .h(px(46.0))
            .flex_none()
            .px(px(16.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        bicons::icon(glyph::Database)
                            .size(px(15.0))
                            .text_color(bt.accent),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("New Database Connection"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(bt.ink(0.06))
                            .font_family(font_mono)
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child("esc"),
                    )
                    .child(
                        div()
                            .id(("db-modal-close-x", pane_key))
                            .size(px(24.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_new_connection_modal(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            );

        let modal_footer = div()
            .w_full()
            .min_h(px(50.0))
            .flex_wrap()
            .gap(px(6.0))
            .py(px(8.0))
            .flex_none()
            .px(px(16.0))
            .border_t_1()
            .border_color(bt.border_faint)
            .bg(bt.surface)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id(("db-modal-test-btn", pane_key))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(bt.border)
                    .bg(bt.surface_raised)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.run_modal_test_connection(cx);
                    }))
                    .child(if self.is_testing_conn {
                        mini_gradient_spinner(
                            format!("db-test-spin-{pane_key}"),
                            2.0,
                            Painter::of(cx),
                            cx,
                        )
                        .into_any_element()
                    } else {
                        bicons::icon(glyph::Plug)
                            .size(px(12.5))
                            .text_color(bt.text_muted)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(bt.text)
                            .child(if self.is_testing_conn {
                                "Testing…"
                            } else {
                                "Test Connection"
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(("db-modal-cancel-btn", pane_key))
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_new_connection_modal(window, cx);
                            }))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id(("db-modal-save-btn", pane_key))
                            .h(px(30.0))
                            .px(px(14.0))
                            .rounded(px(7.0))
                            .bg(bt.accent_strong)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.on_accent)
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_modal_connection(window, cx);
                            }))
                            .child("Save & Connect"),
                    ),
            );

        let modal_card = div()
            .id(("db-modal-card", pane_key))
            .w(px(520.0))
            .max_w_full()
            .h(px(540.0))
            .max_h_full()
            .rounded(px(14.0))
            .bg(bt.surface_dialog)
            .border_1()
            .border_color(bt.border)
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(modal_header)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("db-modal-vp-{pane_key}")),
                    form_body,
                    Axis::Vertical,
                )
                .fill(),
            )
            .child(modal_footer);

        div()
            .id(("db-modal-scrim", pane_key))
            .occlude()
            .absolute()
            .inset_0()
            .bg(bt.scrim())
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_new_connection_modal(window, cx);
                }),
            )
            .child(modal_card)
            .into_any_element()
    }
}

// ============================================================================
// Render Impl
// ============================================================================

#[derive(Clone)]
struct SqlEditorDrag {
    pane_key: u64,
}

fn preferred_editor_height(saved: Option<f32>) -> f32 {
    saved
        .filter(|height| height.is_finite() && *height >= SQL_EDITOR_MIN_HEIGHT)
        .unwrap_or(SQL_EDITOR_HEIGHT)
}

fn bounded_editor_height(requested: f32, available_height: f32) -> f32 {
    let max_height = (available_height * SQL_EDITOR_MAX_FRACTION).max(0.0);
    requested.max(SQL_EDITOR_MIN_HEIGHT).min(max_height)
}

fn resized_editor_height(pointer_y: f32, available_height: f32) -> f32 {
    bounded_editor_height(pointer_y - SQL_SPLITTER_HEIGHT / 2.0, available_height)
}

fn stepped_editor_height(saved: Option<f32>, available: f32, delta: f32) -> Option<f32> {
    // Start at the visible split even when a larger preference is clipped.
    let current = bounded_editor_height(preferred_editor_height(saved), available);
    let next = bounded_editor_height(current + delta, available);
    (next != current).then_some(next)
}

impl Render for DbClientView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let pane_key = self.pane_id.0.as_u64_pair().0;

        let toolbar = self.render_toolbar(&bt, cx);
        let sidebar = if self.sidebar_open {
            Some(self.render_sidebar(&bt, cx))
        } else {
            None
        };
        let editor_panel = self.render_sql_editor_panel(&bt, cx);
        let results_panel = self.render_results_panel(&bt, cx);
        let inspector = if self.inspector_open {
            Some(self.render_row_inspector(&bt, cx))
        } else {
            None
        };

        let accent = bt.accent;
        let splitter = div()
            .id(("db-sql-splitter", pane_key))
            .w_full()
            .h(px(SQL_SPLITTER_HEIGHT))
            .max_h(relative(0.1))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(bt.surface)
            .cursor(CursorStyle::ResizeUpDown)
            .hover(move |s| s.bg(accent.opacity(0.25)))
            .tooltip(|w, cx| {
                Tooltip::text(
                    "Resize SQL editor: drag or Ctrl+Alt+↑/↓ · Reset: double-click or Ctrl+Alt+0",
                    w,
                    cx,
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        this.set_editor_height(None, cx);
                    }
                }),
            )
            .on_drag(SqlEditorDrag { pane_key }, |_, _, _, cx| cx.new(|_| Empty))
            .child(div().w(px(36.0)).h(px(2.0)).bg(bt.text_faint));

        let center_column = div()
            .id(("db-sql-column", pane_key))
            .overflow_hidden()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .on_drag_move::<SqlEditorDrag>(cx.listener(
                move |this, event: &DragMoveEvent<SqlEditorDrag>, _, cx| {
                    if event.drag(cx).pane_key != pane_key {
                        return;
                    }
                    let zoom = crate::theme::app_zoom().max(0.1);
                    let height = resized_editor_height(
                        f32::from(event.event.position.y - event.bounds.origin.y) / zoom,
                        f32::from(event.bounds.size.height) / zoom,
                    );
                    let preferred = preferred_editor_height(this.store.sql_editor_height);
                    if height >= SQL_EDITOR_MIN_HEIGHT && (height - preferred).abs() > 0.5 {
                        this.set_editor_height(Some(height), cx);
                    }
                },
            ))
            .child(editor_panel)
            .child(splitter)
            .child(results_panel);

        let available_height = Rc::new(Cell::new(0.0));
        let measured_height = available_height.clone();
        let workspace_row = div()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(child) = bounds.first() {
                    let zoom = crate::theme::app_zoom().max(0.1);
                    measured_height.set(f32::from(child.size.height) / zoom);
                }
            })
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .when_some(sidebar, |el, s| el.child(s))
            .child(center_column)
            .when_some(inspector, |el, insp| el.child(insp));

        let toast_overlay = self.toast.as_ref().map(|toast| {
            let (bg, border, fg) = if toast.is_error {
                (bt.surface_overlay, bt.danger.opacity(0.45), bt.danger_muted)
            } else {
                (bt.surface_overlay, bt.border_strong, bt.text)
            };
            div()
                .absolute()
                .bottom(px(14.0))
                .right(px(14.0))
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .shadow_md()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(status_dot(if toast.is_error {
                    bt.danger
                } else {
                    bt.success
                }))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(toast.message.clone()),
                )
        });

        div()
            .id(("db-client-root", pane_key))
            .relative()
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let ks = &event.keystroke;
                let mods = &ks.modifiers;
                if !mods.control
                    || !mods.alt
                    || mods.platform
                    || mods.shift
                    || this.new_conn_modal_open
                    || this.connection_popup.is_open()
                {
                    return;
                }
                match ks.key.as_str() {
                    "up" | "down" => {
                        let delta = if ks.key == "up" { -24.0 } else { 24.0 };
                        if let Some(height) = stepped_editor_height(
                            this.store.sql_editor_height,
                            available_height.get(),
                            delta,
                        ) {
                            this.set_editor_height(Some(height), cx);
                        }
                    }
                    "0" => this.set_editor_height(None, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .w_full()
            .h_full()
            .bg(bt.bg)
            .font_family(font_sans)
            .text_color(bt.text)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(toolbar)
            .child(workspace_row)
            .when_some(toast_overlay, |el, toast| el.child(toast))
            .when(self.new_conn_modal_open, |el| {
                el.child(self.render_new_connection_modal(&bt, cx))
            })
    }
}

// ============================================================================
// Pure UI & Domain Helper Functions (Unit Tested)
// ============================================================================

fn render_engine_badge(engine: DbEngine, bt: &BezelTheme) -> AnyElement {
    let tint: Hsla = match engine {
        DbEngine::Sqlite => bt.success,
        DbEngine::Postgres => bt.accent,
        DbEngine::Mysql => bt.warning,
        DbEngine::DuckDb => bt.warning,
        DbEngine::Redis => bt.danger,
    };
    div()
        .flex_none()
        .px(px(5.0))
        .py(px(1.5))
        .rounded(px(4.0))
        .bg(tint.opacity(0.15))
        .border_1()
        .border_color(tint.opacity(0.32))
        .font_family(ui_font_mono(bt))
        .text_size(px(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .child(engine.short_code())
        .into_any_element()
}

fn modal_field_label(label: &'static str, bt: &BezelTheme) -> AnyElement {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(bt.text_muted)
        .child(label)
        .into_any_element()
}

fn modal_input_frame(input: Entity<TextInput>, bt: &BezelTheme) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(bt.input_bg)
        .border_1()
        .border_color(bt.border)
        .flex()
        .items_center()
        .child(input)
        .into_any_element()
}

fn default_engine_color_tag(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Sqlite => "emerald",
        DbEngine::Postgres => "sky",
        DbEngine::Mysql => "lavender",
        DbEngine::DuckDb => "amber",
        DbEngine::Redis => "rose",
    }
}

fn connection_subtitle(conn: &DbConnection) -> String {
    if conn.engine.is_file_based() {
        let p = Path::new(&conn.file_path);
        p.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| conn.file_path.clone())
    } else {
        let host = if conn.host.trim().is_empty() {
            "127.0.0.1"
        } else {
            conn.host.trim()
        };
        let port = if conn.port == 0 {
            conn.engine.default_port()
        } else {
            conn.port
        };
        if conn.database.trim().is_empty() {
            format!("{host}:{port}")
        } else {
            format!("{host}:{port}/{}", conn.database.trim())
        }
    }
}

fn ensure_file_connection_in_store(store: &mut DbWorkspaceStore, path: &Path) -> bool {
    let path_str = path.to_string_lossy().to_string();
    if let Some(existing) = store.connections.iter().find(|c| c.file_path == path_str) {
        let id = existing.id.clone();
        if store.active_connection_id.as_deref() != Some(id.as_str()) {
            store.active_connection_id = Some(id);
            return true;
        }
        return false;
    }

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Database")
        .to_string();
    let is_duck = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("duckdb"));
    let conn = if is_duck {
        DbConnection::duckdb(name, path)
    } else {
        DbConnection::sqlite(name, path)
    };
    let id = conn.id.clone();
    store.connections.insert(0, conn);
    store.active_connection_id = Some(id);
    store.sanitize();
    true
}

fn build_table_preview_query(engine: DbEngine, table: &DbTableInfo) -> String {
    match engine {
        DbEngine::Redis => "INFO keyspace".to_string(),
        DbEngine::Mysql => {
            let escaped = table.name.replace('`', "``");
            format!("SELECT * FROM `{escaped}` LIMIT 200;")
        }
        DbEngine::Postgres | DbEngine::DuckDb => {
            let escaped_name = table.name.replace('"', "\"\"");
            if !table.schema.is_empty()
                && table.schema != "public"
                && table.schema != "main"
            {
                let escaped_schema = table.schema.replace('"', "\"\"");
                format!("SELECT * FROM \"{escaped_schema}\".\"{escaped_name}\" LIMIT 200;")
            } else {
                format!("SELECT * FROM \"{escaped_name}\" LIMIT 200;")
            }
        }
        DbEngine::Sqlite => {
            let escaped = table.name.replace('"', "\"\"");
            format!("SELECT * FROM \"{escaped}\" LIMIT 200;")
        }
    }
}

fn try_pretty_format_json(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    match val {
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
            serde_json::to_string_pretty(&val).ok()
        }
        _ => None,
    }
}

fn format_row_as_pretty_json(columns: &[String], row: &[String]) -> String {
    let mut map = serde_json::Map::new();
    for (idx, col) in columns.iter().enumerate() {
        let raw = row.get(idx).map(String::as_str).unwrap_or("");
        let value = if raw.is_empty() {
            serde_json::Value::Null
        } else if (raw.trim_start().starts_with('{') || raw.trim_start().starts_with('['))
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw)
        {
            parsed
        } else {
            serde_json::Value::String(raw.to_string())
        };
        map.insert(col.clone(), value);
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map)).unwrap_or_else(|_| "{}".to_string())
}

fn derive_saved_query_name(sql: &str) -> String {
    let compact = truncate_single_line(sql, 36);
    if compact.is_empty() {
        "Saved Query".to_string()
    } else {
        compact
    }
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    let mut count = 0usize;
    let mut truncated = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    let trimmed = out.trim_end().to_string();
    if truncated {
        format!("{trimmed}…")
    } else {
        trimmed
    }
}

fn cap_snapshot_for_persistence(res: &DbQueryResult, max_rows: usize) -> DbQueryResult {
    if res.rows.len() <= max_rows {
        return res.clone();
    }
    let mut capped = res.clone();
    capped.rows.truncate(max_rows);
    capped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_editor_resize_tracks_splitter_and_preserves_results_space() {
        assert_eq!(resized_editor_height(204.0, 500.0), 200.0);
        assert_eq!(resized_editor_height(-10.0, 500.0), SQL_EDITOR_MIN_HEIGHT);
        assert_eq!(resized_editor_height(900.0, 500.0), 350.0);
        assert_eq!(resized_editor_height(120.0, 100.0), 70.0);
    }

    #[test]
    fn keyboard_resize_starts_at_visible_height_and_obeys_pane_limits() {
        assert_eq!(stepped_editor_height(None, 500.0, 24.0), Some(212.0));
        assert_eq!(stepped_editor_height(Some(600.0), 500.0, -24.0), Some(326.0));
        assert_eq!(stepped_editor_height(Some(340.0), 500.0, 24.0), Some(350.0));
        assert_eq!(stepped_editor_height(Some(100.0), 500.0, -24.0), Some(96.0));
        assert_eq!(stepped_editor_height(Some(600.0), 500.0, 24.0), None);
        assert_eq!(stepped_editor_height(None, 0.0, 24.0), None);
    }

    #[test]
    fn editor_height_defaults_for_legacy_or_invalid_preferences() {
        assert_eq!(preferred_editor_height(None), SQL_EDITOR_HEIGHT);
        assert_eq!(preferred_editor_height(Some(-1.0)), SQL_EDITOR_HEIGHT);
        assert_eq!(preferred_editor_height(Some(f32::NAN)), SQL_EDITOR_HEIGHT);
        assert_eq!(preferred_editor_height(Some(227.5)), 227.5);
    }

    #[test]
    fn build_table_preview_query_quotes_identifiers_per_engine() {
        let tbl = DbTableInfo {
            schema: "main".into(),
            name: "user\"events".into(),
            kind: "table".into(),
            row_count: Some(12),
            columns: Vec::new(),
        };
        assert_eq!(
            build_table_preview_query(DbEngine::Sqlite, &tbl),
            "SELECT * FROM \"user\"\"events\" LIMIT 200;"
        );

        let pg_tbl = DbTableInfo {
            schema: "analytics".into(),
            name: "daily_metrics".into(),
            kind: "table".into(),
            row_count: None,
            columns: Vec::new(),
        };
        assert_eq!(
            build_table_preview_query(DbEngine::Postgres, &pg_tbl),
            "SELECT * FROM \"analytics\".\"daily_metrics\" LIMIT 200;"
        );

        let mysql_tbl = DbTableInfo {
            schema: "shop".into(),
            name: "orders".into(),
            kind: "table".into(),
            row_count: None,
            columns: Vec::new(),
        };
        assert_eq!(
            build_table_preview_query(DbEngine::Mysql, &mysql_tbl),
            "SELECT * FROM `orders` LIMIT 200;"
        );

        assert_eq!(
            build_table_preview_query(DbEngine::Redis, &tbl),
            "INFO keyspace"
        );
    }

    #[test]
    fn pretty_json_inspector_helper_detects_nested_json_only() {
        assert!(try_pretty_format_json("hello world").is_none());
        assert!(try_pretty_format_json("12345").is_none());
        let pretty = try_pretty_format_json(r#"{"team":"runtime","gpu":true}"#)
            .expect("should pretty format object");
        assert!(pretty.contains("\n  \"team\": \"runtime\""));

        let row_json = format_row_as_pretty_json(
            &["id".into(), "metadata".into(), "notes".into()],
            &["1".into(), r#"{"a":1}"#.into(), "".into()],
        );
        assert!(row_json.contains("\"notes\": null"));
        assert!(row_json.contains("\"a\": 1"));
    }

    #[test]
    fn ensure_file_connection_deduplicates_and_activates_sqlite_or_duckdb() {
        let mut store = DbWorkspaceStore::default();
        let sqlite_path = PathBuf::from("/tmp/sample.sqlite");
        assert!(ensure_file_connection_in_store(&mut store, &sqlite_path));
        assert_eq!(store.connections.len(), 1);
        assert_eq!(store.connections[0].engine, DbEngine::Sqlite);
        assert!(store.connections[0].read_only);

        // Opening the same file again does not duplicate
        assert!(!ensure_file_connection_in_store(&mut store, &sqlite_path));
        assert_eq!(store.connections.len(), 1);

        // Opening a DuckDB file creates a DuckDB connection and activates it
        let duck_path = PathBuf::from("/tmp/warehouse.duckdb");
        assert!(ensure_file_connection_in_store(&mut store, &duck_path));
        assert_eq!(store.connections.len(), 2);
        assert_eq!(
            store.active_connection().map(|c| c.engine),
            Some(DbEngine::DuckDb)
        );
    }

    #[test]
    fn truncate_and_cap_snapshot_helpers_behave_deterministically() {
        assert_eq!(
            truncate_single_line("SELECT *\n  FROM   users\nWHERE id = 1", 20),
            "SELECT * FROM users…"
        );

        let big = DbQueryResult {
            columns: vec!["id".into()],
            rows: (0..600).map(|i| vec![i.to_string()]).collect(),
            row_count: 600,
            elapsed_ms: 5,
            affected_rows: None,
            statement: "SELECT id FROM t;".into(),
            truncated: false,
            error: None,
        };
        let capped = cap_snapshot_for_persistence(&big, 500);
        assert_eq!(capped.rows.len(), 500);
        assert_eq!(capped.row_count, 600);
    }
}
