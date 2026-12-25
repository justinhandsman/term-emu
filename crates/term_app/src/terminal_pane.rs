use crate::actions::{CopySelection, PasteClipboard};
use crate::terminal_element::{PaneMetrics, TerminalElement, TerminalOverlayProps};
use crate::theme::{AppThemeState, px};
use alacritty_terminal::selection::SelectionType;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Bounds, ClipboardItem, Context, ElementId, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, UTF16Selection, Window,
    div,
};
use term_core::{
    BellBehavior, KeyInput, KeyModifiers, MouseAction, MouseButton as CoreMouseButton, PaneId,
    SearchMatch, TerminalEngine, TerminalNotification, TerminalSpawnConfig, encode_key,
    encode_mouse, encode_paste, pixel_to_grid_point, should_report_mouse,
};
use parking_lot::Mutex;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum TerminalPaneEvent {
    Focused(PaneId),
    CwdChanged { pane_id: PaneId, cwd: PathBuf },
    TitleChanged { pane_id: PaneId, title: Option<String> },
    Exited { pane_id: PaneId, exit_code: Option<i32> },
}

pub struct TerminalPaneView {
    pub pane_id: PaneId,
    pub engine: Arc<TerminalEngine>,
    metrics: Arc<Mutex<PaneMetrics>>,
    pub focus_handle: FocusHandle,
    marked_text: Option<String>,
    selecting: bool,
    bell_flash: bool,
    find_open: bool,
    find_query: String,
    search_matches: Vec<SearchMatch>,
    active_match_idx: usize,
    _wakeup_task: Task<()>,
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
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let settings = cx.global::<AppThemeState>().settings.clone();
        let spawn_cfg = TerminalSpawnConfig::from_settings(cwd, &settings);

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
                let res = this.update_in(cx, |view, _window, cx| {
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
                            }
                            TerminalNotification::Exited(exit_code) => {
                                cx.emit(TerminalPaneEvent::Exited { pane_id, exit_code });
                            }
                            TerminalNotification::OutputActivity
                            | TerminalNotification::Notification { .. } => {}
                        }
                    }
                    if view.find_open && !view.find_query.is_empty() {
                        view.search_matches = view.engine.search(&view.find_query);
                    }
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
            }
        });

        let focus_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(TerminalPaneEvent::Focused(this.pane_id));
            cx.notify();
        });
        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            let s = &cx.global::<AppThemeState>().settings;
            this.engine
                .update_cursor_style(s.cursor_shape, s.cursor_blink, s.scrollback_lines);
            cx.notify();
        });

        Self {
            pane_id,
            engine,
            metrics: Arc::new(Mutex::new(PaneMetrics::default())),
            focus_handle,
            marked_text: None,
            selecting: false,
            bell_flash: false,
            find_open: false,
            find_query: String::new(),
            search_matches: Vec::new(),
            active_match_idx: 0,
            _wakeup_task: wakeup_task,
            _bell_task: None,
            _subscriptions: vec![focus_sub, theme_sub],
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

    pub fn toggle_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = !self.find_open;
        if !self.find_open {
            self.find_query.clear();
            self.search_matches.clear();
            self.active_match_idx = 0;
        }
        cx.notify();
    }

    pub fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        let len = self.search_matches.len() as isize;
        self.active_match_idx = (self.active_match_idx as isize + delta).rem_euclid(len) as usize;
        let line = self.search_matches[self.active_match_idx].line;
        self.engine.scroll_to_line(line);
        cx.notify();
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.engine.selected_text()
            && !text.is_empty()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            let bytes = encode_paste(&text, self.engine.mode());
            self.engine.write_bytes(&bytes);
            if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
                self.engine.scroll_to_bottom();
            }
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

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;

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
                self.search_matches = self.engine.search(&self.find_query);
                self.active_match_idx = 0;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.platform && !ks.modifiers.control {
                if let Some(ch) = ks.key_char.as_deref() {
                    self.find_query.push_str(ch);
                    self.search_matches = self.engine.search(&self.find_query);
                    self.active_match_idx = 0;
                    if let Some(first) = self.search_matches.first() {
                        self.engine.scroll_to_line(first.line);
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
        }

        if ks.modifiers.platform {
            return;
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
            if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
                self.engine.scroll_to_bottom();
            }
            window.refresh();
            cx.stop_propagation();
        }
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        cx.emit(TerminalPaneEvent::Focused(self.pane_id));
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
        if !self.selecting {
            return;
        }
        let (pt, side) = self.grid_point_from_window(event.position);
        self.engine.update_selection(pt, side);
        cx.notify();
    }

    fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let dy = match event.delta {
            ScrollDelta::Lines(p) => p.y * 3.0,
            ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(m.line_height).max(12.0),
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
            self.search_matches = self.engine.search(&self.find_query);
            self.active_match_idx = 0;
            cx.notify();
            return;
        }
        if !text.is_empty() {
            self.engine.clear_selection();
            self.engine.write_bytes(text.as_bytes());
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
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let is_focused = self.focus_handle.is_focused(window);

        let overlay = TerminalOverlayProps {
            is_focused,
            search_matches: self.search_matches.clone(),
            active_match_idx: self.active_match_idx,
            marked_text: self.marked_text.clone().map(SharedString::from),
        };

        let term_el = TerminalElement::new(
            ElementId::Name(SharedString::from(format!("term-el-{}", self.pane_id.0))),
            Arc::clone(&self.engine),
            Arc::clone(&self.metrics),
            tokens.clone(),
            self.focus_handle.clone(),
            cx.entity(),
            overlay,
        );

        let count_text = if self.find_query.is_empty() {
            String::new()
        } else if self.search_matches.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.active_match_idx + 1, self.search_matches.len())
        };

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
            .on_key_down(cx.listener(Self::handle_key_down))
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
            .when(self.find_open, |el| {
                el.child(
                    div()
                        .id("terminal-find-bar")
                        .absolute()
                        .top(px(8.0))
                        .right(px(10.0))
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .bg(tokens.surface_dialog)
                        .border_1()
                        .border_color(tokens.border_strong)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Icon::new(IconName::Search)
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .min_w(px(140.0))
                                .max_w(px(210.0))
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
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(count_text),
                            )
                        })
                        .child(
                            div()
                                .id("term-find-close")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(tokens.hover_bg))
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
