use crate::actions::{CopySelection, PasteClipboard, TerminalBackTab, TerminalTab};
use crate::terminal_element::{
    PaneMetrics, TerminalElement, TerminalOverlayProps, TerminalPrepaintCache,
};
use crate::theme::{AppThemeState, popover_shadows, px};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, ElementId, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    UTF16Selection, Window, div,
};
use parking_lot::Mutex;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use term_core::{
    AgentInterfaceMode, AgentKind, BellBehavior, KeyInput, KeyModifiers, MouseAction,
    MouseButton as CoreMouseButton, OscUrgency, PaneId, SearchMatch, SearchOptions, TabId,
    TerminalEngine, TerminalLinkTarget, TerminalNotification, TerminalSpawnConfig, encode_key,
    encode_mouse, encode_paste, extract_terminal_link_span_at_col, parse_agent_shell_invocation,
    pixel_to_grid_point, should_report_mouse,
};

#[derive(Debug, Clone)]
pub enum TerminalPaneEvent {
    Focused(PaneId),
    CwdChanged { pane_id: PaneId, cwd: PathBuf },
    TitleChanged { pane_id: PaneId, title: Option<String> },
    Bell { pane_id: PaneId },
    Notification {
        pane_id: PaneId,
        title: Option<String>,
        body: String,
        urgency: OscUrgency,
    },
    Progress {
        pane_id: PaneId,
        state: u8,
        percent: Option<u8>,
    },
    OpenUrl(String),
    OpenFileAtLine {
        path: PathBuf,
        line: usize,
    },
    LaunchAgentVisual {
        pane_id: PaneId,
        agent: AgentKind,
        initial_prompt: Option<String>,
        resume_session_id: Option<String>,
        continue_latest: bool,
    },
    Exited { pane_id: PaneId, exit_code: Option<i32> },
    ContextMenu { pane_id: PaneId, position: Point<Pixels> },
}

#[derive(Debug, Clone)]
struct HoveredLink {
    row: usize,
    cols: Range<usize>,
    target: TerminalLinkTarget,
}

fn paste_preview(text: &str) -> String {
    let mut remaining = 150usize;
    let mut preview = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let start = preview.len();
        match ch {
            '\r' | '\n' => {
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                preview.push_str(" ↵ ");
            }
            '\'' | '"' | '\\' => preview.push(ch),
            _ => preview.extend(ch.escape_debug()),
        }
        let added = preview[start..].chars().count();
        if added > remaining {
            preview.truncate(start);
            preview.push_str("…");
            break;
        }
        remaining -= added;
    }
    preview
}

pub struct TerminalPaneView {
    pub pane_id: PaneId,
    pub engine: Arc<TerminalEngine>,
    metrics: Arc<Mutex<PaneMetrics>>,
    prepaint_cache: Arc<Mutex<TerminalPrepaintCache>>,
    pub focus_handle: FocusHandle,
    is_tab_visible: bool,
    window_active: bool,
    marked_text: Option<String>,
    command_buf: String,
    selecting: bool,
    dragging_scrollbar: bool,
    scrollbar_hovered: bool,
    hovered_link: Option<HoveredLink>,
    pending_paste: Option<String>,
    cursor_blink_on: bool,
    is_focused: bool,
    bell_flash: bool,
    find_open: bool,
    find_query: String,
    find_case_sensitive: bool,
    find_regex: bool,
    find_error: Option<String>,
    search_matches: Arc<Vec<SearchMatch>>,
    search_rev: u64,
    active_match_idx: usize,
    _wakeup_task: Task<()>,
    _blink_task: Option<Task<()>>,
    _bell_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TerminalPaneEvent> for TerminalPaneView {}

impl Focusable for TerminalPaneView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TerminalPaneView {
    pub fn new(
        pane_id: PaneId,
        tab_id: TabId,
        notify_sock: Option<PathBuf>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let settings = cx.global::<AppThemeState>().settings.clone();
        let mut spawn_cfg = TerminalSpawnConfig::from_settings(cwd, &settings);
        spawn_cfg.pane_id = Some(pane_id);
        spawn_cfg.tab_id = Some(tab_id);
        spawn_cfg.notify_sock = notify_sock;

        let (tx, rx) = smol::channel::bounded::<()>(1);
        let wakeup_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.try_send(());
        });

        let engine = match TerminalEngine::spawn(spawn_cfg, wakeup_cb) {
            Ok(e) => Arc::new(e),
            Err(err) => {
                tracing::error!("Failed to spawn PTY: {err}");
                let fallback = Arc::new(TerminalEngine::new_headless(100, 30, 2000));
                fallback.advance_bytes(format!("Failed to start shell: {err}\r\n").as_bytes());
                fallback
            }
        };

        let engine_for_task = Arc::clone(&engine);
        let wakeup_task = cx.spawn_in(window, async move |this, cx| {
            while rx.recv().await.is_ok() {
                let notes = engine_for_task.drain_notifications();
                let mut tab_visible = true;
                let mut full_rate = true;
                let res = this.update_in(cx, |view, _window, cx| {
                    tab_visible = view.is_tab_visible;
                    full_rate = view.is_tab_visible && view.window_active;
                    for note in notes {
                        match note {
                            TerminalNotification::Title(title) => {
                                cx.emit(TerminalPaneEvent::TitleChanged {
                                    pane_id,
                                    title: Some(title),
                                });
                            }
                            TerminalNotification::ResetTitle => {
                                cx.emit(TerminalPaneEvent::TitleChanged {
                                    pane_id,
                                    title: None,
                                });
                            }
                            TerminalNotification::CwdChanged(cwd) => {
                                cx.emit(TerminalPaneEvent::CwdChanged { pane_id, cwd });
                            }
                            TerminalNotification::ClipboardStore(text) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                            TerminalNotification::Bell => {
                                if cx.global::<AppThemeState>().settings.bell_behavior
                                    == BellBehavior::VisualFlash
                                {
                                    view.trigger_bell_flash(cx);
                                }
                                cx.emit(TerminalPaneEvent::Bell { pane_id });
                            }
                            TerminalNotification::Notification {
                                title,
                                body,
                                urgency,
                            } => {
                                cx.emit(TerminalPaneEvent::Notification {
                                    pane_id,
                                    title,
                                    body,
                                    urgency,
                                });
                            }
                            TerminalNotification::Progress { state, percent } => {
                                cx.emit(TerminalPaneEvent::Progress {
                                    pane_id,
                                    state,
                                    percent,
                                });
                            }
                            TerminalNotification::Exited(exit_code) => {
                                cx.emit(TerminalPaneEvent::Exited { pane_id, exit_code });
                            }
                            TerminalNotification::OutputActivity => {}
                        }
                    }
                    // Keep visible unfocused windows updating at the throttled 4Hz cadence
                    // (side-by-side / second-monitor logs), while skipping hidden tabs entirely.
                    if tab_visible {
                        if view.find_open && !view.find_query.is_empty() {
                            view.run_search();
                        }
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
                let coalesce_ms = if full_rate { 8 } else { 250 };
                cx.background_executor()
                    .timer(Duration::from_millis(coalesce_ms))
                    .await;
            }
        });

        let focus_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            this.is_focused = true;
            this.cursor_blink_on = true;
            let blink = cx.global::<AppThemeState>().settings.cursor_blink;
            this.sync_cursor_blink_task(blink, cx);
            cx.emit(TerminalPaneEvent::Focused(this.pane_id));
            cx.notify();
        });
        let blur_sub = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            this.is_focused = false;
            this.cursor_blink_on = true;
            this._blink_task = None;
            cx.notify();
        });
        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            let s = cx.global::<AppThemeState>().settings.clone();
            this.engine.update_runtime_options(
                s.cursor_shape,
                s.cursor_blink,
                s.scrollback_lines,
                &s.semantic_escape_chars,
            );
            this.sync_cursor_blink_task(s.cursor_blink, cx);
            cx.notify();
        });

        let initially_focused = focus_handle.is_focused(window);
        let mut view = Self {
            pane_id,
            engine,
            metrics: Arc::new(Mutex::new(PaneMetrics::default())),
            prepaint_cache: Arc::new(Mutex::new(TerminalPrepaintCache::default())),
            focus_handle,
            is_tab_visible: true,
            window_active: true,
            marked_text: None,
            command_buf: String::new(),
            selecting: false,
            dragging_scrollbar: false,
            scrollbar_hovered: false,
            hovered_link: None,
            pending_paste: None,
            cursor_blink_on: true,
            is_focused: initially_focused,
            bell_flash: false,
            find_open: false,
            find_query: String::new(),
            find_case_sensitive: false,
            find_regex: false,
            find_error: None,
            search_matches: Arc::new(Vec::new()),
            search_rev: 0,
            active_match_idx: 0,
            _wakeup_task: wakeup_task,
            _blink_task: None,
            _bell_task: None,
            _subscriptions: vec![focus_sub, blur_sub, theme_sub],
        };
        view.sync_cursor_blink_task(settings.cursor_blink, cx);
        view
    }

    pub fn set_tab_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.is_tab_visible == visible {
            return;
        }
        self.is_tab_visible = visible;
        let blink = cx.global::<AppThemeState>().settings.cursor_blink;
        self.sync_cursor_blink_task(blink, cx);
        if visible {
            if self.find_open && !self.find_query.is_empty() {
                self.run_search();
            }
            cx.notify();
        }
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.window_active == active {
            return;
        }
        self.window_active = active;
        let blink = cx.global::<AppThemeState>().settings.cursor_blink;
        self.sync_cursor_blink_task(blink, cx);
        if active && self.is_tab_visible {
            if self.find_open && !self.find_query.is_empty() {
                self.run_search();
            }
            cx.notify();
        }
    }

    fn sync_cursor_blink_task(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !enabled || !self.is_focused || !self.is_tab_visible || !self.window_active {
            self._blink_task = None;
            self.cursor_blink_on = true;
            return;
        }
        if self._blink_task.is_some() {
            return;
        }
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let ok = this.update(cx, |v, cx| {
                    v.cursor_blink_on = !v.cursor_blink_on;
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        }));
    }

    fn reset_blink_solid(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_on = true;
        if cx.global::<AppThemeState>().settings.cursor_blink {
            self._blink_task = None;
            self.sync_cursor_blink_task(true, cx);
        }
    }

    pub fn trigger_bell_flash(&mut self, cx: &mut Context<Self>) {
        self.bell_flash = true;
        cx.notify();
        self._bell_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(140))
                .await;
            let _ = this.update(cx, |v, cx| {
                v.bell_flash = false;
                cx.notify();
            });
        }));
    }

    fn run_search(&mut self) {
        let opts = SearchOptions {
            case_sensitive: self.find_case_sensitive,
            regex: self.find_regex,
        };
        match self.engine.search_with_options(&self.find_query, opts) {
            Ok(hits) => {
                self.search_matches = Arc::new(hits);
                self.find_error = None;
                if self.active_match_idx >= self.search_matches.len() {
                    self.active_match_idx = 0;
                }
            }
            Err(err) => {
                self.search_matches = Arc::new(Vec::new());
                self.active_match_idx = 0;
                self.find_error = Some(err);
            }
        }
        self.search_rev = self.search_rev.wrapping_add(1);
    }

    pub fn toggle_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = !self.find_open;
        if !self.find_open {
            self.find_query.clear();
            self.find_error = None;
            self.search_matches = Arc::new(Vec::new());
            self.active_match_idx = 0;
            self.search_rev = self.search_rev.wrapping_add(1);
        }
        cx.notify();
    }

    pub fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        let len = self.search_matches.len() as isize;
        self.active_match_idx = (self.active_match_idx as isize + delta).rem_euclid(len) as usize;
        self.search_rev = self.search_rev.wrapping_add(1);
        let line = self.search_matches[self.active_match_idx].line;
        self.engine.scroll_to_line(line);
        cx.notify();
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let trim = cx.global::<AppThemeState>().settings.trim_trailing_whitespace;
        if let Some(text) = self.engine.extract_selection_trimmed(trim)
            && !text.is_empty()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn execute_paste(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.engine.is_alt_screen() || text.contains(['\r', '\n']) {
            self.command_buf.clear();
        } else if self.command_buf.len() + text.len() <= 512 {
            self.command_buf.push_str(text);
        }
        let bytes = encode_paste(text, self.engine.mode());
        self.engine.write_bytes(&bytes);
        self.reset_blink_solid(cx);
        if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
            self.engine.scroll_to_bottom();
        }
    }

    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            let confirm = cx.global::<AppThemeState>().settings.confirm_multiline_paste;
            let bracketed = self.engine.mode().contains(TermMode::BRACKETED_PASTE);
            if confirm && !bracketed && text.contains(['\r', '\n']) {
                self.pending_paste = Some(text);
                cx.notify();
                return;
            }
            self.execute_paste(&text, cx);
        }
    }

    fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.execute_paste(&text, cx);
            cx.notify();
        }
    }

    fn cancel_pending_paste(&mut self, cx: &mut Context<Self>) {
        if self.pending_paste.take().is_some() {
            cx.notify();
        }
    }

    fn grid_point_from_window(
        &self,
        pos: Point<Pixels>,
    ) -> (alacritty_terminal::index::Point, alacritty_terminal::index::Side) {
        let m = *self.metrics.lock();
        pixel_to_grid_point(
            f32::from(pos.x - m.content_origin.x),
            f32::from(pos.y - m.content_origin.y),
            f32::from(m.cell_width),
            f32::from(m.line_height),
            m.rows,
            m.cols,
            self.engine.display_offset(),
        )
    }

    fn viewport_row_col_from_window(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let m = *self.metrics.lock();
        let x = f32::from(pos.x - m.content_origin.x);
        let y = f32::from(pos.y - m.content_origin.y);
        let cw = f32::from(m.cell_width);
        let lh = f32::from(m.line_height);
        if x < 0.0 || y < 0.0 || cw <= 0.0 || lh <= 0.0 {
            return None;
        }
        let col = (x / cw).floor() as usize;
        let row = (y / lh).floor() as usize;
        (row < m.rows && col < m.cols).then_some((row, col))
    }

    fn is_in_scrollbar_zone(&self, pos: Point<Pixels>) -> bool {
        let m = *self.metrics.lock();
        if m.history_size == 0 || f32::from(m.pane_size.width) <= 24.0 {
            return false;
        }
        let right = f32::from(m.pane_origin.x + m.pane_size.width);
        let x = f32::from(pos.x);
        x >= right - 14.0 && x <= right
    }

    fn scroll_from_scrollbar_y(&self, y: Pixels) {
        let m = *self.metrics.lock();
        if m.history_size == 0 {
            return;
        }
        let top = f32::from(m.pane_origin.y) + 6.0;
        let track_h = (f32::from(m.pane_size.height) - 12.0).max(24.0);
        let frac = ((f32::from(y) - top) / track_h).clamp(0.0, 1.0);
        let target_offset = ((1.0 - frac) * m.history_size as f32).round() as usize;
        self.engine.scroll_to_offset(target_offset);
    }

    fn resolve_link_at(&self, pos: Point<Pixels>) -> Option<HoveredLink> {
        let (row, col) = self.viewport_row_col_from_window(pos)?;
        let line = self.engine.line_text_at_viewport_row(row)?;
        let (cols, target) = extract_terminal_link_span_at_col(&line, col)?;
        Some(HoveredLink { row, cols, target })
    }

    pub(crate) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;

        if self.pending_paste.is_some() {
            if ks.key == "escape" {
                self.cancel_pending_paste(cx);
                cx.stop_propagation();
                return;
            }
            if ks.key == "enter" {
                self.confirm_pending_paste(cx);
                cx.stop_propagation();
                return;
            }
        }

        if self.find_open {
            if ks.key == "escape" {
                self.toggle_find(cx);
                cx.stop_propagation();
                return;
            }
            if ks.key == "enter" {
                self.step_find(if ks.modifiers.shift { -1 } else { 1 }, cx);
                cx.stop_propagation();
                return;
            }
            if ks.key == "backspace" {
                self.find_query.pop();
                self.run_search();
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.platform && !ks.modifiers.control
                && let Some(ch) = ks.key_char.as_deref()
            {
                self.find_query.push_str(ch);
                self.run_search();
                if let Some(first) = self.search_matches.first() {
                    self.engine.scroll_to_line(first.line);
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        if ks.modifiers.platform {
            return;
        }

        if self.engine.is_alt_screen() {
            self.command_buf.clear();
        } else {
            let no_mods =
                !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.shift;
            match ks.key.as_str() {
                "enter" if no_mods => {
                    let typed = std::mem::take(&mut self.command_buf);
                    if cx.global::<AppThemeState>().settings.agent_interface_mode
                        == AgentInterfaceMode::AcpFrontend
                        && let Some(launch) = parse_agent_shell_invocation(&typed)
                    {
                        // Clear the typed CLI command line without spawning the raw CLI TUI.
                        self.engine.write_bytes(b"\x15");
                        cx.emit(TerminalPaneEvent::LaunchAgentVisual {
                            pane_id: self.pane_id,
                            agent: launch.agent,
                            initial_prompt: launch.initial_prompt,
                            resume_session_id: launch.resume_session_id,
                            continue_latest: launch.continue_latest,
                        });
                        cx.stop_propagation();
                        return;
                    }
                }
                "backspace" if !ks.modifiers.control && !ks.modifiers.alt => {
                    self.command_buf.pop();
                }
                "up" | "down" | "tab" | "escape" => {
                    self.command_buf.clear();
                }
                "c" | "u" | "d" | "l" | "w" if ks.modifiers.control => {
                    self.command_buf.clear();
                }
                _ => {}
            }
        }

        let mods = KeyModifiers {
            ctrl: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            super_key: ks.modifiers.platform,
        };
        let option_as_meta = cx.global::<AppThemeState>().settings.option_as_meta;
        let key_input = match ks.key.as_str() {
            "enter" => Some(KeyInput::Enter),
            "backspace" => Some(KeyInput::Backspace),
            "tab" => Some(KeyInput::Tab),
            "escape" => Some(KeyInput::Escape),
            "up" => Some(KeyInput::Up),
            "down" => Some(KeyInput::Down),
            "left" => Some(KeyInput::Left),
            "right" => Some(KeyInput::Right),
            "home" => Some(KeyInput::Home),
            "end" => Some(KeyInput::End),
            "pageup" => Some(KeyInput::PageUp),
            "pagedown" => Some(KeyInput::PageDown),
            "insert" => Some(KeyInput::Insert),
            "delete" => Some(KeyInput::Delete),
            "f1" => Some(KeyInput::F(1)),
            "f2" => Some(KeyInput::F(2)),
            "f3" => Some(KeyInput::F(3)),
            "f4" => Some(KeyInput::F(4)),
            "f5" => Some(KeyInput::F(5)),
            "f6" => Some(KeyInput::F(6)),
            "f7" => Some(KeyInput::F(7)),
            "f8" => Some(KeyInput::F(8)),
            "f9" => Some(KeyInput::F(9)),
            "f10" => Some(KeyInput::F(10)),
            "f11" => Some(KeyInput::F(11)),
            "f12" => Some(KeyInput::F(12)),
            _ if ks.modifiers.control && ks.key.len() == 1 => {
                ks.key.chars().next().map(KeyInput::Char)
            }
            _ if ks.modifiers.alt && option_as_meta && ks.key.len() == 1 => {
                ks.key.chars().next().map(KeyInput::Char)
            }
            _ => None,
        };

        if let Some(input) = key_input
            && let Some(bytes) = encode_key(input, mods, self.engine.mode(), option_as_meta)
            && !bytes.is_empty()
        {
            self.engine.clear_selection();
            self.engine.write_bytes(&bytes);
            self.reset_blink_solid(cx);
            if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
                self.engine.scroll_to_bottom();
            }
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn send_terminal_tab(&mut self, shift: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_paste.is_some() || self.find_open {
            return;
        }
        self.command_buf.clear();
        let mods = KeyModifiers {
            shift,
            ..Default::default()
        };
        let option_as_meta = cx.global::<AppThemeState>().settings.option_as_meta;
        if let Some(bytes) = encode_key(KeyInput::Tab, mods, self.engine.mode(), option_as_meta)
            && !bytes.is_empty()
        {
            self.engine.clear_selection();
            self.engine.write_bytes(&bytes);
            self.reset_blink_solid(cx);
            if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
                self.engine.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::browser_pane::ensure_gpui_first_responder(window, true);
        window.focus(&self.focus_handle, cx);
        cx.emit(TerminalPaneEvent::Focused(self.pane_id));

        if event.button == MouseButton::Left
            && cx.global::<AppThemeState>().settings.scrollbar_visibility
                != term_core::ScrollbarVisibility::Never
            && self.is_in_scrollbar_zone(event.position)
        {
            self.dragging_scrollbar = true;
            self.scroll_from_scrollbar_y(event.position.y);
            cx.notify();
            cx.stop_propagation();
            return;
        }

        // Cmd+Click opens hovered URL or file:line target directly
        if event.button == MouseButton::Left
            && event.modifiers.platform
            && let Some(link) = self.resolve_link_at(event.position)
        {
            match link.target {
                TerminalLinkTarget::Url(url) => {
                    cx.emit(TerminalPaneEvent::OpenUrl(url));
                }
                TerminalLinkTarget::FileLine { path, line } => {
                    let raw = PathBuf::from(&path);
                    let resolved = if raw.is_absolute() {
                        raw
                    } else {
                        self.engine.cwd().join(raw)
                    };
                    cx.emit(TerminalPaneEvent::OpenFileAtLine {
                        path: resolved,
                        line,
                    });
                }
            }
            cx.stop_propagation();
            return;
        }

        let (pt, side) = self.grid_point_from_window(event.position);
        let mode = self.engine.mode();
        let mods = KeyModifiers {
            ctrl: event.modifiers.control,
            alt: event.modifiers.alt,
            shift: event.modifiers.shift,
            super_key: event.modifiers.platform,
        };
        if should_report_mouse(mode, mods) {
            let btn = match event.button {
                MouseButton::Left => CoreMouseButton::Left,
                MouseButton::Middle => CoreMouseButton::Middle,
                MouseButton::Right => CoreMouseButton::Right,
                _ => return,
            };
            if let Some(bytes) = encode_mouse(
                MouseAction::Press,
                btn,
                pt.column.0,
                pt.line.0.max(0) as usize,
                mods,
                mode,
            ) {
                self.engine.write_bytes(&bytes);
            }
            cx.stop_propagation();
            return;
        }
        if event.button == MouseButton::Right {
            cx.emit(TerminalPaneEvent::ContextMenu {
                pane_id: self.pane_id,
                position: event.position,
            });
            cx.stop_propagation();
            return;
        }
        if event.button == MouseButton::Left {
            let kind = match event.click_count {
                2 => SelectionType::Semantic,
                3 => SelectionType::Lines,
                _ => SelectionType::Simple,
            };
            self.selecting = true;
            self.engine.start_selection(kind, pt, side);
            cx.notify();
        }
    }

    fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_scrollbar {
            self.scroll_from_scrollbar_y(event.position.y);
            cx.notify();
            return;
        }
        if self.selecting {
            let (pt, side) = self.grid_point_from_window(event.position);
            self.engine.update_selection(pt, side);
            cx.notify();
            return;
        }

        let next_sb_hover = self.is_in_scrollbar_zone(event.position);
        let next_link = if event.modifiers.platform && !next_sb_hover {
            self.resolve_link_at(event.position)
        } else {
            None
        };

        let link_changed = match (&self.hovered_link, &next_link) {
            (None, None) => false,
            (Some(a), Some(b)) => a.row != b.row || a.cols != b.cols || a.target != b.target,
            _ => true,
        };
        if next_sb_hover != self.scrollbar_hovered || link_changed {
            self.scrollbar_hovered = next_sb_hover;
            self.hovered_link = next_link;
            cx.notify();
        }
    }

    fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_scrollbar {
            self.dragging_scrollbar = false;
            cx.notify();
            return;
        }
        if self.selecting {
            self.selecting = false;
            if cx.global::<AppThemeState>().settings.copy_on_select {
                self.copy_selection(cx);
            }
            return;
        }
        let mode = self.engine.mode();
        let mods = KeyModifiers {
            ctrl: event.modifiers.control,
            alt: event.modifiers.alt,
            shift: event.modifiers.shift,
            super_key: event.modifiers.platform,
        };
        if should_report_mouse(mode, mods) {
            let (pt, _) = self.grid_point_from_window(event.position);
            let btn = match event.button {
                MouseButton::Left => CoreMouseButton::Left,
                MouseButton::Middle => CoreMouseButton::Middle,
                MouseButton::Right => CoreMouseButton::Right,
                _ => return,
            };
            if let Some(bytes) = encode_mouse(
                MouseAction::Release,
                btn,
                pt.column.0,
                pt.line.0.max(0) as usize,
                mods,
                mode,
            ) {
                self.engine.write_bytes(&bytes);
            }
        }
    }

    fn handle_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = *self.metrics.lock();
        let speed = (cx.global::<AppThemeState>().settings.scroll_speed_percent as f32 / 100.0)
            .clamp(0.5, 2.5);
        let dy = match event.delta {
            ScrollDelta::Lines(p) => p.y * 3.0 * speed,
            ScrollDelta::Pixels(p) => (f32::from(p.y) / f32::from(m.line_height).max(12.0)) * speed,
        };
        let lines = dy.round() as i32;
        if lines == 0 {
            return;
        }
        let mode = self.engine.mode();
        let mods = KeyModifiers::default();
        if should_report_mouse(mode, mods) {
            let (pt, _) = self.grid_point_from_window(event.position);
            let btn = if lines > 0 {
                CoreMouseButton::WheelUp
            } else {
                CoreMouseButton::WheelDown
            };
            if let Some(bytes) = encode_mouse(
                MouseAction::Press,
                btn,
                pt.column.0,
                pt.line.0.max(0) as usize,
                mods,
                mode,
            ) {
                self.engine.write_bytes(&bytes);
            }
        } else {
            self.engine.scroll_display(lines);
        }
        cx.notify();
    }
}

impl EntityInputHandler for TerminalPaneView {
    fn text_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.marked_text.clone()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if self.find_open {
            self.find_query.push_str(text);
            self.run_search();
            cx.notify();
            return;
        }
        if !text.is_empty() {
            if self.engine.is_alt_screen() || text.contains(['\r', '\n']) {
                self.command_buf.clear();
            } else if self.command_buf.len() + text.len() <= 512 {
                self.command_buf.push_str(text);
            }
            self.engine.clear_selection();
            self.engine.write_bytes(text.as_bytes());
            self.reset_blink_solid(cx);
            if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
                self.engine.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = if new_text.is_empty() {
            None
        } else {
            Some(new_text.to_string())
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let is_focused = self.focus_handle.is_focused(window);
        let is_dark = matches!(settings.appearance_mode, term_core::AppearanceMode::Dark);

        let overlay = TerminalOverlayProps {
            is_focused,
            cursor_blink_on: self.cursor_blink_on || !settings.cursor_blink,
            search_matches: Arc::clone(&self.search_matches),
            search_rev: self.search_rev,
            active_match_idx: self.active_match_idx,
            marked_text: self.marked_text.clone().map(SharedString::from),
            hovered_link: self.hovered_link.as_ref().map(|h| (h.row, h.cols.clone())),
            scrollbar_visibility: settings.scrollbar_visibility,
            scrollbar_hovered: self.scrollbar_hovered,
            dragging_scrollbar: self.dragging_scrollbar,
            top_clearance_px: match settings.layout {
                term_core::LayoutMode::Float => 54.0,
                term_core::LayoutMode::Rail
                    if settings.rail_side == term_core::RailSide::Right =>
                {
                    34.0
                }
                _ => 0.0,
            },
        };

        let term_el = TerminalElement::new(
            ElementId::Name(SharedString::from(format!("term-el-{}", self.pane_id.0))),
            Arc::clone(&self.engine),
            Arc::clone(&self.metrics),
            Arc::clone(&self.prepaint_cache),
            tokens.clone(),
            self.focus_handle.clone(),
            cx.entity(),
            overlay,
        );

        let count_text = if self.find_error.is_some() {
            "invalid regex".to_string()
        } else if self.find_query.is_empty() {
            String::new()
        } else if self.search_matches.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.active_match_idx + 1, self.search_matches.len())
        };

        let link_pill_label = self.hovered_link.as_ref().map(|h| match &h.target {
            TerminalLinkTarget::Url(u) => format!("⌘ Click · {u}"),
            TerminalLinkTarget::FileLine { path, line } => format!("⌘ Open · {path}:{line}"),
        });

        let pending_paste_preview = self
            .pending_paste
            .as_ref()
            .map(|text| (text.lines().count(), paste_preview(text)));

        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let accent = tokens.accent;

        div()
            .id(SharedString::from(format!("term-pane-{}", self.pane_id.0)))
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| {
                this.copy_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &PasteClipboard, _, cx| {
                this.paste_clipboard(cx);
            }))
            // Bound to `Terminal` context so `gpui-base`'s `Root` Tab/Shift-Tab focus
            // traversal action never steals completion/menu cycling from the PTY.
            .on_action(cx.listener(|this, _: &TerminalTab, window, cx| {
                this.send_terminal_tab(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TerminalBackTab, window, cx| {
                this.send_terminal_tab(true, window, cx);
            }))
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::handle_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_scroll(cx.listener(Self::handle_scroll))
            .child(term_el)
            .when(self.bell_flash, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(kt.primary.opacity(0.08))
                        .border_1()
                        .border_color(kt.primary.opacity(0.35)),
                )
            })
            // Cmd+Hover link preview pill
            .when_some(link_pill_label, |el, label| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(10.0))
                        .left(px(12.0))
                        .max_w(px(420.0))
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(6.5))
                        .bg(tokens.surface_dialog)
                        .border_1()
                        .border_color(accent.opacity(0.45))
                        .shadow(popover_shadows(is_dark))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            Icon::new(IconName::ExternalLink)
                                .size(px(11.0))
                                .flex_none()
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(tokens.text)
                                .truncate()
                                .child(label),
                        ),
                )
            })
            // Multiline paste confirmation guard bar
            .when_some(pending_paste_preview, |el, (line_count, preview)| {
                let top_px = if settings.layout == term_core::LayoutMode::Float {
                    58.0
                } else {
                    10.0
                };
                el.child(
                    div()
                        .id("terminal-paste-guard")
                        .absolute()
                        .top(px(top_px))
                        .left(px(14.0))
                        .right(px(14.0))
                        .p(px(11.0))
                        .rounded(px(10.0))
                        .bg(tokens.surface_dialog)
                        .border_1()
                        .border_color(kt.warning.opacity(0.55))
                        .shadow(popover_shadows(is_dark))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            Icon::new(IconName::TriangleAlert)
                                                .size(px(13.5))
                                                .text_color(kt.warning),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text)
                                                .child(format!(
                                                    "Paste {line_count} lines into terminal?"
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            Button::new("paste-guard-cancel")
                                                .ghost()
                                                .xsmall()
                                                .label("Cancel")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_pending_paste(cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("paste-guard-confirm")
                                                .primary()
                                                .xsmall()
                                                .label("Paste")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.confirm_pending_paste(cx);
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .bg(hover_bg)
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(preview),
                        ),
                )
            })
            // Enhanced Find bar (Case-Sensitive + Regex + Prev/Next + match counter)
            .when(self.find_open, |el| {
                let find_err = self.find_error.is_some();
                let cs = self.find_case_sensitive;
                let rx = self.find_regex;
                el.child(
                    div()
                        .id("terminal-find-bar")
                        .absolute()
                        .top(px(8.0))
                        .right(px(10.0))
                        .h(px(32.0))
                        .px(px(9.0))
                        .rounded(px(8.5))
                        .bg(tokens.surface_dialog)
                        .border_1()
                        .border_color(if find_err {
                            kt.danger.opacity(0.65)
                        } else {
                            tokens.border_strong
                        })
                        .shadow(popover_shadows(is_dark))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Icon::new(IconName::Search)
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .min_w(px(130.0))
                                .max_w(px(200.0))
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(12.0))
                                .text_color(if self.find_query.is_empty() {
                                    tokens.text_faint
                                } else {
                                    tokens.text
                                })
                                .truncate()
                                .child(if self.find_query.is_empty() {
                                    "Find in scrollback…".to_string()
                                } else {
                                    self.find_query.clone()
                                }),
                        )
                        .when(!count_text.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(if find_err {
                                        kt.danger
                                    } else {
                                        tokens.text_muted
                                    })
                                    .child(count_text),
                            )
                        })
                        .child(
                            div()
                                .id("term-find-case")
                                .h(px(20.0))
                                .px(px(5.0))
                                .rounded(px(4.5))
                                .when(cs, |d| {
                                    d.bg(active_bg).border_1().border_color(accent.opacity(0.55))
                                })
                                .when(!cs, |d| d.hover(move |s| s.bg(hover_bg)))
                                .flex()
                                .items_center()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(if cs { accent } else { tokens.text_muted })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.find_case_sensitive = !this.find_case_sensitive;
                                    this.run_search();
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child("Aa"),
                        )
                        .child(
                            div()
                                .id("term-find-regex")
                                .h(px(20.0))
                                .px(px(5.0))
                                .rounded(px(4.5))
                                .when(rx, |d| {
                                    d.bg(active_bg).border_1().border_color(accent.opacity(0.55))
                                })
                                .when(!rx, |d| d.hover(move |s| s.bg(hover_bg)))
                                .flex()
                                .items_center()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(if rx { accent } else { tokens.text_muted })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.find_regex = !this.find_regex;
                                    this.run_search();
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(".*"),
                        )
                        .child(
                            div()
                                .id("term-find-prev")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.5))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_find(-1, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::ChevronUp)
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                ),
                        )
                        .child(
                            div()
                                .id("term-find-next")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.5))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_find(1, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                ),
                        )
                        .child(
                            div()
                                .id("term-find-close")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_find(cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                ),
                        ),
                )
            })
    }
}
