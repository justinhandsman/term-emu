use crate::actions::{
    ClearScrollback, ClosePane, Copy, FindNext, FindPrevious, Paste, SelectAll, ToggleFind,
};
use crate::components::text_input::{TextInput, TextInputEvent};
use crate::terminal_element::{PaneMetrics, TerminalElement, TerminalOverlayProps};
use crate::terminal_session::{TerminalSession, TerminalSessionEvent};
use crate::theme::{AppThemeState, px};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{ControlSize, Theme as BezelTheme, surface_shadows};
use bezel::ui::context_menu::{ContextMenu, Place};
use bezel::ui::menu::Item;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{Button, ButtonStyle, Buttons as _, Controls as _};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, Bounds, ClipboardItem, Context, CursorStyle, ElementId, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, UTF16Selection, Window, canvas, deferred, div,
};
use parking_lot::Mutex;
use std::cell::Cell;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use term_core::{
    AgentBackend, KeyInput, KeyModifiers, MouseAction, MouseButton as CoreMouseButton, PaneId,
    ScrollbarVisibility, SearchMatch, TerminalBlockSnapshot, TerminalBlockSummary,
    TerminalCompletion, TerminalCompletionKind, TerminalEngine, TerminalLinkTarget,
    TerminalRuntimeOptions, TerminalSpawnConfig, auto_scroll_delta, encode_key, encode_mouse,
    encode_paste, extract_terminal_link_at_col, filter_block_output, format_block_duration,
    format_block_for_copy, parse_agent_shell_command, parse_raw_agent_command, pixel_to_grid_point,
    should_report_mouse, suggest_terminal_completions,
};

fn needs_paste_confirmation(text: &str, mode: TermMode, enabled: bool) -> bool {
    enabled && !mode.contains(TermMode::BRACKETED_PASTE) && text.contains(['\r', '\n'])
}

fn paste_preview(text: &str) -> String {
    let mut remaining = 160;
    let mut preview = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        // Keep even trailing line breaks visible without letting clipboard text
        // add arbitrary lines or change the reading direction of the prompt.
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
            preview.push_str("… [truncated]");
            break;
        }
        remaining -= added;
    }
    preview
}

#[derive(Debug, Clone)]
pub enum TerminalViewEvent {
    Focused(PaneId),
    Restarted(PaneId),
    LaunchAgent {
        pane_id: PaneId,
        backend: AgentBackend,
        initial_prompt: Option<String>,
    },
    OpenUrl(String),
    OpenFileAtLine {
        path: PathBuf,
        line: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HoveredTerminalLink {
    row: usize,
    cols: Range<usize>,
    target: TerminalLinkTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FindPatternStatus {
    Valid,
    InvalidRegex(String),
}

#[derive(Debug, Clone)]
enum TerminalContextAction {
    OpenLink(TerminalLinkTarget),
    Copy,
    Paste,
    SelectAll,
    Find,
    ClearScrollback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LinkPillDisplay {
    is_url: bool,
    label: String,
}

pub struct TerminalView {
    pub pane_id: PaneId,
    pub session: Entity<TerminalSession>,
    pub focus_handle: FocusHandle,
    metrics: Arc<Mutex<PaneMetrics>>,
    is_active_pane: bool,

    // Selection, scrollbar & drag auto-scroll
    dragging_selection: bool,
    dragging_scrollbar: bool,
    scrollbar_edge_hovered: bool,
    last_drag_position: Point<Pixels>,
    auto_scroll_task: Option<Task<()>>,
    scroll_pixel_accum: f32,

    // Live Cmd+Hover link preview: viewport row, grid column span & resolved target
    hovered_link: Option<HoveredTerminalLink>,

    // Native right-click context menu
    context_menu: ContextMenu<Self>,

    // Inline Find bar (⌘F) powered by real reusable TextInput
    pub find_open: bool,
    pub find_input: Entity<TextInput>,
    pub find_case_sensitive: bool,
    pub find_regex: bool,
    find_pattern_status: FindPatternStatus,
    search_matches: Vec<SearchMatch>,
    active_match_idx: usize,
    search_task: Option<Task<()>>,

    // Cursor blink & visual bell flash state
    cursor_blink_on: bool,
    cursor_blink_task: Option<Task<()>>,
    bell_flashing: bool,
    bell_flash_task: Option<Task<()>>,

    // macOS IME marked preedit text
    marked_text: Option<SharedString>,

    // Lightweight command line tracker for intercepting interactive agent CLI launches
    // (`claude`, `agy`, `codex`, `gemini`) regardless of custom shell prompt themes.
    typed_line: Option<String>,

    // Elastic overscroll rubber-band offset
    overscroll_px: f32,
    overscroll_reset_task: Option<Task<()>>,

    // Terminaste-inspired IDE bottom command composer
    composer_input: Entity<TextInput>,
    composer_override: Option<bool>,
    composer_history: Vec<String>,
    composer_history_cursor: Option<usize>,
    composer_history_draft: String,
    composer_completions: Vec<TerminalCompletion>,
    composer_completion_idx: usize,
    composer_completions_open: bool,
    composer_completion_seq: u64,
    composer_completion_task: Option<Task<()>>,
    was_alt_screen: bool,

    // Terminaste structured command blocks drawer / inspector
    blocks_drawer_open: bool,
    blocks_filter_input: Entity<TextInput>,
    blocks_scroll_handle: ScrollHandle,
    copied_block_feedback: Option<(u64, &'static str)>,
    copied_feedback_task: Option<Task<()>>,
    /// Measured width of the outer `TerminalView` root container (independent of
    /// whether the blocks drawer is side-docked or bottom-docked, preventing any
    /// layout feedback oscillation between side-docked and bottom-docked modes).
    root_width_px: Rc<Cell<f32>>,

    // Owned subscriptions (deterministically dropped with view)
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TerminalView {
    pub fn new(
        pane_id: PaneId,
        session: Entity<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mono_font = crate::theme::bezel_theme(cx).font_mono.clone();
        let find_input = cx.new(|cx| TextInput::new("Find in terminal...", cx).with_font_size(px(12.0)));
        let composer_input = cx.new(|cx| {
            TextInput::new(
                "Run command… (Tab complete · ↑↓ history · ↵ run)",
                cx,
            )
            .with_font_size(px(12.0))
            .with_font_family(mono_font)
        });
        let blocks_filter_input = cx.new(|cx| {
            TextInput::new("Filter block output lines…", cx).with_font_size(px(11.5))
        });

        let session_obs = cx.observe(&session, |_this, _session, cx| {
            cx.notify();
        });
        let theme_obs = cx.observe_global::<AppThemeState>(|_this, cx| {
            cx.notify();
        });
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            this.session.read(cx).engine.set_focus(true);
            this.sync_cursor_blink(window, cx);
            cx.notify();
        });
        let focus_out_sub = cx.on_focus_out(&focus_handle, window, |this, _event, _window, cx| {
            this.session.read(cx).engine.set_focus(false);
            this.cursor_blink_task = None;
            this.cursor_blink_on = true;
            this.hovered_link = None;
            this.scrollbar_edge_hovered = false;
            cx.notify();
        });
        let find_sub = cx.subscribe_in(&find_input, window, |this, _input, event, window, cx| {
            match event {
                TextInputEvent::Changed => this.schedule_search(cx),
                TextInputEvent::Submit => {
                    if window.modifiers().shift {
                        this.prev_match(cx);
                    } else {
                        this.next_match(cx);
                    }
                }
                TextInputEvent::Cancel => this.close_find(window, cx),
                TextInputEvent::MoveUp => this.prev_match(cx),
                TextInputEvent::MoveDown => this.next_match(cx),
                TextInputEvent::Tab | TextInputEvent::ShiftTab => {}
            }
        });
        let composer_focus_handle = composer_input.read(cx).focus_handle(cx);
        let composer_focus_in_sub =
            cx.on_focus_in(&composer_focus_handle, window, |this, _window, cx| {
                cx.emit(TerminalViewEvent::Focused(this.pane_id));
                cx.notify();
            });
        let composer_focus_out_sub =
            cx.on_focus_out(&composer_focus_handle, window, |this, _event, _window, cx| {
                let was_open = this.composer_completions_open;
                this.cancel_composer_completions();
                if was_open {
                    cx.notify();
                }
            });
        let composer_sub =
            cx.subscribe_in(&composer_input, window, |this, _input, event, window, cx| {
                match event {
                    TextInputEvent::Changed => {
                        this.composer_history_cursor = None;
                        this.schedule_composer_completions(false, cx);
                    }
                    TextInputEvent::Submit => {
                        this.submit_composer_command(window, cx);
                    }
                    TextInputEvent::Cancel => {
                        if this.composer_completions_open && !this.composer_completions.is_empty() {
                            this.composer_completions_open = false;
                            this.composer_completion_idx = 0;
                            cx.notify();
                        } else {
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }
                    }
                    TextInputEvent::Tab => {
                        if this.composer_completions_open && !this.composer_completions.is_empty() {
                            this.accept_composer_completion(
                                this.composer_completion_idx,
                                window,
                                cx,
                            );
                        } else {
                            this.schedule_composer_completions(true, cx);
                        }
                    }
                    TextInputEvent::ShiftTab => {
                        if this.composer_completions_open && !this.composer_completions.is_empty() {
                            let len = this.composer_completions.len();
                            this.composer_completion_idx =
                                (this.composer_completion_idx + len - 1) % len;
                            cx.notify();
                        }
                    }
                    TextInputEvent::MoveUp => {
                        if this.composer_completions_open && !this.composer_completions.is_empty() {
                            let len = this.composer_completions.len();
                            this.composer_completion_idx =
                                (this.composer_completion_idx + len - 1) % len;
                            cx.notify();
                        } else {
                            this.cycle_composer_history(true, cx);
                        }
                    }
                    TextInputEvent::MoveDown => {
                        if this.composer_completions_open && !this.composer_completions.is_empty() {
                            let len = this.composer_completions.len();
                            this.composer_completion_idx =
                                (this.composer_completion_idx + 1) % len;
                            cx.notify();
                        } else {
                            this.cycle_composer_history(false, cx);
                        }
                    }
                }
            });
        let blocks_filter_sub = cx.subscribe_in(
            &blocks_filter_input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Cancel => {
                    if !this.blocks_filter_input.read(cx).value().is_empty() {
                        this.blocks_filter_input.update(cx, |input, cx| input.clear(cx));
                    } else {
                        window.focus(&this.focus_handle, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::Submit
                | TextInputEvent::Tab
                | TextInputEvent::ShiftTab
                | TextInputEvent::MoveUp
                | TextInputEvent::MoveDown => {}
            },
        );

        Self {
            pane_id,
            session,
            focus_handle,
            metrics: Arc::new(Mutex::new(PaneMetrics::default())),
            is_active_pane: false,
            dragging_selection: false,
            dragging_scrollbar: false,
            scrollbar_edge_hovered: false,
            last_drag_position: gpui::point(px(0.0), px(0.0)),
            auto_scroll_task: None,
            scroll_pixel_accum: 0.0,
            hovered_link: None,
            context_menu: ContextMenu::default(),
            find_open: false,
            find_input,
            find_case_sensitive: false,
            find_regex: false,
            find_pattern_status: FindPatternStatus::Valid,
            search_matches: Vec::new(),
            active_match_idx: 0,
            search_task: None,
            cursor_blink_on: true,
            cursor_blink_task: None,
            bell_flashing: false,
            bell_flash_task: None,
            marked_text: None,
            typed_line: Some(String::new()),
            overscroll_px: 0.0,
            overscroll_reset_task: None,
            composer_input,
            composer_override: None,
            composer_history: Vec::new(),
            composer_history_cursor: None,
            composer_history_draft: String::new(),
            composer_completions: Vec::new(),
            composer_completion_idx: 0,
            composer_completions_open: false,
            composer_completion_seq: 0,
            composer_completion_task: None,
            was_alt_screen: false,
            blocks_drawer_open: false,
            blocks_filter_input,
            blocks_scroll_handle: ScrollHandle::new(),
            copied_block_feedback: None,
            copied_feedback_task: None,
            root_width_px: Rc::new(Cell::new(0.0)),
            _subscriptions: vec![
                session_obs,
                theme_obs,
                focus_in_sub,
                focus_out_sub,
                find_sub,
                composer_focus_in_sub,
                composer_focus_out_sub,
                composer_sub,
                blocks_filter_sub,
            ],
        }
    }

    pub fn set_active_pane(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.is_active_pane != active {
            self.is_active_pane = active;
            cx.notify();
        }
    }

    fn restart_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane_id = self.pane_id;
        let settings = cx.global::<AppThemeState>().settings.clone();
        let runtime_opts = TerminalRuntimeOptions::from_settings(&settings);
        let metrics = *self.metrics.lock();
        let cols = metrics.cols.clamp(2, u16::MAX as usize) as u16;
        let rows = metrics.rows.clamp(1, u16::MAX as usize) as u16;
        let cwd = self.session.read(cx).cwd.clone();

        let spawn_cfg = TerminalSpawnConfig {
            cwd,
            shell: settings.default_shell.clone(),
            command: None,
            cols,
            rows,
            scrollback_lines: settings.scrollback_lines,
            runtime: Some(runtime_opts.clone()),
        };

        let restarted = self.session.update(cx, |session, cx| {
            match TerminalSession::spawn(pane_id, spawn_cfg, cx) {
                Ok(fresh) => {
                    *session = fresh;
                    cx.emit(TerminalSessionEvent::TitleChanged);
                    cx.notify();
                    true
                }
                Err(err) => {
                    tracing::error!("Failed to restart PTY for pane {}: {}", pane_id, err);
                    let fallback = TerminalSpawnConfig {
                        cwd: std::env::temp_dir(),
                        shell: Some("/bin/sh".to_string()),
                        command: None,
                        cols,
                        rows,
                        scrollback_lines: 2000,
                        runtime: Some(runtime_opts),
                    };
                    match TerminalSession::spawn(pane_id, fallback, cx) {
                        Ok(fresh) => {
                            *session = fresh;
                            cx.emit(TerminalSessionEvent::TitleChanged);
                            cx.notify();
                            true
                        }
                        Err(fallback_err) => {
                            tracing::error!(
                                "Fallback /bin/sh PTY restart also failed: {}",
                                fallback_err
                            );
                            false
                        }
                    }
                }
            }
        });

        if restarted {
            self.hovered_link = None;
            self.scroll_pixel_accum = 0.0;
            self.search_task = None;
            self.find_pattern_status = FindPatternStatus::Valid;
            self.search_matches.clear();
            self.active_match_idx = 0;
            self.typed_line = Some(String::new());
            self.cancel_composer_completions();
            self.composer_completions.clear();
            self.was_alt_screen = false;
            window.focus(&self.focus_handle, cx);
            cx.emit(TerminalViewEvent::Restarted(self.pane_id));
            cx.emit(TerminalViewEvent::Focused(self.pane_id));
            cx.notify();
        }
    }

    fn cancel_composer_completions(&mut self) {
        self.composer_completion_seq = self.composer_completion_seq.wrapping_add(1);
        self.composer_completion_task = None;
        self.composer_completions_open = false;
        self.composer_completion_idx = 0;
    }

    /// Writes `command` followed by `\r` to the PTY, clears selection, scrolls to bottom if
    /// configured, and records non-empty commands in local composer history.
    pub fn send_command_line(&mut self, command: &str, cx: &mut Context<Self>) {
        let trimmed = command.trim();
        let scroll_on_input = cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input;
        let engine = Arc::clone(&self.session.read(cx).engine);
        if scroll_on_input {
            engine.scroll_to_bottom();
        }
        engine.clear_selection();
        let payload = format!("{command}\r");
        engine.write_bytes(payload.as_bytes());
        self.typed_line = Some(String::new());
        if !trimmed.is_empty() {
            record_composer_history(&mut self.composer_history, trimmed);
        }
        self.composer_history_cursor = None;
        self.composer_history_draft.clear();
        self.cancel_composer_completions();
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn submit_composer_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.composer_input.read(cx).value().to_string();
        self.cancel_composer_completions();
        self.send_command_line(&command, cx);
        self.composer_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn send_ctrl_c_from_composer(&mut self, cx: &mut Context<Self>) {
        let is_empty = self.composer_input.read(cx).value().is_empty();
        self.cancel_composer_completions();
        if is_empty {
            let scroll_on_input = cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input;
            let engine = Arc::clone(&self.session.read(cx).engine);
            if scroll_on_input {
                engine.scroll_to_bottom();
            }
            engine.clear_selection();
            engine.write_bytes(b"\x03");
            self.typed_line = Some(String::new());
            self.reset_cursor_blink(cx);
        } else {
            self.composer_history_cursor = None;
            self.composer_history_draft.clear();
            self.composer_input.update(cx, |input, cx| input.clear(cx));
        }
        cx.notify();
    }

    fn cycle_composer_history(&mut self, older: bool, cx: &mut Context<Self>) {
        let current = self.composer_input.read(cx).value().to_string();
        let next = if older {
            cycle_composer_history_up(
                &self.composer_history,
                &mut self.composer_history_cursor,
                &mut self.composer_history_draft,
                &current,
            )
        } else {
            cycle_composer_history_down(
                &self.composer_history,
                &mut self.composer_history_cursor,
                &mut self.composer_history_draft,
            )
        };
        if let Some(value) = next {
            self.composer_completions_open = false;
            self.composer_completion_idx = 0;
            self.composer_input.update(cx, |input, cx| {
                input.set_value(value, cx);
            });
            cx.notify();
        }
    }

    fn schedule_composer_completions(&mut self, explicit_trigger: bool, cx: &mut Context<Self>) {
        let query = self.composer_input.read(cx).value().to_string();
        if !explicit_trigger && query.trim().is_empty() {
            self.composer_completion_task = None;
            self.composer_completions.clear();
            self.composer_completion_idx = 0;
            self.composer_completions_open = false;
            cx.notify();
            return;
        }

        self.composer_completion_seq = self.composer_completion_seq.wrapping_add(1);
        let seq = self.composer_completion_seq;
        let engine = Arc::clone(&self.session.read(cx).engine);
        let cwd = engine.cwd();
        let recent_commands = engine.recent_command_strings(30);
        let history = build_combined_history(&self.composer_history, &recent_commands);
        let debounce_ms = if explicit_trigger { 0 } else { 45 };

        self.composer_completion_task = Some(cx.spawn(async move |this, cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(debounce_ms))
                    .await;
            }
            let suggestions = cx
                .background_spawn(async move {
                    suggest_terminal_completions(&query, &cwd, &history, 8)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.composer_completion_seq != seq {
                    return;
                }
                view.composer_completions = suggestions;
                if view.composer_completions.is_empty() {
                    view.composer_completion_idx = 0;
                    view.composer_completions_open = false;
                } else {
                    view.composer_completion_idx = view
                        .composer_completion_idx
                        .min(view.composer_completions.len().saturating_sub(1));
                    view.composer_completions_open = true;
                }
                cx.notify();
            });
        }));
    }

    fn accept_composer_completion(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(completion) = self.composer_completions.get(idx).cloned() else {
            return;
        };
        let current = self.composer_input.read(cx).value().to_string();
        let next_value = apply_terminal_completion(&current, &completion);
        let keep_completing_dir =
            completion.kind == TerminalCompletionKind::Path && next_value.ends_with('/');
        self.composer_history_cursor = None;
        self.composer_input.update(cx, |input, cx| {
            input.set_value(next_value, cx);
            input.focus(window, cx);
        });
        if keep_completing_dir {
            self.schedule_composer_completions(true, cx);
        } else {
            self.composer_completions_open = false;
            self.composer_completion_idx = 0;
        }
        cx.notify();
    }

    fn toggle_composer_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let global_enabled = cx
            .global::<AppThemeState>()
            .settings
            .terminal_ide_composer_enabled;
        let currently_visible = self.composer_override.unwrap_or(global_enabled);
        let next_visible = !currently_visible;
        self.composer_override = Some(next_visible);
        if next_visible {
            self.composer_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        } else {
            self.cancel_composer_completions();
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn toggle_blocks_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blocks_drawer_open = !self.blocks_drawer_open;
        if !self.blocks_drawer_open
            && self
                .blocks_filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn flash_block_copied(
        &mut self,
        block_id: u64,
        action: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.copied_block_feedback = Some((block_id, action));
        cx.notify();
        self.copied_feedback_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1100))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_block_feedback == Some((block_id, action)) {
                    view.copied_block_feedback = None;
                    view.copied_feedback_task = None;
                    cx.notify();
                }
            });
        }));
    }

    fn trigger_overscroll_reset(&mut self, cx: &mut Context<Self>) {
        self.overscroll_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
            let step1 = this.update(cx, |view, cx| {
                view.overscroll_px *= 0.45;
                cx.notify();
            });
            if step1.is_err() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(40))
                .await;
            let step2 = this.update(cx, |view, cx| {
                view.overscroll_px *= 0.30;
                cx.notify();
            });
            if step2.is_err() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(30))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.overscroll_px = 0.0;
                view.overscroll_reset_task = None;
                cx.notify();
            });
        }));
    }

    pub fn trigger_bell_flash(&mut self, cx: &mut Context<Self>) {
        self.bell_flashing = true;
        cx.notify();
        self.bell_flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.bell_flashing = false;
                view.bell_flash_task = None;
                cx.notify();
            });
        }));
    }

    fn sync_cursor_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        let should_blink = self.focus_handle.is_focused(window)
            && cx.global::<AppThemeState>().settings.cursor_blink;
        if should_blink && self.cursor_blink_task.is_none() {
            self.reset_cursor_blink(cx);
        } else if !should_blink && self.cursor_blink_task.is_some() {
            self.cursor_blink_task = None;
            self.cursor_blink_on = true;
        }
    }

    fn reset_cursor_blink(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_on = true;
        if !cx.global::<AppThemeState>().settings.cursor_blink {
            self.cursor_blink_task = None;
            return;
        }
        self.cursor_blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let res = this.update(cx, |view, cx| {
                    if !cx.global::<AppThemeState>().settings.cursor_blink {
                        view.cursor_blink_on = true;
                        view.cursor_blink_task = None;
                        return false;
                    }
                    view.cursor_blink_on = !view.cursor_blink_on;
                    cx.notify();
                    true
                });
                if !matches!(res, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        self.find_input.update(cx, |input, cx| {
            input.select_all_text(cx);
            input.focus(window, cx);
        });
        self.schedule_search(cx);
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.search_task = None;
        self.find_pattern_status = FindPatternStatus::Valid;
        self.search_matches.clear();
        self.active_match_idx = 0;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if query.is_empty() {
            self.search_task = None;
            self.find_pattern_status = FindPatternStatus::Valid;
            self.search_matches.clear();
            self.active_match_idx = 0;
            cx.notify();
            return;
        }
        let case_sensitive = self.find_case_sensitive;
        let use_regex = self.find_regex;
        let engine = Arc::clone(&self.session.read(cx).engine);

        self.search_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    find_terminal_matches(&engine, &query, case_sensitive, use_regex)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(matches) => {
                        view.find_pattern_status = FindPatternStatus::Valid;
                        view.search_matches = matches;
                        if view.search_matches.is_empty() {
                            view.active_match_idx = 0;
                        } else {
                            view.active_match_idx =
                                view.active_match_idx.min(view.search_matches.len() - 1);
                            let line = view.search_matches[view.active_match_idx].line;
                            view.session.read(cx).engine.scroll_to_line(line);
                        }
                    }
                    Err(err) => {
                        view.find_pattern_status = FindPatternStatus::InvalidRegex(err);
                        view.search_matches.clear();
                        view.active_match_idx = 0;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        self.active_match_idx = (self.active_match_idx + 1) % self.search_matches.len();
        let line = self.search_matches[self.active_match_idx].line;
        self.session.read(cx).engine.scroll_to_line(line);
        cx.notify();
    }

    fn prev_match(&mut self, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        self.active_match_idx =
            (self.active_match_idx + self.search_matches.len() - 1) % self.search_matches.len();
        let line = self.search_matches[self.active_match_idx].line;
        self.session.read(cx).engine.scroll_to_line(line);
        cx.notify();
    }

    pub fn is_dragging_selection(&self) -> bool {
        self.dragging_selection
    }

    pub fn is_dragging_scrollbar(&self) -> bool {
        self.dragging_scrollbar
    }

    pub fn begin_scrollbar_drag(&mut self, offset: usize, cx: &mut Context<Self>) {
        if !scrollbar_interaction_enabled(cx.global::<AppThemeState>().settings.scrollbar_visibility)
        {
            self.dragging_scrollbar = false;
            return;
        }
        self.dragging_scrollbar = true;
        self.session.read(cx).engine.set_display_offset(offset);
        cx.notify();
    }

    pub fn update_scrollbar_drag(&mut self, offset: usize, cx: &mut Context<Self>) {
        if !scrollbar_interaction_enabled(cx.global::<AppThemeState>().settings.scrollbar_visibility)
        {
            if self.dragging_scrollbar {
                self.dragging_scrollbar = false;
                cx.notify();
            }
            return;
        }
        if self.dragging_scrollbar {
            self.session.read(cx).engine.set_display_offset(offset);
            cx.notify();
        }
    }

    fn on_toggle_find(&mut self, _: &ToggleFind, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open {
            self.close_find(window, cx);
        } else {
            self.open_find(window, cx);
        }
    }

    fn on_find_next(&mut self, _: &FindNext, _window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open {
            self.next_match(cx);
        }
    }

    fn on_find_previous(&mut self, _: &FindPrevious, _window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open {
            self.prev_match(cx);
        }
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let trim = cx.global::<AppThemeState>().settings.trim_trailing_whitespace;
        if let Some(text) = self.session.read(cx).engine.selection_text_formatted(trim) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let engine = &self.session.read(cx).engine;
        let mode = engine.mode();
        let confirm = cx.global::<AppThemeState>().settings.confirm_multiline_paste;
        if !needs_paste_confirmation(&text, mode, confirm) {
            self.paste_text(&text, mode, cx);
            return;
        }

        let target = Arc::downgrade(engine);
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            "Paste text containing line breaks?",
            Some(&format!(
                "This terminal may run pasted commands immediately.\n\nPreview: {}",
                paste_preview(&text)
            )),
            &[
                gpui::PromptButton::cancel("Cancel"),
                gpui::PromptButton::new("Paste"),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(1) = answer.await {
                let _ = this.update(cx, |view, cx| {
                    // Never redirect a pending paste into a restarted session.
                    let engine = &view.session.read(cx).engine;
                    if target.ptr_eq(&Arc::downgrade(engine)) {
                        view.paste_text(&text, engine.mode(), cx);
                    }
                });
            }
        })
        .detach();
    }

    fn paste_text(&mut self, text: &str, mode: TermMode, cx: &mut Context<Self>) {
        let engine = &self.session.read(cx).engine;
        if cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input {
            engine.scroll_to_bottom();
        }
        engine.clear_selection();
        engine.write_bytes(&encode_paste(text, mode));
        if !mode.contains(TermMode::ALT_SCREEN) {
            if text.contains(['\r', '\n']) {
                self.typed_line = None;
            } else if let Some(buf) = &mut self.typed_line {
                buf.push_str(text);
            }
        }
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn select_all_buffer(&mut self, cx: &mut Context<Self>) {
        self.session.read(cx).engine.select_all();
        cx.notify();
    }

    fn clear_scrollback_buffer(&mut self, cx: &mut Context<Self>) {
        self.session.read(cx).engine.clear_scrollback();
        if self.find_open {
            self.schedule_search(cx);
        }
        cx.notify();
    }

    fn open_link_target(&mut self, target: TerminalLinkTarget, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.session.read(cx).engine);
        match target {
            TerminalLinkTarget::Url(url) => {
                cx.emit(TerminalViewEvent::OpenUrl(url));
            }
            TerminalLinkTarget::FileLine { path, line } => {
                let resolved = if Path::new(&path).is_absolute() {
                    PathBuf::from(path)
                } else {
                    engine.cwd().join(path)
                };
                cx.emit(TerminalViewEvent::OpenFileAtLine {
                    path: resolved,
                    line,
                });
            }
        }
    }

    fn open_context_menu(
        &mut self,
        position: Point<Pixels>,
        link_target: Option<TerminalLinkTarget>,
        has_selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items: Vec<Item> = Vec::with_capacity(8);
        let mut actions: Vec<Option<TerminalContextAction>> = Vec::with_capacity(8);

        if let Some(target) = link_target {
            let link_icon: bicons::Icon = match &target {
                TerminalLinkTarget::Url(_) => glyph::ExternalLink.into(),
                TerminalLinkTarget::FileLine { .. } => glyph::FileCode.into(),
            };
            items.push(Item::action("Open Link").with_icon(link_icon));
            actions.push(Some(TerminalContextAction::OpenLink(target)));
            items.push(Item::Separator);
            actions.push(None);
        }

        if has_selection {
            items.push(
                Item::action("Copy")
                    .with_icon(glyph::Copy)
                    .with_keystroke("⌘C"),
            );
            actions.push(Some(TerminalContextAction::Copy));
        }

        items.push(
            Item::action("Paste")
                .with_icon(glyph::ClipboardPaste)
                .with_keystroke("⌘V"),
        );
        actions.push(Some(TerminalContextAction::Paste));

        items.push(
            Item::action("Select All")
                .with_icon(glyph::SquareCheck)
                .with_keystroke("⌘A"),
        );
        actions.push(Some(TerminalContextAction::SelectAll));

        items.push(Item::Separator);
        actions.push(None);

        items.push(
            Item::action("Find…")
                .with_icon(glyph::Search)
                .with_keystroke("⌘F"),
        );
        actions.push(Some(TerminalContextAction::Find));

        items.push(
            Item::action("Clear Scrollback")
                .with_icon(glyph::Trash)
                .with_keystroke("⌘⇧K"),
        );
        actions.push(Some(TerminalContextAction::ClearScrollback));

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, path, window, cx| {
                let Some(&idx) = path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    TerminalContextAction::OpenLink(target) => view.open_link_target(target, cx),
                    TerminalContextAction::Copy => view.copy_selection(cx),
                    TerminalContextAction::Paste => view.paste_clipboard(window, cx),
                    TerminalContextAction::SelectAll => view.select_all_buffer(cx),
                    TerminalContextAction::Find => view.open_find(window, cx),
                    TerminalContextAction::ClearScrollback => view.clear_scrollback_buffer(cx),
                }
            },
            window,
            cx,
        );
    }

    fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(window, cx);
    }

    fn on_select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        self.select_all_buffer(cx);
    }

    fn on_clear_scrollback(
        &mut self,
        _: &ClearScrollback,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_scrollback_buffer(cx);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Never leak keystrokes into the PTY when the embedded Find TextInput has focus!
        if !self.focus_handle.is_focused(window) {
            return;
        }

        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform {
            return;
        }

        let option_as_meta = cx.global::<AppThemeState>().settings.option_as_meta;
        let scroll_on_input = cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input;
        let mods = to_core_mods(keystroke.modifiers);
        let engine = Arc::clone(&self.session.read(cx).engine);
        let mode = engine.mode();

        let special = match keystroke.key.as_str() {
            "enter" => Some(KeyInput::Enter),
            "tab" => Some(KeyInput::Tab),
            "backspace" => Some(KeyInput::Backspace),
            "escape" => Some(KeyInput::Escape),
            "up" => Some(KeyInput::Up),
            "down" => Some(KeyInput::Down),
            "left" => Some(KeyInput::Left),
            "right" => Some(KeyInput::Right),
            "home" => Some(KeyInput::Home),
            "end" => Some(KeyInput::End),
            "insert" => Some(KeyInput::Insert),
            "delete" => Some(KeyInput::Delete),
            "pageup" => Some(KeyInput::PageUp),
            "pagedown" => Some(KeyInput::PageDown),
            "space" if mods.ctrl || (mods.alt && option_as_meta) => Some(KeyInput::Space),
            key if key.starts_with('f') && key.len() <= 3 => key[1..]
                .parse::<u8>()
                .ok()
                .filter(|&num| (1..=12).contains(&num))
                .map(KeyInput::F),
            _ => None,
        };

        if let Some(key_input) = special {
            // Local scrollback navigation keys on primary screen (never leak garbage escapes to shell).
            if !mode.contains(TermMode::ALT_SCREEN) && mods.shift && !mods.ctrl && !mods.alt {
                let handled_scroll = match key_input {
                    KeyInput::PageUp => {
                        let page_rows = self.metrics.lock().rows.max(1) as i32;
                        engine.scroll_display(page_rows);
                        true
                    }
                    KeyInput::PageDown => {
                        let page_rows = self.metrics.lock().rows.max(1) as i32;
                        engine.scroll_display(-page_rows);
                        true
                    }
                    KeyInput::Home => {
                        let history = engine.history_size();
                        engine.set_display_offset(history);
                        true
                    }
                    KeyInput::End => {
                        engine.scroll_to_bottom();
                        true
                    }
                    _ => false,
                };
                if handled_scroll {
                    self.scroll_pixel_accum = 0.0;
                    self.hovered_link = None;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }

            // Intercept clean interactive coding agent commands (`claude`, `agy`, `codex`, `gemini`)
            // on primary screen Enter so they seamlessly launch the native Agent GUI in this pane
            // when `native_program_surfaces` is enabled. When disabled, let them run directly in
            // the normal terminal cell grid.
            if key_input == KeyInput::Enter
                && !mods.ctrl
                && !mods.alt
                && !mods.shift
                && !mode.contains(TermMode::ALT_SCREEN)
            {
                let native_program_surfaces = cx
                    .global::<AppThemeState>()
                    .settings
                    .native_program_surfaces;
                let before_cursor = engine.cursor_line_before_cursor();
                let full_line = engine.cursor_line_text();
                let typed = self.typed_line.take();
                self.typed_line = Some(String::new());

                if native_program_surfaces {
                    let detected = typed
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .filter(|s| before_cursor.ends_with(s) || full_line.ends_with(s))
                        .and_then(parse_raw_agent_command)
                        .or_else(|| parse_agent_shell_command(&before_cursor))
                        .or_else(|| parse_agent_shell_command(&full_line));

                    if let Some(cmd) = detected {
                        // Clear the current shell input line so the underlying shell stays clean
                        engine.write_bytes(b"\x15\x0b");
                        cx.emit(TerminalViewEvent::LaunchAgent {
                            pane_id: self.pane_id,
                            backend: cmd.backend,
                            initial_prompt: cmd.initial_prompt,
                        });
                        cx.stop_propagation();
                        return;
                    }
                }
            } else if !mode.contains(TermMode::ALT_SCREEN) {
                match key_input {
                    KeyInput::Backspace => {
                        if let Some(buf) = &mut self.typed_line {
                            buf.pop();
                        }
                    }
                    KeyInput::Enter => {
                        self.typed_line = Some(String::new());
                    }
                    KeyInput::Tab
                    | KeyInput::Up
                    | KeyInput::Down
                    | KeyInput::Left
                    | KeyInput::Right
                    | KeyInput::Home
                    | KeyInput::End
                    | KeyInput::Delete => {
                        self.typed_line = None;
                    }
                    _ => {}
                }
            }

            if let Some(bytes) = encode_key(key_input, mods, mode, option_as_meta) {
                if scroll_on_input {
                    engine.scroll_to_bottom();
                }
                engine.clear_selection();
                engine.write_bytes(&bytes);
                self.reset_cursor_blink(cx);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }

        // Ctrl+<char> or Option-as-Meta+<char>
        if mods.ctrl || (mods.alt && option_as_meta) {
            let ch = keystroke
                .key
                .chars()
                .next()
                .filter(|_| keystroke.key.chars().count() == 1)
                .or_else(|| keystroke.key_char.as_deref().and_then(|s| s.chars().next()));
            if let Some(c) = ch
                && let Some(bytes) = encode_key(KeyInput::Char(c), mods, mode, option_as_meta)
            {
                if mods.ctrl && matches!(c.to_ascii_lowercase(), 'c' | 'u' | 'd' | 'l') {
                    self.typed_line = Some(String::new());
                } else if mods.ctrl && matches!(c.to_ascii_lowercase(), 'w' | 'k' | 'a' | 'e' | 'r') {
                    self.typed_line = None;
                }
                if scroll_on_input {
                    engine.scroll_to_bottom();
                }
                engine.clear_selection();
                engine.write_bytes(&bytes);
                self.reset_cursor_blink(cx);
                cx.notify();
            }
            // Always stop propagation on Ctrl chords so unmapped combos (e.g. Ctrl+1)
            // never fall through to macOS IME and emit stray literal characters.
            if mods.ctrl || (mods.alt && option_as_meta && ch.is_some()) {
                cx.stop_propagation();
            }
        }
    }

    fn grid_point_from_window(
        &self,
        pos: Point<Pixels>,
        display_offset: usize,
    ) -> (
        alacritty_terminal::index::Point,
        alacritty_terminal::index::Side,
        usize,
        usize,
    ) {
        let metrics = *self.metrics.lock();
        let rel_x = f32::from(pos.x) - f32::from(metrics.content_origin.x);
        let rel_y = f32::from(pos.y) - f32::from(metrics.content_origin.y);
        let (pt, side) = pixel_to_grid_point(
            rel_x,
            rel_y,
            f32::from(metrics.cell_width),
            f32::from(metrics.line_height),
            metrics.rows,
            metrics.cols,
            display_offset,
        );
        let col = pt.column.0;
        let row = (pt.line.0 + display_offset as i32)
            .clamp(0, metrics.rows.saturating_sub(1) as i32) as usize;
        (pt, side, col, row)
    }

    fn handle_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_composer_completions();
        window.focus(&self.focus_handle, cx);
        cx.emit(TerminalViewEvent::Focused(self.pane_id));

        let engine = Arc::clone(&self.session.read(cx).engine);
        let mode = engine.mode();
        let mods = to_core_mods(event.modifiers);
        let display_offset = engine.display_offset();
        let (pt, side, col, row) = self.grid_point_from_window(event.position, display_offset);

        // Cmd+Click opens clickable URLs or `file:line` targets even inside TUI/tmux apps.
        if event.button == MouseButton::Left
            && event.modifiers.platform
            && !event.modifiers.shift
            && let Some((line_text, char_col)) = engine.viewport_line_and_char_col(row, col)
            && let Some(target) = extract_terminal_link_at_col(&line_text, char_col)
        {
            if self.hovered_link.take().is_some() {
                cx.notify();
            }
            self.open_link_target(target, cx);
            cx.stop_propagation();
            return;
        }

        // Mouse reporting to TUI apps unless Shift is held (preserves right-click inside vim/tmux/htop!)
        if should_report_mouse(mode, mods)
            && let Some(btn) = to_core_mouse_button(event.button)
            && let Some(bytes) = encode_mouse(MouseAction::Press, btn, col, row, mods, mode)
        {
            engine.write_bytes(&bytes);
            return;
        }

        // Native Bezel right-click context menu when TUI mouse reporting is inactive or Shift is held
        if event.button == MouseButton::Right {
            let link_target = engine
                .viewport_line_and_char_col(row, col)
                .and_then(|(line_text, char_col)| {
                    extract_terminal_link_at_col(&line_text, char_col)
                });
            let has_selection = engine.selection_text().is_some();
            self.open_context_menu(event.position, link_target, has_selection, window, cx);
            cx.stop_propagation();
            return;
        }

        if event.button != MouseButton::Left {
            return;
        }

        if event.modifiers.shift {
            engine.extend_selection(pt, side);
        } else {
            let sel_type = if event.modifiers.alt {
                SelectionType::Block
            } else {
                match event.click_count {
                    2 => SelectionType::Semantic,
                    3.. => SelectionType::Lines,
                    _ => SelectionType::Simple,
                }
            };
            engine.start_selection(sel_type, pt, side);
        }

        self.dragging_selection = true;
        self.last_drag_position = event.position;
        self.hovered_link = None;
        cx.notify();
    }

    fn handle_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.modifiers.platform && self.hovered_link.take().is_some() {
            cx.notify();
        }
    }

    fn handle_hover_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Skip link preview & TUI mouse reporting while a GPUI drag (pane/split/sidebar) or local selection is active.
        if self.dragging_selection || self.dragging_scrollbar || cx.has_active_drag() {
            if self.hovered_link.take().is_some() {
                cx.notify();
            }
            return;
        }

        let engine = Arc::clone(&self.session.read(cx).engine);
        let display_offset = engine.display_offset();
        let (_, _, col, row) = self.grid_point_from_window(event.position, display_offset);
        let metrics = *self.metrics.lock();

        // Track pointer proximity to the right edge so the transient overlay scrollbar fades in cleanly.
        let scrollbar_visibility = cx.global::<AppThemeState>().settings.scrollbar_visibility;
        let near_right_edge = scrollbar_visibility == ScrollbarVisibility::Automatic
            && metrics.pane_right_x > px(0.0)
            && f32::from(event.position.x) >= f32::from(metrics.pane_right_x) - 22.0
            && f32::from(event.position.x) <= f32::from(metrics.pane_right_x)
            && f32::from(event.position.y) >= f32::from(metrics.content_origin.y) - 16.0
            && f32::from(event.position.y)
                <= f32::from(metrics.content_origin.y + metrics.content_size.height) + 16.0;
        let mut notify_needed = false;
        if self.scrollbar_edge_hovered != near_right_edge {
            self.scrollbar_edge_hovered = near_right_edge;
            notify_needed = true;
        }

        // Live Cmd+Hover link preview: underline URLs and `file:line` targets with PointingHand cursor.
        let next_link = if event.modifiers.platform && !event.modifiers.shift {
            let in_content = f32::from(event.position.x) >= f32::from(metrics.content_origin.x)
                && f32::from(event.position.x)
                    <= f32::from(metrics.content_origin.x + metrics.content_size.width)
                && f32::from(event.position.y) >= f32::from(metrics.content_origin.y)
                && f32::from(event.position.y)
                    <= f32::from(metrics.content_origin.y + metrics.content_size.height);
            if in_content {
                hovered_link_at(&engine, row, col, metrics.cols)
            } else {
                None
            }
        } else {
            None
        };
        if self.hovered_link != next_link {
            self.hovered_link = next_link;
            notify_needed = true;
        }
        if notify_needed {
            cx.notify();
        }

        let mode = engine.mode();
        let mods = to_core_mods(event.modifiers);
        if !should_report_mouse(mode, mods) {
            return;
        }

        let (action, btn) = match event.pressed_button.and_then(to_core_mouse_button) {
            Some(b) => (MouseAction::Drag, b),
            None => (MouseAction::Move, CoreMouseButton::Left),
        };
        if let Some(bytes) = encode_mouse(action, btn, col, row, mods, mode) {
            engine.write_bytes(&bytes);
        }
    }

    /// Invoked from window-level mouse move so dragging selection works smoothly outside pane bounds.
    pub fn handle_selection_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging_selection {
            return;
        }
        let engine = Arc::clone(&self.session.read(cx).engine);
        let display_offset = engine.display_offset();
        self.last_drag_position = event.position;
        let (pt, side, _, _) = self.grid_point_from_window(event.position, display_offset);
        engine.update_selection(pt, side);
        cx.notify();

        let metrics = *self.metrics.lock();
        let top_y = f32::from(metrics.content_origin.y);
        let bottom_y = top_y + f32::from(metrics.content_size.height);
        let delta = auto_scroll_delta(
            f32::from(self.last_drag_position.y),
            top_y,
            bottom_y,
            f32::from(metrics.line_height),
        );

        if delta != 0 && self.auto_scroll_task.is_none() {
            self.auto_scroll_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(32))
                        .await;
                    let keep_going = this.update(cx, |view, cx| {
                        if !view.dragging_selection {
                            view.auto_scroll_task = None;
                            return false;
                        }
                        let metrics = *view.metrics.lock();
                        let top = f32::from(metrics.content_origin.y);
                        let bottom = top + f32::from(metrics.content_size.height);
                        let delta = auto_scroll_delta(
                            f32::from(view.last_drag_position.y),
                            top,
                            bottom,
                            f32::from(metrics.line_height),
                        );
                        if delta == 0 {
                            view.auto_scroll_task = None;
                            return false;
                        }
                        let engine = Arc::clone(&view.session.read(cx).engine);
                        engine.scroll_display(delta);
                        let offset = engine.display_offset();
                        let (pt, side, _, _) =
                            view.grid_point_from_window(view.last_drag_position, offset);
                        engine.update_selection(pt, side);
                        cx.notify();
                        true
                    });
                    if !matches!(keep_going, Ok(true)) {
                        break;
                    }
                }
            }));
        } else if delta == 0 {
            self.auto_scroll_task = None;
        }
    }

    fn handle_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hovered_link.take().is_some() {
            cx.notify();
        }
        if self.dragging_selection || self.dragging_scrollbar || cx.has_active_drag() {
            return;
        }
        let engine = Arc::clone(&self.session.read(cx).engine);
        let mode = engine.mode();
        let mods = to_core_mods(event.modifiers);

        if should_report_mouse(mode, mods) {
            let display_offset = engine.display_offset();
            let (_, _, col, row) = self.grid_point_from_window(event.position, display_offset);
            if let Some(btn) = to_core_mouse_button(event.button)
                && let Some(bytes) = encode_mouse(MouseAction::Release, btn, col, row, mods, mode)
            {
                engine.write_bytes(&bytes);
            }
        }
    }

    /// Window-level mouse-up handler finalizing selection or scrollbar drags even outside pane bounds.
    pub fn finish_active_drags(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if self.hovered_link.take().is_some() {
            changed = true;
        }
        if self.dragging_scrollbar {
            self.dragging_scrollbar = false;
            changed = true;
        }
        if self.dragging_selection {
            self.dragging_selection = false;
            self.auto_scroll_task = None;
            let settings = &cx.global::<AppThemeState>().settings;
            let copy_on_select = settings.copy_on_select;
            let trim = settings.trim_trailing_whitespace;
            if copy_on_select
                && let Some(text) = self.session.read(cx).engine.selection_text_formatted(trim)
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn handle_scroll_wheel(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let metrics = *self.metrics.lock();
        let line_height = f32::from(metrics.line_height).max(12.0);
        let (multiplier, scroll_speed_percent, smooth_scrolling, elastic_overscroll) = {
            let settings = &cx.global::<AppThemeState>().settings;
            (
                settings.scroll_multiplier,
                settings.scroll_speed_percent,
                settings.smooth_scrolling,
                settings.elastic_overscroll,
            )
        };
        let lines_delta = compute_scroll_lines_delta(
            event.delta,
            &mut self.scroll_pixel_accum,
            line_height,
            multiplier,
            scroll_speed_percent,
            smooth_scrolling,
        );

        if lines_delta == 0 {
            return;
        }

        let engine = Arc::clone(&self.session.read(cx).engine);
        let mode = engine.mode();
        let mods = to_core_mods(event.modifiers);
        let display_offset = engine.display_offset();
        let history_size = engine.history_size();
        let (_, _, col, row) = self.grid_point_from_window(event.position, display_offset);

        let wheel_btn = if lines_delta > 0 {
            CoreMouseButton::WheelUp
        } else {
            CoreMouseButton::WheelDown
        };

        if let Some(bytes) = encode_mouse(MouseAction::Press, wheel_btn, col, row, mods, mode) {
            let count = lines_delta.unsigned_abs().min(6);
            for _ in 0..count {
                engine.write_bytes(&bytes);
            }
            return;
        }

        self.hovered_link = None;
        let next_overscroll = compute_overscroll_offset(
            self.overscroll_px,
            lines_delta,
            display_offset,
            history_size,
            elastic_overscroll && !mode.contains(TermMode::ALT_SCREEN),
        );
        if next_overscroll.abs() > 0.01 {
            self.overscroll_px = next_overscroll;
            self.trigger_overscroll_reset(cx);
        } else if self.overscroll_px != 0.0 {
            self.overscroll_px = 0.0;
            self.overscroll_reset_task = None;
        }
        engine.scroll_display(lines_delta);
        cx.notify();
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.marked_text.as_ref().map(|s| s.to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self
            .marked_text
            .as_deref()
            .map(|s| s.encode_utf16().count())
            .unwrap_or(0);
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_text
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| 0..s.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_text.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if text.is_empty() {
            cx.notify();
            return;
        }
        let scroll_on_input = cx.global::<AppThemeState>().settings.scroll_to_bottom_on_input;
        let engine = Arc::clone(&self.session.read(cx).engine);
        if scroll_on_input {
            engine.scroll_to_bottom();
        }
        engine.clear_selection();
        engine.write_bytes(text.as_bytes());
        if !engine.mode().contains(TermMode::ALT_SCREEN) {
            if text.contains('\n') || text.contains('\r') {
                self.typed_line = Some(String::new());
            } else if let Some(buf) = &mut self.typed_line {
                buf.push_str(text);
            }
        }
        self.reset_cursor_blink(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = if new_text.is_empty() {
            None
        } else {
            Some(SharedString::from(new_text.to_string()))
        };
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let metrics = *self.metrics.lock();
        let (col, row) = self.session.read(cx).engine.cursor_viewport_pos();
        let x = metrics.content_origin.x + metrics.cell_width * (col as f32);
        let y = metrics.content_origin.y + metrics.line_height * (row as f32);
        Some(Bounds::new(
            gpui::point(
                x.max(element_bounds.origin.x),
                y.max(element_bounds.origin.y),
            ),
            gpui::size(metrics.cell_width, metrics.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}

impl TerminalView {
    fn render_composer_completions_popover(
        &self,
        pane_key: u64,
        pane_width: f32,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zoom = crate::theme::app_zoom();
        let menu_w = if pane_width > 0.0 {
            gpui::px((pane_width - 32.0 * zoom).clamp(240.0 * zoom, 440.0 * zoom))
        } else {
            px(380.0)
        };
        let active_idx = self
            .composer_completion_idx
            .min(self.composer_completions.len().saturating_sub(1));

        let rows: Vec<AnyElement> = self
            .composer_completions
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_selected = idx == active_idx;
                let (badge_bg, badge_fg): (Hsla, Hsla) = match item.kind {
                    TerminalCompletionKind::History => (bt.accent.opacity(0.16), bt.accent),
                    TerminalCompletionKind::Path => (bt.warning.opacity(0.16), bt.warning),
                    TerminalCompletionKind::Builtin => (bt.success.opacity(0.16), bt.success),
                };
                let hover_bg = if is_selected {
                    bt.accent.opacity(0.20)
                } else {
                    bt.element_hover
                };
                let row_id = pane_key.wrapping_mul(31).wrapping_add(idx as u64);
                div()
                    .id(("term-ac-row", row_id))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(if is_selected {
                        bt.accent.opacity(0.14)
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.accept_composer_completion(idx, window, cx);
                            cx.stop_propagation();
                        }),
                    )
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
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(badge_bg)
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(badge_fg)
                                    .child(completion_kind_badge(item.kind)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.5))
                                    .text_color(bt.text)
                                    .child(item.label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(bt.font_sans.clone())
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .whitespace_nowrap()
                            .child(item.detail.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        let card = popover::popover_card(bt)
            .id(("term-ac-card", pane_key))
            .w(menu_w)
            .p(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(7.0))
                    .py(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family(bt.font_sans.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_faint)
                            .child("Completions"),
                    )
                    .child(
                        div()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(9.5))
                            .text_color(bt.text_faint)
                            .child("Tab accept · ↑↓ select · Esc"),
                    ),
            )
            .children(rows);

        popover::anchored_menu_above(
            SharedString::from(format!("terminal-composer-ac-{pane_key}")),
            card.into_any_element(),
            None,
        )
    }

    fn render_ide_composer(
        &self,
        pane_width: f32,
        cwd: &Path,
        blocks_summary: (usize, Option<TerminalBlockSummary>),
        composer_focused: bool,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (blocks_count, last_block) = blocks_summary;
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let zoom = crate::theme::app_zoom();
        let show_cwd_pill = pane_width == 0.0 || pane_width >= 430.0 * zoom;
        let show_status_pill = pane_width == 0.0 || pane_width >= 540.0 * zoom;
        let compact_controls = pane_width > 0.0 && pane_width < 460.0 * zoom;
        let has_input = !self.composer_input.read(cx).value().trim().is_empty();
        let show_completions = self.composer_completions_open
            && !self.composer_completions.is_empty()
            && composer_focused;

        let last_block_pill: Option<AnyElement> = if show_status_pill {
            last_block.map(|last| {
                let (dot_color, label, bg_color) = if last.is_running {
                    (
                        bt.accent,
                        "Running…".to_string(),
                        bt.accent.opacity(0.12),
                    )
                } else if last.exit_code == Some(0) {
                    let dur = last
                        .duration_ms
                        .map(|ms| format!(" · {}", format_block_duration(ms)))
                        .unwrap_or_default();
                    (
                        bt.success,
                        format!("✓ 0{dur}"),
                        bt.success.opacity(0.12),
                    )
                } else if let Some(code) = last.exit_code {
                    let dur = last
                        .duration_ms
                        .map(|ms| format!(" · {}", format_block_duration(ms)))
                        .unwrap_or_default();
                    (
                        bt.danger,
                        format!("✗ {code}{dur}"),
                        bt.danger.opacity(0.12),
                    )
                } else {
                    (
                        bt.text_muted,
                        "Done".to_string(),
                        bt.surface_raised,
                    )
                };
                let hover_bg = bt.element_hover;
                div()
                    .id(("term-composer-last-status", pane_key))
                    .flex_none()
                    .px(px(6.0))
                    .py(px(2.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bg_color)
                    .hover(move |s| s.bg(hover_bg))
                    .cursor_pointer()
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(dot_color)
                    .whitespace_nowrap()
                    .tooltip(|window, cx| {
                        Tooltip::text("Inspect recent command blocks", window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_blocks_drawer(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(label)
                    .into_any_element()
            })
        } else {
            None
        };

        let blocks_label = if compact_controls {
            blocks_count.to_string()
        } else {
            format!("Blocks ({blocks_count})")
        };

        let blocks_pill = terminal_hud_pill(
            ("term-blocks-toggle", pane_key),
            glyph::Layers,
            blocks_label,
            self.blocks_drawer_open,
            bt,
        )
        .tooltip(|window, cx| Tooltip::text("Toggle Structured Command Blocks", window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_blocks_drawer(window, cx);
            cx.stop_propagation();
        }));

        let composer_hide_btn = terminal_icon_btn(
            ("term-composer-hide", pane_key),
            glyph::PanelBottom,
            px(13.0),
            bt,
        )
        .tooltip(|window, cx| Tooltip::text("Hide IDE Command Composer", window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_composer_visible(window, cx);
            cx.stop_propagation();
        }));

        let run_hover = if has_input {
            bt.accent.opacity(0.24)
        } else {
            bt.element_hover
        };
        let run_btn = div()
            .id(("term-composer-run", pane_key))
            .flex_none()
            .size(px(24.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(if has_input {
                bt.accent.opacity(0.16)
            } else {
                gpui::transparent_black()
            })
            .hover(move |s| s.bg(run_hover))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .tooltip(|window, cx| Tooltip::text("Run Command (↵)", window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.submit_composer_command(window, cx);
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(glyph::Play)
                    .size(px(11.5))
                    .text_color(if has_input { bt.accent } else { bt.text_faint }),
            );

        let completions_popover = if show_completions {
            Some(self.render_composer_completions_popover(pane_key, pane_width, bt, cx))
        } else {
            None
        };

        div()
            .key_context("TerminalComposer")
            .relative()
            .flex_none()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .bg(bt.surface)
            .border_t_1()
            .border_color(if composer_focused {
                bt.accent.opacity(0.42)
            } else {
                bt.border_faint
            })
            .font_family(bt.font_sans.clone())
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && event.keystroke.key.eq_ignore_ascii_case("c")
                {
                    this.send_ctrl_c_from_composer(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if composer_focused {
                                        bt.accent
                                    } else {
                                        bt.text_muted
                                    })
                                    .child("❯"),
                            )
                            .when(show_cwd_pill, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .max_w(px(136.0))
                                        .px(px(6.0))
                                        .py(px(2.5))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.surface_raised)
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .truncate()
                                        .child(short_cwd_badge(cwd)),
                                )
                            })
                            .when_some(last_block_pill, |el, pill| el.child(pill)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(110.0))
                            .child(
                                div()
                                    .id(("term-composer-field", pane_key))
                                    .w_full()
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .bg(bt.input_bg)
                                    .border_1()
                                    .border_color(if composer_focused {
                                        bt.accent.opacity(0.55)
                                    } else {
                                        bt.border_faint
                                    })
                                    .flex()
                                    .items_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.composer_input.update(cx, |input, cx| {
                                                input.focus(window, cx);
                                            });
                                            cx.emit(TerminalViewEvent::Focused(this.pane_id));
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(self.composer_input.clone()),
                            )
                            .when_some(completions_popover, |el, pop| el.child(pop)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(run_btn)
                            .child(blocks_pill)
                            .child(composer_hide_btn),
                    ),
            )
            .into_any_element()
    }

    fn render_collapsed_hud_pills(
        &self,
        pane_key: u64,
        display_offset: usize,
        blocks_count: usize,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let blocks_pill = terminal_hud_pill(
            ("term-collapsed-blocks-toggle", pane_key),
            glyph::Layers,
            format!("Blocks ({blocks_count})"),
            self.blocks_drawer_open,
            bt,
        )
        .tooltip(|window, cx| Tooltip::text("Toggle Structured Command Blocks", window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_blocks_drawer(window, cx);
            cx.stop_propagation();
        }));

        let composer_pill = terminal_hud_pill(
            ("term-collapsed-composer-toggle", pane_key),
            glyph::PanelBottom,
            "Composer".to_string(),
            false,
            bt,
        )
        .tooltip(|window, cx| Tooltip::text("Show IDE Command Composer", window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_composer_visible(window, cx);
            cx.stop_propagation();
        }));

        div()
            .absolute()
            .bottom(if display_offset > 0 {
                px(44.0)
            } else {
                px(10.0)
            })
            .right(px(14.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .p(px(3.0))
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bt.surface_overlay)
            .border_1()
            .border_color(bt.border)
            .shadow(surface_shadows())
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(blocks_pill)
            .child(composer_pill)
            .into_any_element()
    }

    fn render_blocks_drawer(
        &self,
        pane_key: u64,
        side_docked: bool,
        blocks: &[TerminalBlockSnapshot],
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let filter_query = self.blocks_filter_input.read(cx).value().to_string();
        let filter_trimmed = filter_query.trim();
        let filter_lower = filter_trimmed.to_lowercase();

        let mut cards: Vec<AnyElement> = Vec::with_capacity(blocks.len());
        for block in blocks.iter().rev() {
            if !block.is_running
                && block.command.trim().is_empty()
                && block.output.trim().is_empty()
            {
                continue;
            }
            let filtered_output = filter_block_output(&block.output, &filter_query);
            let cmd_matches = filter_lower.is_empty()
                || block.command.to_lowercase().contains(&filter_lower);
            if !filter_trimmed.is_empty() && filtered_output.is_empty() && !cmd_matches {
                continue;
            }

            let block_id = block.id;
            let cmd_for_copy = block.command.clone();
            let cmd_for_rerun = block.command.clone();
            let out_for_copy = filtered_output.clone();
            let full_for_copy = format_block_for_copy(block);

            let (status_bg, status_fg, status_label) = if block.is_running {
                (bt.accent.opacity(0.14), bt.accent, "Running…".to_string())
            } else if block.exit_code == Some(0) {
                (bt.success.opacity(0.14), bt.success, "✓ 0".to_string())
            } else if let Some(code) = block.exit_code {
                (bt.danger.opacity(0.14), bt.danger, format!("✗ {code}"))
            } else {
                (bt.surface_raised, bt.text_muted, "Done".to_string())
            };

            let card_border = if block.is_running {
                bt.accent.opacity(0.45)
            } else if block.exit_code.is_some_and(|c| c != 0) {
                bt.danger.opacity(0.35)
            } else {
                bt.border_faint
            };

            let duration_pill = block.duration_ms.map(|ms| {
                div()
                    .flex_none()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(bt.surface_raised)
                    .font_family(bt.font_mono.clone())
                    .text_size(px(10.0))
                    .text_color(bt.text_faint)
                    .whitespace_nowrap()
                    .child(format_block_duration(ms))
            });

            let (preview_text, hidden_lines) = truncate_block_output_preview(&filtered_output, 12, 1400);
            let copied_cmd = self.copied_block_feedback == Some((block_id, "cmd"));
            let copied_out = self.copied_block_feedback == Some((block_id, "out"));
            let copied_blk = self.copied_block_feedback == Some((block_id, "block"));

            let action_key = pane_key.wrapping_mul(131).wrapping_add(block_id);
            let copy_cmd_btn = block_action_btn(
                ("blk-copy-cmd", action_key),
                if copied_cmd { glyph::Check } else { glyph::Copy },
                if copied_cmd { "Copied" } else { "Copy Cmd" },
                false,
                bt,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(cmd_for_copy.clone()));
                this.flash_block_copied(block_id, "cmd", cx);
                cx.stop_propagation();
            }));

            let copy_out_btn = block_action_btn(
                ("blk-copy-out", action_key),
                if copied_out { glyph::Check } else { glyph::FileText },
                if copied_out { "Copied" } else { "Copy Out" },
                false,
                bt,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(out_for_copy.clone()));
                this.flash_block_copied(block_id, "out", cx);
                cx.stop_propagation();
            }));

            let copy_block_btn = block_action_btn(
                ("blk-copy-all", action_key),
                if copied_blk { glyph::Check } else { glyph::CopyPlus },
                if copied_blk { "Copied" } else { "Copy Block" },
                false,
                bt,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(full_for_copy.clone()));
                this.flash_block_copied(block_id, "block", cx);
                cx.stop_propagation();
            }));

            let rerun_btn = block_action_btn(
                ("blk-rerun", action_key),
                glyph::Play,
                "Rerun",
                true,
                bt,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !cmd_for_rerun.trim().is_empty() {
                    this.send_command_line(&cmd_for_rerun, cx);
                }
                cx.stop_propagation();
            }));

            let display_cmd = if block.command.trim().is_empty() {
                "(shell command)".to_string()
            } else {
                block.command.clone()
            };

            let card = div()
                .w_full()
                .p(px(8.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.bg)
                .border_1()
                .border_color(card_border)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .truncate()
                                .child(format!("$ {display_cmd}")),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .px(px(5.5))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(status_bg)
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(status_fg)
                                        .whitespace_nowrap()
                                        .child(status_label),
                                )
                                .when_some(duration_pill, |el, pill| el.child(pill)),
                        ),
                )
                .when(!preview_text.is_empty(), |card_el| {
                    card_el.child(
                        div()
                            .w_full()
                            .px(px(7.0))
                            .py(px(5.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface)
                            .border_1()
                            .border_color(bt.border_faint)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .w_full()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child(preview_text),
                            )
                            .when(hidden_lines > 0, |out_el| {
                                out_el.child(
                                    div()
                                        .font_family(bt.font_sans.clone())
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child(format!(
                                            "+{hidden_lines} more lines · use Copy Out for full output"
                                        )),
                                )
                            }),
                    )
                })
                .when(
                    filtered_output.is_empty() && !filter_trimmed.is_empty(),
                    |card_el| {
                        card_el.child(
                            div()
                                .font_family(bt.font_sans.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_faint)
                                .child("Command matched; no output lines match filter."),
                        )
                    },
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .child(copy_cmd_btn)
                        .child(copy_out_btn)
                        .child(copy_block_btn)
                        .child(rerun_btn),
                )
                .into_any_element();

            cards.push(card);
        }

        let empty_state = if cards.is_empty() {
            let msg = if blocks.is_empty() {
                "Run a command to capture structured OSC 133 blocks with exit status, duration, line filtering, and one-click copy or rerun."
                    .to_string()
            } else {
                format!("No command blocks match \"{filter_trimmed}\".")
            };
            Some(
                div()
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.bg)
                    .border_1()
                    .border_color(bt.border_faint)
                    .font_family(bt.font_sans.clone())
                    .text_size(px(11.5))
                    .text_color(bt.text_muted)
                    .child(msg),
            )
        } else {
            None
        };

        let list_content = div()
            .id(("terminal-blocks-list", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when_some(empty_state, |el, empty| el.child(empty))
            .children(cards);

        let blocks_viewport = scroll::Viewport::new(
            SharedString::from(format!("terminal-blocks-vp-{pane_key}")),
            list_content,
            Axis::Vertical,
        )
        .fill()
        .track_scroll(&self.blocks_scroll_handle);

        let clear_filter_btn = if !filter_query.is_empty() {
            Some(
                terminal_icon_btn(
                    ("term-blocks-filter-clear", pane_key),
                    glyph::X,
                    px(11.0),
                    bt,
                )
                .tooltip(|window, cx| Tooltip::text("Clear Filter", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.blocks_filter_input.update(cx, |input, cx| input.clear(cx));
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
        } else {
            None
        };

        div()
            .key_context("TerminalBlocks")
            .flex_none()
            .when(side_docked, |el| {
                el.w(px(336.0))
                    .h_full()
                    .border_l_1()
                    .border_color(bt.border_faint)
            })
            .when(!side_docked, |el| {
                el.w_full()
                    .h(px(230.0))
                    .border_t_1()
                    .border_color(bt.border_faint)
            })
            .bg(bt.surface)
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family(bt.font_sans.clone())
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Layers)
                                    .size(px(13.0))
                                    .text_color(bt.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Command Blocks"),
                            )
                            .child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(999.0))
                                    .bg(bt.surface_raised)
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(bt.text_muted)
                                    .child(blocks.len().to_string()),
                            ),
                    )
                    .child(
                        terminal_icon_btn(
                            ("term-blocks-close", pane_key),
                            glyph::X,
                            px(12.0),
                            bt,
                        )
                        .tooltip(|window, cx| Tooltip::text("Close Blocks Drawer", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_blocks_drawer(window, cx);
                            cx.stop_propagation();
                        })),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        div()
                            .w_full()
                            .h(px(26.0))
                            .px(px(7.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::ListFilter)
                                    .size(px(12.0))
                                    .flex_none()
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(22.0))
                                    .flex()
                                    .items_center()
                                    .child(self.blocks_filter_input.clone()),
                            )
                            .when_some(clear_filter_btn, |el, btn| el.child(btn)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(blocks_viewport),
            )
            .into_any_element()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_cursor_blink(window, cx);
        let bt = crate::theme::bezel_theme(cx);
        let (theme, scrollbar_visibility, elastic_overscroll, composer_setting_enabled) = {
            let state = cx.global::<AppThemeState>();
            (
                state.theme.clone(),
                state.settings.scrollbar_visibility,
                state.settings.elastic_overscroll,
                state.settings.terminal_ide_composer_enabled,
            )
        };
        if !elastic_overscroll && self.overscroll_px != 0.0 {
            self.overscroll_px = 0.0;
            self.overscroll_reset_task = None;
        }
        let engine = Arc::clone(&self.session.read(cx).engine);
        let is_alt_screen = engine.is_alt_screen();
        let display_offset = engine.display_offset();
        let cwd = engine.cwd();
        let overscroll_px = if elastic_overscroll {
            self.overscroll_px
        } else {
            0.0
        };
        let exited = self.session.read(cx).exited;
        let composer_focused = self
            .composer_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let blocks_filter_focused = self
            .blocks_filter_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if is_alt_screen && !self.was_alt_screen {
            self.cancel_composer_completions();
            if composer_focused || blocks_filter_focused {
                window.focus(&self.focus_handle, cx);
            }
        }
        self.was_alt_screen = is_alt_screen;

        let show_composer = should_show_ide_composer(
            composer_setting_enabled,
            self.composer_override,
            is_alt_screen,
            exited.is_some(),
        );
        let show_blocks_drawer = should_show_blocks_drawer(self.blocks_drawer_open, is_alt_screen);
        let show_collapsed_pills = !show_composer && !is_alt_screen && exited.is_none();

        let (blocks_count, last_block_summary) = if show_composer || show_collapsed_pills {
            engine.command_blocks_summary()
        } else {
            (0, None)
        };
        let command_blocks = if show_blocks_drawer {
            engine.recent_command_blocks(30)
        } else {
            Vec::new()
        };

        let is_focused = self.focus_handle.is_focused(window) && window.is_window_active();
        let pane_content_width = f32::from(self.metrics.lock().content_size.width);
        let pane_key = self.pane_id.0.as_u64_pair().0;

        let has_scrollback = engine.history_size() > 0;
        let sb_render = resolve_scrollbar_render(
            scrollbar_visibility,
            has_scrollback,
            display_offset,
            self.dragging_scrollbar,
            self.scrollbar_edge_hovered,
            self.find_open,
        );
        let terminal_element = TerminalElement::new(
            ElementId::Name(SharedString::from(format!("terminal-grid-{}", self.pane_id))),
            engine,
            Arc::clone(&self.metrics),
            theme.clone(),
            bt.clone(),
            self.focus_handle.clone(),
            cx.entity().clone(),
            TerminalOverlayProps {
                is_focused,
                search_matches: self.search_matches.clone(),
                active_match_idx: self.active_match_idx,
                marked_text: self.marked_text.clone(),
                dragging_scrollbar: sb_render.dragging_scrollbar,
                scrollbar_edge_hovered: sb_render.scrollbar_edge_hovered,
                scrollbar_enabled: !sb_render.hide_thumb_colors,
                find_open: self.find_open,
                cursor_blink_on: self.cursor_blink_on,
                hovered_link: self
                    .hovered_link
                    .as_ref()
                    .map(|link| (link.row, link.cols.clone())),
            },
        );

        let find_query_empty = self.find_input.read(cx).value().is_empty();
        let invalid_regex_err = match &self.find_pattern_status {
            FindPatternStatus::InvalidRegex(err) => Some(err.clone()),
            FindPatternStatus::Valid => None,
        };
        let find_no_matches =
            !find_query_empty && invalid_regex_err.is_none() && self.search_matches.is_empty();
        let match_label = if find_query_empty || invalid_regex_err.is_some() {
            String::new()
        } else if self.search_matches.is_empty() {
            "0 / 0".to_string()
        } else {
            format!(
                "{} / {}",
                self.active_match_idx + 1,
                self.search_matches.len()
            )
        };
        let case_active = self.find_case_sensitive;
        let regex_active = self.find_regex;
        let pane_find_max_w = if pane_content_width > 0.0 {
            let zoom = crate::theme::app_zoom();
            gpui::px(
                (pane_content_width + f32::from(theme.pane_padding) * 2.0 - 24.0 * zoom)
                    .clamp(180.0 * zoom, 390.0 * zoom),
            )
        } else {
            px(390.0)
        };
        let zoom = crate::theme::app_zoom();
        let compact_find = f32::from(pane_find_max_w) < 330.0 * zoom;
        let find_input_max_w =
            gpui::px((f32::from(pane_find_max_w) - 210.0 * zoom).clamp(56.0 * zoom, 185.0 * zoom));

        let hovered_link_pill = self.hovered_link.as_ref().map(|link| {
            let max_chars = if pane_content_width > 0.0 {
                ((pane_content_width / 7.5) as usize).clamp(24, 72)
            } else {
                56
            };
            format_link_pill_target(&link.target, &cwd, max_chars)
        });

        let context_menu_el = self.context_menu.render(
            format!("terminal-context-menu-{}", self.pane_id),
            |view| &mut view.context_menu,
            window,
            cx,
        );

        let measured_root_width = self.root_width_px.get();
        let outer_pane_width = if measured_root_width > 1.0 {
            measured_root_width
        } else {
            pane_content_width
        };
        let side_docked_blocks = should_side_dock_blocks(outer_pane_width, zoom);
        let blocks_drawer_el = if show_blocks_drawer {
            Some(self.render_blocks_drawer(
                pane_key,
                side_docked_blocks,
                &command_blocks,
                &bt,
                cx,
            ))
        } else {
            None
        };
        let ide_composer_el = if show_composer {
            Some(self.render_ide_composer(
                outer_pane_width,
                &cwd,
                (blocks_count, last_block_summary),
                composer_focused,
                &bt,
                cx,
            ))
        } else {
            None
        };
        let collapsed_pills_el = if show_collapsed_pills {
            Some(self.render_collapsed_hud_pills(
                pane_key,
                display_offset,
                blocks_count,
                &bt,
                cx,
            ))
        } else {
            None
        };

        let terminal_viewport = div()
            .id(("terminal-viewport", pane_key))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(show_blocks_drawer && side_docked_blocks, |el| el.h_full())
            .when(!(show_blocks_drawer && side_docked_blocks), |el| el.w_full())
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::handle_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::handle_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_hover_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::handle_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::handle_mouse_up))
            .on_scroll(cx.listener(Self::handle_scroll_wheel))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.scrollbar_edge_hovered {
                    this.scrollbar_edge_hovered = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size_full()
                    .relative()
                    .when(overscroll_px.abs() > 0.01, |el| el.top(gpui::px(overscroll_px)))
                    .child(terminal_element),
            )
                    .when(self.bell_flashing, |container| {
                        let flash_radius = if theme.floating_cards {
                            gpui::px((f32::from(theme.pane_radius) - 1.0).max(0.0))
                        } else {
                            gpui::px(0.0)
                        };
                        container.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(flash_radius)
                                .bg(bt.warning.opacity(0.08))
                                .border_1()
                                .border_color(bt.warning.opacity(0.24)),
                        )
                    })
                    .when_some(hovered_link_pill, |container, pill| {
                        let glyph_icon = if pill.is_url {
                            bicons::icon(glyph::ExternalLink)
                        } else {
                            bicons::icon(glyph::FileCode)
                        };
                        container.child(
                            div()
                                .absolute()
                                .bottom(if display_offset > 0 {
                                    px(44.0)
                                } else {
                                    px(12.0)
                                })
                                .left(px(14.0))
                                .max_w(px(
                                    (pane_content_width - 28.0).clamp(180.0, 560.0),
                                ))
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(BezelTheme::button_radius()))
                                .bg(bt.surface_overlay)
                                .border_1()
                                .border_color(bt.border)
                                .shadow(surface_shadows())
                                .child(
                                    glyph_icon
                                        .size(px(12.0))
                                        .flex_shrink_0()
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(bt.text)
                                        .child(pill.label),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family(bt.font_sans.clone())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text_faint)
                                        .whitespace_nowrap()
                                        .child("⌘ Click"),
                                ),
                        )
                    })
                    .when(display_offset > 0, |container| {
                        let scroll_label = if display_offset == 1 {
                            "1 line · Jump to bottom".to_string()
                        } else {
                            format!("{display_offset} lines · Jump to bottom")
                        };
                        container.child(
                            div()
                                .id(("scroll-bottom-pill", pane_key))
                                .absolute()
                                .bottom(px(12.0))
                                .right(px(16.0))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(999.0))
                                .bg(bt.surface_overlay)
                                .border_1()
                                .border_color(bt.border)
                                .shadow(surface_shadows())
                                .hover(|s| {
                                    s.bg(bt.surface_raised_hover)
                                        .border_color(bt.border_strong)
                                })
                                .cursor_pointer()
                                .font_family(bt.font_sans.clone())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.session.read(cx).engine.scroll_to_bottom();
                                    this.scroll_pixel_accum = 0.0;
                                    this.hovered_link = None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::ArrowDown)
                                        .size(px(12.0))
                                        .text_color(bt.text_muted),
                                )
                                .child(scroll_label),
                        )
                    })
                    .when(self.find_open, |container| {
                        let bar_border = if invalid_regex_err.is_some() || find_no_matches {
                            bt.danger.opacity(0.55)
                        } else {
                            bt.border
                        };
                        let search_icon = bicons::icon(glyph::Search)
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(if invalid_regex_err.is_some() {
                                bt.danger
                            } else {
                                bt.text_muted
                            });
                        let status_badge: Option<gpui::AnyElement> =
                            if let Some(err_msg) = invalid_regex_err {
                                let tooltip_msg = err_msg.clone();
                                Some(
                                    div()
                                        .id(("find-regex-err", pane_key))
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(bt.danger.opacity(0.12))
                                        .font_family(bt.font_sans.clone())
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.danger)
                                        .whitespace_nowrap()
                                        .tooltip(move |window, cx| {
                                            Tooltip::text(tooltip_msg.clone(), window, cx)
                                        })
                                        .child("Invalid")
                                        .into_any_element(),
                                )
                            } else if !match_label.is_empty() {
                                Some(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .when(find_no_matches, |d| d.bg(bt.danger.opacity(0.10)))
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if find_no_matches {
                                            bt.danger
                                        } else {
                                            bt.text_muted
                                        })
                                        .whitespace_nowrap()
                                        .child(match_label)
                                        .into_any_element(),
                                )
                            } else {
                                None
                            };
                        let mode_toggles = bt
                            .control_group()
                            .items_center()
                            .self_center()
                            .flex_shrink_0()
                            .child(
                                bt.toggle_group_item("Aa", case_active)
                                    .id(("find-case", pane_key))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .tooltip(|window, cx| Tooltip::text("Match Case", window, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.find_case_sensitive = !this.find_case_sensitive;
                                        this.schedule_search(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                bt.toggle_group_item(".*", regex_active)
                                    .id(("find-regex", pane_key))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(11.0))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Use Regular Expression", window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.find_regex = !this.find_regex;
                                        this.schedule_search(cx);
                                        cx.notify();
                                    })),
                            );
                        let prev_btn = terminal_icon_btn(
                            ("find-prev", pane_key),
                            glyph::ChevronUp,
                            px(13.0),
                            &bt,
                        )
                        .tooltip(|window, cx| Tooltip::text("Previous Match (⇧↵)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prev_match(cx);
                            cx.stop_propagation();
                        }));
                        let next_btn = terminal_icon_btn(
                            ("find-next", pane_key),
                            glyph::ChevronDown,
                            px(13.0),
                            &bt,
                        )
                        .tooltip(|window, cx| Tooltip::text("Next Match (↵)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.next_match(cx);
                            cx.stop_propagation();
                        }));
                        let close_btn = terminal_icon_btn(
                            ("find-close", pane_key),
                            glyph::X,
                            px(12.0),
                            &bt,
                        )
                        .tooltip(|window, cx| Tooltip::text("Close Find (Esc)", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_find(window, cx);
                            cx.stop_propagation();
                        }));

                        let find_card = div()
                            .key_context("TerminalFind")
                            .absolute()
                            .top(px(10.0))
                            .right(px(14.0))
                            .max_w(pane_find_max_w)
                            .when(compact_find, |el| el.w(pane_find_max_w))
                            .overflow_hidden()
                            .px(if compact_find { px(7.0) } else { px(9.0) })
                            .py(px(5.0))
                            .rounded(px(BezelTheme::panel_radius()))
                            .bg(bt.surface_overlay)
                            .border_1()
                            .border_color(bar_border)
                            .shadow(surface_shadows())
                            .font_family(bt.font_sans.clone())
                            .cursor(CursorStyle::Arrow)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .capture_key_down(cx.listener(
                                |this, event: &KeyDownEvent, _, cx| {
                                    if event.keystroke.key == "enter"
                                        && event.keystroke.modifiers.shift
                                        && !event.keystroke.modifiers.platform
                                        && !event.keystroke.modifiers.control
                                        && !event.keystroke.modifiers.alt
                                    {
                                        this.prev_match(cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ));

                        let find_bar = if compact_find {
                            find_card
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(search_icon)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(56.0))
                                                .h(px(22.0))
                                                .child(self.find_input.clone()),
                                        )
                                        .child(close_btn),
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
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(mode_toggles)
                                                .when_some(status_badge, |el, badge| {
                                                    el.child(badge)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .child(prev_btn)
                                                .child(next_btn),
                                        ),
                                )
                        } else {
                            find_card
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(search_icon)
                                .child(
                                    div()
                                        .w(px(148.0))
                                        .min_w(px(56.0))
                                        .max_w(find_input_max_w)
                                        .flex_shrink_1()
                                        .h(px(22.0))
                                        .child(self.find_input.clone()),
                                )
                                .when_some(status_badge, |el, badge| el.child(badge))
                                .child(mode_toggles)
                                .child(prev_btn)
                                .child(next_btn)
                                .child(close_btn)
                        };

                        container.child(deferred(find_bar).with_priority(1))
                    })
                    .when_some(collapsed_pills_el, |container, pills| container.child(pills))
                    .children(context_menu_el);

        let main_area = if let Some(drawer) = blocks_drawer_el {
            if side_docked_blocks {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(terminal_viewport)
                    .child(drawer)
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(terminal_viewport)
                    .child(drawer)
                    .into_any_element()
            }
        } else {
            terminal_viewport.into_any_element()
        };

        let root_width_probe = {
            let root_width_cell = Rc::clone(&self.root_width_px);
            let prev_side_docked = side_docked_blocks;
            let drawer_open = show_blocks_drawer;
            let weak_self = cx.entity().downgrade();
            canvas(
                move |bounds, _window, cx| {
                    let next_w = f32::from(bounds.size.width);
                    let prev_w = root_width_cell.get();
                    if (next_w - prev_w).abs() > 1.0 {
                        root_width_cell.set(next_w);
                        if drawer_open && should_side_dock_blocks(next_w, zoom) != prev_side_docked
                        {
                            let _ = weak_self.update(cx, |_, cx| cx.notify());
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .w_full()
            .h(gpui::px(0.0))
            .flex_none()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_toggle_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_clear_scrollback))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_modifiers_changed(cx.listener(Self::handle_modifiers_changed))
            .child(root_width_probe)
            .child(main_area)
            .when_some(ide_composer_el, |container, composer| {
                container.child(composer)
            })
            .when_some(exited, |container, code| {
                let label = match code {
                    Some(0) => "Process exited (0)".to_string(),
                    Some(c) => format!("Process exited ({c})"),
                    None => "Process exited".to_string(),
                };
                let actions = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new(("restart-pty-btn", pane_key), "Restart Shell")
                            .icon(glyph::RotateCcw)
                            .button_style(ButtonStyle::Secondary)
                            .control_size(ControlSize::Small)
                            .on_press(cx.listener(|this, _, window, cx| {
                                this.restart_session(window, cx);
                            })),
                    )
                    .child(
                        terminal_icon_btn(
                            ("exited-close-pane", pane_key),
                            glyph::X,
                            px(12.0),
                            &bt,
                        )
                        .tooltip(|window, cx| Tooltip::text("Close Pane (⌘W)", window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            cx.emit(TerminalViewEvent::Focused(this.pane_id));
                            window.dispatch_action(Box::new(ClosePane), cx);
                            cx.stop_propagation();
                        })),
                    );

                let is_error = code != Some(0);
                let footer = div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .bg(if is_error {
                        bt.danger.opacity(0.06)
                    } else {
                        bt.surface
                    })
                    .border_t_1()
                    .border_color(if is_error {
                        bt.danger.opacity(0.25)
                    } else {
                        bt.border_faint
                    })
                    .font_family(bt.font_sans.clone())
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when(is_error, |el| {
                                el.child(
                                    bicons::icon(glyph::TriangleAlert)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(bt.danger),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_error {
                                        bt.danger
                                    } else {
                                        bt.text_muted
                                    })
                                    .child(label),
                            ),
                    )
                    .child(actions);

                container.child(footer)
            })
    }
}

fn terminal_icon_btn(
    id: impl Into<ElementId>,
    glyph_icon: impl Into<bicons::Icon>,
    icon_size: Pixels,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = bt.element_hover;
    div()
        .id(id)
        .flex_shrink_0()
        .size(px(22.0))
        .rounded(px(BezelTheme::control_radius()))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(
            bicons::icon(glyph_icon)
                .size(icon_size)
                .text_color(bt.text_muted),
        )
}

fn terminal_hud_pill(
    id: impl Into<ElementId>,
    glyph_icon: impl Into<bicons::Icon>,
    label: String,
    active: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = if active {
        bt.accent.opacity(0.20)
    } else {
        bt.element_hover
    };
    div()
        .id(id)
        .flex_none()
        .h(px(24.0))
        .px(px(7.5))
        .rounded(px(BezelTheme::control_radius()))
        .bg(if active {
            bt.accent.opacity(0.14)
        } else {
            bt.surface_raised
        })
        .border_1()
        .border_color(if active {
            bt.accent.opacity(0.45)
        } else {
            bt.border_faint
        })
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(4.5))
        .font_family(bt.font_sans.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active { bt.accent } else { bt.text_muted })
        .whitespace_nowrap()
        .child(
            bicons::icon(glyph_icon)
                .size(px(11.5))
                .text_color(if active { bt.accent } else { bt.text_muted }),
        )
        .child(label)
}

fn block_action_btn(
    id: impl Into<ElementId>,
    glyph_icon: impl Into<bicons::Icon>,
    label: &'static str,
    accent: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = if accent {
        bt.accent.opacity(0.22)
    } else {
        bt.element_hover
    };
    div()
        .id(id)
        .flex_none()
        .px(px(6.5))
        .py(px(3.0))
        .rounded(px(BezelTheme::control_radius()))
        .bg(if accent {
            bt.accent.opacity(0.12)
        } else {
            bt.surface_raised
        })
        .border_1()
        .border_color(if accent {
            bt.accent.opacity(0.35)
        } else {
            bt.border_faint
        })
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(4.0))
        .font_family(bt.font_sans.clone())
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if accent { bt.accent } else { bt.text_muted })
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            bicons::icon(glyph_icon)
                .size(px(10.5))
                .text_color(if accent { bt.accent } else { bt.text_muted }),
        )
        .child(label)
}

const MAX_COMPOSER_HISTORY: usize = 200;

/// Determines whether the docked IDE bottom command composer should be visible.
/// Always auto-hides in alt-screen mode (e.g. `vim`, `htop`, `less`, `claude`, `omp`)
/// and when the PTY child process has exited.
fn should_show_ide_composer(
    global_enabled: bool,
    pane_override: Option<bool>,
    is_alt_screen: bool,
    is_exited: bool,
) -> bool {
    if is_alt_screen || is_exited {
        return false;
    }
    pane_override.unwrap_or(global_enabled)
}

/// Auto-hides the structured command blocks drawer during alt-screen full-screen TUIs.
fn should_show_blocks_drawer(drawer_open: bool, is_alt_screen: bool) -> bool {
    drawer_open && !is_alt_screen
}

/// Decides whether the blocks drawer docks on the right side vs bottom using the
/// OUTER `TerminalView` width (never the shrunken inner terminal viewport width),
/// eliminating any side<->bottom resize oscillation loop.
fn should_side_dock_blocks(outer_width: f32, zoom: f32) -> bool {
    outer_width == 0.0 || outer_width >= 820.0 * zoom.max(0.5)
}

fn record_composer_history(history: &mut Vec<String>, command: &str) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return;
    }
    if history.last().is_some_and(|last| last == trimmed) {
        return;
    }
    history.push(trimmed.to_string());
    if history.len() > MAX_COMPOSER_HISTORY {
        let excess = history.len() - MAX_COMPOSER_HISTORY;
        history.drain(0..excess);
    }
}

fn cycle_composer_history_up(
    history: &[String],
    cursor: &mut Option<usize>,
    draft: &mut String,
    current_input: &str,
) -> Option<String> {
    if history.is_empty() {
        return None;
    }
    match *cursor {
        None => {
            *draft = current_input.to_string();
            let idx = history.len() - 1;
            *cursor = Some(idx);
            Some(history[idx].clone())
        }
        Some(0) => None,
        Some(idx) => {
            let next = idx - 1;
            *cursor = Some(next);
            Some(history[next].clone())
        }
    }
}

fn cycle_composer_history_down(
    history: &[String],
    cursor: &mut Option<usize>,
    draft: &mut String,
) -> Option<String> {
    let current_idx = (*cursor)?;
    if current_idx + 1 < history.len() {
        let next = current_idx + 1;
        *cursor = Some(next);
        Some(history[next].clone())
    } else {
        *cursor = None;
        Some(std::mem::take(draft))
    }
}

/// Applies a selected completion cleanly to the current composer input.
/// History completions replace the entire command line; Path and Builtin completions replace
/// only the trailing whitespace-delimited token (preserving any preceding command prefix).
fn apply_terminal_completion(current_input: &str, completion: &TerminalCompletion) -> String {
    match completion.kind {
        TerminalCompletionKind::History => completion.insert_text.clone(),
        TerminalCompletionKind::Path | TerminalCompletionKind::Builtin => {
            let prefix = match current_input.rfind(char::is_whitespace) {
                Some(ws_idx) => {
                    let ws_len = current_input[ws_idx..]
                        .chars()
                        .next()
                        .map(char::len_utf8)
                        .unwrap_or(1);
                    &current_input[..ws_idx + ws_len]
                }
                None => "",
            };
            if !prefix.is_empty() && completion.insert_text.starts_with(prefix) {
                completion.insert_text.clone()
            } else {
                format!("{prefix}{}", completion.insert_text)
            }
        }
    }
}

fn completion_kind_badge(kind: TerminalCompletionKind) -> &'static str {
    match kind {
        TerminalCompletionKind::History => "hist",
        TerminalCompletionKind::Path => "path",
        TerminalCompletionKind::Builtin => "cmd",
    }
}

fn short_cwd_badge(cwd: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if cwd == home {
            return "~".to_string();
        }
        if let Ok(rel) = cwd.strip_prefix(&home) {
            let rel_str = rel.display().to_string();
            if rel.components().count() <= 2 {
                return truncate_utf8_tail(&format!("~/{rel_str}"), 22);
            }
        }
    }
    let label = cwd
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| cwd.display().to_string());
    truncate_utf8_tail(&label, 22)
}

fn build_combined_history(
    local_history: &[String],
    recent_commands: &[String],
) -> Vec<String> {
    let mut combined = Vec::with_capacity(recent_commands.len() + local_history.len());
    for command in recent_commands {
        let cmd = command.trim();
        if !cmd.is_empty() && combined.last().map(String::as_str) != Some(cmd) {
            combined.push(cmd.to_string());
        }
    }
    for entry in local_history {
        let cmd = entry.trim();
        if !cmd.is_empty() && combined.last().map(String::as_str) != Some(cmd) {
            combined.push(cmd.to_string());
        }
    }
    combined
}

fn truncate_block_output_preview(
    output: &str,
    max_lines: usize,
    max_chars: usize,
) -> (String, usize) {
    if output.is_empty() {
        return (String::new(), 0);
    }
    let all_lines: Vec<&str> = output.lines().collect();
    let total_lines = all_lines.len();
    let shown_lines = total_lines.min(max_lines);
    let mut preview = all_lines[..shown_lines].join("\n");
    let mut hidden_lines = total_lines.saturating_sub(shown_lines);
    if preview.chars().count() > max_chars {
        preview = truncate_utf8_tail(&preview, max_chars);
        if hidden_lines == 0 {
            hidden_lines = 1;
        }
    }
    (preview, hidden_lines)
}

fn to_core_mods(m: Modifiers) -> KeyModifiers {
    KeyModifiers {
        ctrl: m.control,
        alt: m.alt,
        shift: m.shift,
        super_key: m.platform,
    }
}

fn to_core_mouse_button(b: MouseButton) -> Option<CoreMouseButton> {
    match b {
        MouseButton::Left => Some(CoreMouseButton::Left),
        MouseButton::Middle => Some(CoreMouseButton::Middle),
        MouseButton::Right => Some(CoreMouseButton::Right),
        _ => None,
    }
}

/// Converts `settings.scroll_speed_percent` (clamped to `25..=300`) into a linear scale factor.
fn scroll_speed_scale(scroll_speed_percent: u16) -> f32 {
    f32::from(scroll_speed_percent.clamp(25, 300)) / 100.0
}

/// Snaps a scaled row delta directly to whole rows (guaranteeing at least 1 row in the scroll
/// direction for any non-zero input) when smooth scrolling is disabled.
fn snap_scroll_delta_to_whole_rows(rows: f32) -> i32 {
    if rows.abs() < f32::EPSILON {
        return 0;
    }
    let rounded = rows.round() as i32;
    if rounded == 0 {
        if rows.is_sign_positive() { 1 } else { -1 }
    } else {
        rounded
    }
}

/// Computes discrete terminal row steps for a wheel/trackpad scroll event, honoring
/// `scroll_multiplier`, `scroll_speed_percent`, and `smooth_scrolling`.
fn compute_scroll_lines_delta(
    delta: ScrollDelta,
    accum: &mut f32,
    line_height: f32,
    scroll_multiplier: f32,
    scroll_speed_percent: u16,
    smooth_scrolling: bool,
) -> i32 {
    let line_height = line_height.max(12.0);
    let speed_scale = scroll_speed_scale(scroll_speed_percent);
    let effective_scale = scroll_multiplier.max(0.0) * speed_scale;

    match delta {
        ScrollDelta::Lines(delta) => {
            *accum = 0.0;
            let scaled = delta.y * 3.0 * effective_scale;
            if smooth_scrolling {
                scaled.round() as i32
            } else {
                snap_scroll_delta_to_whole_rows(scaled)
            }
        }
        ScrollDelta::Pixels(delta) => {
            let scaled_pixels = f32::from(delta.y) * effective_scale;
            if smooth_scrolling {
                accumulate_scroll_pixels(accum, scaled_pixels, line_height)
            } else {
                *accum = 0.0;
                snap_scroll_delta_to_whole_rows(scaled_pixels / line_height)
            }
        }
    }
}

/// Computes damped rubber-band overscroll offset (`±16.0px` max) when scrolling past the
/// top (`display_offset >= history_size`) or bottom (`display_offset == 0`) boundary.
fn compute_overscroll_offset(
    current: f32,
    lines_delta: i32,
    display_offset: usize,
    history_size: usize,
    enabled: bool,
) -> f32 {
    if !enabled || lines_delta == 0 {
        return 0.0;
    }
    let at_top = lines_delta > 0 && display_offset >= history_size;
    let at_bottom = lines_delta < 0 && display_offset == 0;
    if !at_top && !at_bottom {
        return 0.0;
    }
    let resistance = 1.0 - (current.abs() / 18.0).clamp(0.0, 0.85);
    let step = (lines_delta as f32).clamp(-6.0, 6.0) * 3.5 * resistance;
    (current + step).clamp(-16.0, 16.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EffectiveScrollbarRender {
    show_thumb: bool,
    dragging_scrollbar: bool,
    scrollbar_edge_hovered: bool,
    hide_thumb_colors: bool,
}

fn scrollbar_interaction_enabled(visibility: ScrollbarVisibility) -> bool {
    !matches!(visibility, ScrollbarVisibility::Never)
}

fn resolve_scrollbar_render(
    visibility: ScrollbarVisibility,
    has_scrollback: bool,
    display_offset: usize,
    dragging_scrollbar: bool,
    scrollbar_edge_hovered: bool,
    find_open: bool,
) -> EffectiveScrollbarRender {
    match visibility {
        ScrollbarVisibility::Never => EffectiveScrollbarRender {
            show_thumb: false,
            dragging_scrollbar: false,
            scrollbar_edge_hovered: false,
            hide_thumb_colors: true,
        },
        ScrollbarVisibility::Always => EffectiveScrollbarRender {
            show_thumb: has_scrollback,
            dragging_scrollbar,
            scrollbar_edge_hovered: has_scrollback,
            hide_thumb_colors: false,
        },
        ScrollbarVisibility::Automatic => EffectiveScrollbarRender {
            show_thumb: has_scrollback
                && (display_offset > 0 || dragging_scrollbar || scrollbar_edge_hovered || find_open),
            dragging_scrollbar,
            scrollbar_edge_hovered,
            hide_thumb_colors: false,
        },
    }
}

/// Accumulates trackpad pixel scroll deltas into discrete line steps, immediately resetting the
/// fractional accumulator whenever the scroll direction reverses to eliminate reversal lag.
fn accumulate_scroll_pixels(accum: &mut f32, incoming_delta_y: f32, line_height: f32) -> i32 {
    if (incoming_delta_y > 0.0 && *accum < 0.0) || (incoming_delta_y < 0.0 && *accum > 0.0) {
        *accum = 0.0;
    }
    *accum += incoming_delta_y;
    let steps = (*accum / line_height).trunc() as i32;
    *accum -= steps as f32 * line_height;
    steps
}

/// Computes the trimmed character-column span of the link token surrounding `char_col`,
/// mirroring `term_core::extract_terminal_link_at_col` without raw UTF-8 byte slicing.
fn link_token_char_span(line: &str, char_col: usize) -> Option<Range<usize>> {
    const LEADING_TRIM: [char; 7] = ['"', '\'', '`', '(', '[', '{', '<'];
    const TRAILING_TRIM: [char; 11] = [',', ';', '.', ':', ')', ']', '}', '>', '\'', '"', '`'];

    let chars: Vec<char> = line.chars().collect();
    let hovered = *chars.get(char_col)?;
    if hovered.is_whitespace() {
        return None;
    }

    let mut start = char_col;
    while start > 0 && chars.get(start - 1).is_some_and(|c| !c.is_whitespace()) {
        start -= 1;
    }

    let mut end = char_col + 1;
    while chars.get(end).is_some_and(|c| !c.is_whitespace()) {
        end += 1;
    }

    while start < end && chars.get(start).is_some_and(|c| LEADING_TRIM.contains(c)) {
        start += 1;
    }
    while end > start && chars.get(end - 1).is_some_and(|c| TRAILING_TRIM.contains(c)) {
        end -= 1;
    }

    (start < end).then_some(start..end)
}

/// Resolves the hovered URL or `file:line` target at viewport `(row, col)` into a grid column span
/// and typed destination target.
fn hovered_link_at(
    engine: &TerminalEngine,
    row: usize,
    col: usize,
    max_cols: usize,
) -> Option<HoveredTerminalLink> {
    let (line_text, char_col) = engine.viewport_line_and_char_col(row, col)?;
    let target = extract_terminal_link_at_col(&line_text, char_col)?;
    let char_span = link_token_char_span(&line_text, char_col)?;
    // Account for 2-column wide glyphs preceding `char_col` on this row.
    let wide_shift = col.saturating_sub(char_col);
    let col_start = char_span.start.saturating_add(wide_shift);
    let col_end = char_span.end.saturating_add(wide_shift).min(max_cols);
    (col_start < col_end).then_some(HoveredTerminalLink {
        row,
        cols: col_start..col_end,
        target,
    })
}

/// Truncates `text` cleanly at UTF-8 character boundaries, appending `'…'` when shortened.
fn truncate_utf8_tail(text: &str, max_chars: usize) -> String {
    let budget = max_chars.max(4);
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(budget).collect();
    if chars.next().is_none() {
        return head;
    }
    let keep = budget.saturating_sub(1);
    let mut out: String = head.chars().take(keep).collect();
    out.push('…');
    out
}

/// Truncates a `path:line` string cleanly at UTF-8 character boundaries while preserving the
/// trailing filename and `:line` suffix so the destination remains immediately recognizable.
fn truncate_path_preserving_tail(text: &str, max_chars: usize) -> String {
    let budget = max_chars.max(8);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= budget {
        return text.to_string();
    }
    let keep = budget.saturating_sub(1);
    let prefix_len = (keep / 4).max(2);
    let suffix_len = keep.saturating_sub(prefix_len);
    let prefix: String = chars.iter().take(prefix_len).collect();
    let suffix: String = chars
        .iter()
        .skip(chars.len().saturating_sub(suffix_len))
        .collect();
    format!("{prefix}…{suffix}")
}

/// Formats a hovered URL or `file:line` destination for the bottom-left Cmd+Hover pill.
fn format_link_pill_target(
    target: &TerminalLinkTarget,
    cwd: &Path,
    max_chars: usize,
) -> LinkPillDisplay {
    match target {
        TerminalLinkTarget::Url(url) => LinkPillDisplay {
            is_url: true,
            label: truncate_utf8_tail(url, max_chars),
        },
        TerminalLinkTarget::FileLine { path, line } => {
            let resolved = if Path::new(path).is_absolute() {
                PathBuf::from(path)
            } else {
                cwd.join(path)
            };
            let display_path = dirs::home_dir()
                .and_then(|home| resolved.strip_prefix(&home).ok().map(|rel| format!("~/{}", rel.display())))
                .unwrap_or_else(|| resolved.display().to_string());
            let full = format!("{display_path}:{line}");
            LinkPillDisplay {
                is_url: false,
                label: truncate_path_preserving_tail(&full, max_chars),
            }
        }
    }
}

/// Searches the full terminal buffer (scrollback history + viewport) using either literal
/// substring matching or linear-time Thompson NFA regex matching.
fn find_terminal_matches(
    engine: &TerminalEngine,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<Vec<SearchMatch>, String> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if !use_regex {
        return Ok(engine.find_matches(query, case_sensitive));
    }

    let regex = TerminalRegex::compile(query, case_sensitive)?;
    Ok(engine.search_with(|line| regex.find_all(line)))
}

// ---------------------------------------------------------------------------
// Zero-dependency linear-time Thompson NFA regex engine for terminal find
// (supports `.`, `^`, `$`, `\b`, `\B`, `|`, `(...)`, `(?:...)`, `(?i)`/`(?-i)`,
// `[...]`, `[^...]`, `\d\D\w\W\s\S`, `*`, `+`, `?`, `{n,m}`, lazy quantifiers).
// ---------------------------------------------------------------------------

const MAX_REGEX_INSTS: usize = 4096;
const MAX_REGEX_REPEAT: usize = 512;
const MAX_REGEX_DEPTH: usize = 64;
const MAX_EMIT_STEPS: usize = 8192;

#[derive(Debug, Clone)]
enum RegexClassItem {
    Char(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Debug, Clone)]
enum RegexAtom {
    Any,
    Literal(char),
    Class {
        negated: bool,
        items: Vec<RegexClassItem>,
    },
}

impl RegexAtom {
    fn matches(&self, ch: char, case_insensitive: bool) -> bool {
        match self {
            RegexAtom::Any => ch != '\n',
            RegexAtom::Literal(expected) => regex_chars_eq(ch, *expected, case_insensitive),
            RegexAtom::Class { negated, items } => {
                let hit = items.iter().any(|item| match item {
                    RegexClassItem::Char(c) => regex_chars_eq(ch, *c, case_insensitive),
                    RegexClassItem::Range(lo, hi) => {
                        if case_insensitive {
                            let c_low = ch.to_ascii_lowercase();
                            let lo_low = lo.to_ascii_lowercase();
                            let hi_low = hi.to_ascii_lowercase();
                            (c_low >= lo_low && c_low <= hi_low) || (ch >= *lo && ch <= *hi)
                        } else {
                            ch >= *lo && ch <= *hi
                        }
                    }
                    RegexClassItem::Digit => ch.is_ascii_digit(),
                    RegexClassItem::NotDigit => !ch.is_ascii_digit(),
                    RegexClassItem::Word => is_regex_word_char(ch),
                    RegexClassItem::NotWord => !is_regex_word_char(ch),
                    RegexClassItem::Space => ch.is_whitespace(),
                    RegexClassItem::NotSpace => !ch.is_whitespace(),
                });
                if *negated { !hit } else { hit }
            }
        }
    }
}

fn regex_chars_eq(a: char, b: char, case_insensitive: bool) -> bool {
    if !case_insensitive {
        return a == b;
    }
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn is_regex_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[derive(Debug, Clone, Copy)]
enum RegexAssertKind {
    Start,
    End,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Atom {
        atom: RegexAtom,
        case_insensitive: bool,
    },
    Assert(RegexAssertKind),
    Concat(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        inner: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
        lazy: bool,
    },
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    case_insensitive: bool,
}

impl RegexParser {
    fn new(pattern: &str, case_sensitive: bool) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            depth: 0,
            case_insensitive: !case_sensitive,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse(mut self) -> Result<RegexAst, String> {
        let ast = self.parse_alt()?;
        if let Some(ch) = self.peek() {
            if ch == ')' {
                return Err("Invalid regex: unmatched closing ')'".to_string());
            }
            return Err(format!("Invalid regex: unexpected character '{ch}'"));
        }
        Ok(ast)
    }

    fn parse_alt(&mut self) -> Result<RegexAst, String> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(RegexAst::Empty))
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<RegexAst, String> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' || ch == ')' {
                break;
            }
            let item = self.parse_quantified()?;
            if !matches!(item, RegexAst::Empty) {
                items.push(item);
            }
        }
        match items.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(items.pop().unwrap_or(RegexAst::Empty)),
            _ => Ok(RegexAst::Concat(items)),
        }
    }

    fn parse_quantified(&mut self) -> Result<RegexAst, String> {
        let mut atom = self.parse_atom()?;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => {
                    self.bump();
                    (0, None)
                }
                Some('+') => {
                    self.bump();
                    (1, None)
                }
                Some('?') => {
                    self.bump();
                    (0, Some(1))
                }
                Some('{') => {
                    if let Some(bounds) = self.try_parse_brace_quantifier()? {
                        bounds
                    } else {
                        break;
                    }
                }
                _ => break,
            };
            if matches!(atom, RegexAst::Empty | RegexAst::Assert(_)) {
                return Err("Invalid regex: quantifier has nothing to repeat".to_string());
            }
            let lazy = if self.peek() == Some('?') {
                self.bump();
                true
            } else {
                false
            };
            atom = RegexAst::Repeat {
                inner: Box::new(atom),
                min,
                max,
                lazy,
            };
        }
        Ok(atom)
    }

    fn try_parse_brace_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let saved = self.pos;
        if self.bump() != Some('{') {
            return Ok(None);
        }
        let Some(min) = self.parse_uint() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = if self.peek() == Some(',') {
            self.bump();
            if self.peek() == Some('}') {
                None
            } else {
                let Some(hi) = self.parse_uint() else {
                    self.pos = saved;
                    return Ok(None);
                };
                Some(hi)
            }
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            self.pos = saved;
            return Ok(None);
        }
        self.bump();
        if let Some(hi) = max
            && hi < min
        {
            return Err("Invalid regex: repetition range min > max".to_string());
        }
        if min > MAX_REGEX_REPEAT || max.is_some_and(|hi| hi > MAX_REGEX_REPEAT) {
            return Err(format!(
                "Invalid regex: repetition count exceeds limit ({MAX_REGEX_REPEAT})"
            ));
        }
        Ok(Some((min, max)))
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val: usize = 0;
        while let Some(ch) = self.peek() {
            let Some(d) = ch.to_digit(10) else {
                break;
            };
            self.bump();
            val = val.saturating_mul(10).saturating_add(d as usize);
        }
        if self.pos == start { None } else { Some(val) }
    }

    fn parse_atom(&mut self) -> Result<RegexAst, String> {
        let Some(ch) = self.bump() else {
            return Ok(RegexAst::Empty);
        };
        match ch {
            '.' => Ok(RegexAst::Atom {
                atom: RegexAtom::Any,
                case_insensitive: self.case_insensitive,
            }),
            '^' => Ok(RegexAst::Assert(RegexAssertKind::Start)),
            '$' => Ok(RegexAst::Assert(RegexAssertKind::End)),
            '*' | '+' | '?' => Err(format!(
                "Invalid regex: quantifier '{ch}' has nothing to repeat"
            )),
            '\\' => self.parse_escape(),
            '[' => self.parse_char_class(),
            '(' => self.parse_group(),
            other => Ok(RegexAst::Atom {
                atom: RegexAtom::Literal(other),
                case_insensitive: self.case_insensitive,
            }),
        }
    }

    fn parse_escape(&mut self) -> Result<RegexAst, String> {
        let Some(ch) = self.bump() else {
            return Err("Invalid regex: trailing backslash".to_string());
        };
        let ci = self.case_insensitive;
        match ch {
            'd' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::Digit],
                },
                case_insensitive: ci,
            }),
            'D' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::NotDigit],
                },
                case_insensitive: ci,
            }),
            'w' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::Word],
                },
                case_insensitive: ci,
            }),
            'W' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::NotWord],
                },
                case_insensitive: ci,
            }),
            's' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::Space],
                },
                case_insensitive: ci,
            }),
            'S' => Ok(RegexAst::Atom {
                atom: RegexAtom::Class {
                    negated: false,
                    items: vec![RegexClassItem::NotSpace],
                },
                case_insensitive: ci,
            }),
            'b' => Ok(RegexAst::Assert(RegexAssertKind::WordBoundary)),
            'B' => Ok(RegexAst::Assert(RegexAssertKind::NotWordBoundary)),
            'n' => Ok(RegexAst::Atom {
                atom: RegexAtom::Literal('\n'),
                case_insensitive: ci,
            }),
            'r' => Ok(RegexAst::Atom {
                atom: RegexAtom::Literal('\r'),
                case_insensitive: ci,
            }),
            't' => Ok(RegexAst::Atom {
                atom: RegexAtom::Literal('\t'),
                case_insensitive: ci,
            }),
            other => Ok(RegexAst::Atom {
                atom: RegexAtom::Literal(other),
                case_insensitive: ci,
            }),
        }
    }

    fn parse_char_class(&mut self) -> Result<RegexAst, String> {
        let negated = if self.peek() == Some('^') {
            self.bump();
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut first = true;
        while let Some(ch) = self.peek() {
            if ch == ']' && !first {
                self.bump();
                return Ok(RegexAst::Atom {
                    atom: RegexAtom::Class { negated, items },
                    case_insensitive: self.case_insensitive,
                });
            }
            first = false;
            let item = self.parse_class_item()?;
            if let RegexClassItem::Char(lo) = item
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|&next| next != ']')
            {
                self.bump();
                if let RegexClassItem::Char(hi) = self.parse_class_item()? {
                    if hi < lo {
                        return Err(format!(
                            "Invalid regex: reversed character class range '{lo}-{hi}'"
                        ));
                    }
                    items.push(RegexClassItem::Range(lo, hi));
                    continue;
                }
                items.push(RegexClassItem::Char(lo));
                items.push(RegexClassItem::Char('-'));
                continue;
            }
            items.push(item);
        }
        Err("Invalid regex: unclosed character class '['".to_string())
    }

    fn parse_class_item(&mut self) -> Result<RegexClassItem, String> {
        let Some(ch) = self.bump() else {
            return Err("Invalid regex: unclosed character class '['".to_string());
        };
        if ch != '\\' {
            return Ok(RegexClassItem::Char(ch));
        }
        let Some(esc) = self.bump() else {
            return Err("Invalid regex: trailing backslash in character class".to_string());
        };
        Ok(match esc {
            'd' => RegexClassItem::Digit,
            'D' => RegexClassItem::NotDigit,
            'w' => RegexClassItem::Word,
            'W' => RegexClassItem::NotWord,
            's' => RegexClassItem::Space,
            'S' => RegexClassItem::NotSpace,
            'n' => RegexClassItem::Char('\n'),
            'r' => RegexClassItem::Char('\r'),
            't' => RegexClassItem::Char('\t'),
            other => RegexClassItem::Char(other),
        })
    }

    fn parse_group(&mut self) -> Result<RegexAst, String> {
        self.depth += 1;
        if self.depth > MAX_REGEX_DEPTH {
            return Err("Invalid regex: group nesting depth exceeded".to_string());
        }
        let saved_ci = self.case_insensitive;
        if self.peek() == Some('?') {
            self.bump();
            if self.peek() == Some(':') {
                self.bump();
            } else {
                // Inline flags like `(?i)`, `(?-i)`, `(?i:...)`
                let mut neg = false;
                let mut flag_seen = false;
                while let Some(c) = self.peek() {
                    match c {
                        '-' => {
                            self.bump();
                            neg = true;
                        }
                        'i' => {
                            self.bump();
                            self.case_insensitive = !neg;
                            flag_seen = true;
                        }
                        'm' | 's' | 'u' => {
                            self.bump();
                            flag_seen = true;
                        }
                        ':' => {
                            self.bump();
                            let inner = self.parse_alt()?;
                            if self.bump() != Some(')') {
                                return Err("Invalid regex: unclosed group '('".to_string());
                            }
                            self.case_insensitive = saved_ci;
                            self.depth -= 1;
                            return Ok(inner);
                        }
                        ')' if flag_seen => {
                            self.bump();
                            self.depth -= 1;
                            return Ok(RegexAst::Empty);
                        }
                        other => {
                            return Err(format!("Invalid regex: unsupported group syntax '(?{other}'"));
                        }
                    }
                }
                return Err("Invalid regex: unclosed group '(?'".to_string());
            }
        }
        let inner = self.parse_alt()?;
        if self.bump() != Some(')') {
            return Err("Invalid regex: unclosed group '('".to_string());
        }
        self.case_insensitive = saved_ci;
        self.depth -= 1;
        Ok(inner)
    }
}

#[derive(Debug, Clone)]
enum RegexInst {
    Atom {
        atom: RegexAtom,
        case_insensitive: bool,
    },
    Assert(RegexAssertKind),
    Jump(usize),
    Split(usize, usize),
    Match,
}

struct RegexCompiler {
    insts: Vec<RegexInst>,
    steps: usize,
}

impl RegexCompiler {
    fn compile(ast: &RegexAst) -> Result<Vec<RegexInst>, String> {
        let mut compiler = Self {
            insts: Vec::new(),
            steps: 0,
        };
        compiler.emit(ast)?;
        compiler.push(RegexInst::Match)?;
        Ok(compiler.insts)
    }

    fn push(&mut self, inst: RegexInst) -> Result<usize, String> {
        self.steps += 1;
        if self.steps > MAX_EMIT_STEPS || self.insts.len() >= MAX_REGEX_INSTS {
            return Err("Invalid regex: pattern too complex".to_string());
        }
        let idx = self.insts.len();
        self.insts.push(inst);
        Ok(idx)
    }

    fn emit(&mut self, ast: &RegexAst) -> Result<(), String> {
        match ast {
            RegexAst::Empty => Ok(()),
            RegexAst::Atom {
                atom,
                case_insensitive,
            } => {
                self.push(RegexInst::Atom {
                    atom: atom.clone(),
                    case_insensitive: *case_insensitive,
                })?;
                Ok(())
            }
            RegexAst::Assert(kind) => {
                self.push(RegexInst::Assert(*kind))?;
                Ok(())
            }
            RegexAst::Concat(items) => {
                for item in items {
                    self.emit(item)?;
                }
                Ok(())
            }
            RegexAst::Alt(branches) => {
                if branches.is_empty() {
                    return Ok(());
                }
                let mut end_jumps = Vec::new();
                for (idx, branch) in branches.iter().enumerate() {
                    let is_last = idx + 1 == branches.len();
                    if is_last {
                        self.emit(branch)?;
                    } else {
                        let split_pc = self.push(RegexInst::Split(0, 0))?;
                        let branch_start = self.insts.len();
                        self.emit(branch)?;
                        let jump_pc = self.push(RegexInst::Jump(0))?;
                        let next_branch = self.insts.len();
                        self.insts[split_pc] = RegexInst::Split(branch_start, next_branch);
                        end_jumps.push(jump_pc);
                    }
                }
                let end_pc = self.insts.len();
                for jump_pc in end_jumps {
                    self.insts[jump_pc] = RegexInst::Jump(end_pc);
                }
                Ok(())
            }
            RegexAst::Repeat {
                inner,
                min,
                max,
                lazy,
            } => {
                for _ in 0..*min {
                    self.emit(inner)?;
                }
                match max {
                    Some(hi) => {
                        for _ in *min..*hi {
                            let split_pc = self.push(RegexInst::Split(0, 0))?;
                            let body_start = self.insts.len();
                            self.emit(inner)?;
                            let after = self.insts.len();
                            self.insts[split_pc] = if *lazy {
                                RegexInst::Split(after, body_start)
                            } else {
                                RegexInst::Split(body_start, after)
                            };
                        }
                    }
                    None => {
                        let split_pc = self.push(RegexInst::Split(0, 0))?;
                        let body_start = self.insts.len();
                        self.emit(inner)?;
                        self.push(RegexInst::Jump(split_pc))?;
                        let after = self.insts.len();
                        self.insts[split_pc] = if *lazy {
                            RegexInst::Split(after, body_start)
                        } else {
                            RegexInst::Split(body_start, after)
                        };
                    }
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone)]
struct TerminalRegex {
    insts: Vec<RegexInst>,
}

impl TerminalRegex {
    fn compile(pattern: &str, case_sensitive: bool) -> Result<Self, String> {
        let ast = RegexParser::new(pattern, case_sensitive).parse()?;
        let insts = RegexCompiler::compile(&ast)?;
        Ok(Self { insts })
    }

    fn find_all(&self, text: &str) -> Vec<(usize, usize)> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut results = Vec::new();
        let mut cursor = 0;

        while cursor <= chars.len() {
            if let Some((start_idx, end_idx)) = self.find_from(&chars, cursor) {
                let start_byte = chars
                    .get(start_idx)
                    .map(|&(b, _)| b)
                    .unwrap_or(text.len());
                let end_byte = chars
                    .get(end_idx)
                    .map(|&(b, _)| b)
                    .unwrap_or(text.len());
                if end_byte > start_byte {
                    results.push((start_byte, end_byte));
                    cursor = end_idx;
                } else {
                    cursor = end_idx + 1;
                }
            } else {
                break;
            }
        }

        results
    }

    fn find_from(&self, chars: &[(usize, char)], from: usize) -> Option<(usize, usize)> {
        for start in from..=chars.len() {
            if let Some(end) = self.match_anchored_at(chars, start) {
                return Some((start, end));
            }
        }
        None
    }

    fn match_anchored_at(&self, chars: &[(usize, char)], start: usize) -> Option<usize> {
        let n = self.insts.len();
        let mut current = Vec::new();
        let mut next = Vec::new();
        let mut seen = vec![0u32; n];
        let mut generation: u32 = 1;

        self.add_state(0, chars, start, &mut current, &mut seen, generation);

        let mut best_match: Option<usize> = None;
        for pos in start..=chars.len() {
            if current.is_empty() {
                break;
            }
            for &pc in &current {
                if matches!(self.insts[pc], RegexInst::Match) {
                    best_match = Some(pos);
                    break;
                }
            }
            if pos == chars.len() {
                break;
            }
            let ch = chars[pos].1;
            next.clear();
            generation = generation.wrapping_add(1);
            if generation == 0 {
                seen.fill(0);
                generation = 1;
            }
            for &pc in &current {
                if let RegexInst::Atom {
                    atom,
                    case_insensitive,
                } = &self.insts[pc]
                    && atom.matches(ch, *case_insensitive)
                {
                    self.add_state(pc + 1, chars, pos + 1, &mut next, &mut seen, generation);
                }
            }
            std::mem::swap(&mut current, &mut next);
        }

        best_match
    }

    fn add_state(
        &self,
        pc: usize,
        chars: &[(usize, char)],
        pos: usize,
        out: &mut Vec<usize>,
        seen: &mut [u32],
        generation: u32,
    ) {
        let mut stack = vec![pc];
        while let Some(cur) = stack.pop() {
            if cur >= self.insts.len() || seen[cur] == generation {
                continue;
            }
            seen[cur] = generation;
            match &self.insts[cur] {
                RegexInst::Jump(target) => stack.push(*target),
                RegexInst::Split(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                RegexInst::Assert(kind) => {
                    if assert_holds(*kind, chars, pos) {
                        stack.push(cur + 1);
                    }
                }
                RegexInst::Atom { .. } | RegexInst::Match => out.push(cur),
            }
        }
    }
}

fn assert_holds(kind: RegexAssertKind, chars: &[(usize, char)], pos: usize) -> bool {
    let prev_is_word = pos
        .checked_sub(1)
        .and_then(|i| chars.get(i))
        .is_some_and(|&(_, c)| is_regex_word_char(c));
    let next_is_word = chars
        .get(pos)
        .is_some_and(|&(_, c)| is_regex_word_char(c));
    match kind {
        RegexAssertKind::Start => pos == 0,
        RegexAssertKind::End => pos == chars.len(),
        RegexAssertKind::WordBoundary => prev_is_word != next_is_word,
        RegexAssertKind::NotWordBoundary => prev_is_word == next_is_word,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_preview_shows_line_breaks_and_escapes_controls() {
        assert_eq!(paste_preview("echo 'hi'\r\na\rb\n"), "echo 'hi' ↵ a ↵ b ↵ ");
        assert_eq!(
            paste_preview("\t\x1b[31m\0\u{202e}\u{2028}"),
            r"\t\u{1b}[31m\0\u{202e}\u{2028}"
        );
    }

    #[test]
    fn paste_preview_marks_truncation_without_splitting_unicode_or_escapes() {
        let full = "界".repeat(160);
        assert_eq!(paste_preview(&full), full);
        assert_eq!(
            paste_preview(&format!("{full}\n")),
            format!("{full}… [truncated]")
        );
        let prefix = "x".repeat(159);
        assert_eq!(
            paste_preview(&format!("{prefix}\x1b")),
            format!("{prefix}… [truncated]")
        );
    }

    #[test]
    fn paste_confirmation_includes_trailing_line_breaks_but_respects_mode_and_setting() {
        let plain = TermMode::empty();
        assert!(!needs_paste_confirmation("echo ok", plain, true));
        for text in ["a\nb", "a\rb", "a\r\nb", "a\n", "a\r", "\n"] {
            assert!(needs_paste_confirmation(text, plain, true));
            assert!(!needs_paste_confirmation(text, plain, false));
            assert!(!needs_paste_confirmation(text, TermMode::BRACKETED_PASTE, true));
        }
    }

    #[test]
    fn link_token_span_trims_wrapping_punctuation() {
        let line = "See (https://example.com/docs?q=1), then open crates/term_app/src/main.rs:42:";
        let url_span = link_token_char_span(line, 10).expect("url span");
        let extracted: String = line.chars().skip(url_span.start).take(url_span.len()).collect();
        assert_eq!(extracted, "https://example.com/docs?q=1");

        let file_col = line.chars().count() - 5;
        let file_span = link_token_char_span(line, file_col).expect("file span");
        let file_extracted: String = line
            .chars()
            .skip(file_span.start)
            .take(file_span.len())
            .collect();
        assert_eq!(file_extracted, "crates/term_app/src/main.rs:42");
    }

    #[test]
    fn hovered_link_span_aligns_after_wide_glyph_prefix() {
        let engine = TerminalEngine::new_headless(80, 10, 100);
        engine.advance_bytes("🚀 https://example.com/path\r\n".as_bytes());
        // '🚀' occupies grid cols 0..2, space at col 2, URL at grid cols 3..27.
        let hovered = hovered_link_at(&engine, 0, 6, 80).expect("hovered link");
        assert_eq!(hovered.row, 0);
        assert_eq!(hovered.cols, 3..27);
        assert_eq!(
            hovered.target,
            TerminalLinkTarget::Url("https://example.com/path".to_string())
        );
        assert!(hovered_link_at(&engine, 0, 2, 80).is_none());
    }

    #[test]
    fn scroll_pixel_accumulator_resets_immediately_on_direction_reversal() {
        let mut accum = 0.0_f32;
        assert_eq!(accumulate_scroll_pixels(&mut accum, 10.0, 16.0), 0);
        assert!((accum - 10.0).abs() < f32::EPSILON);

        // Reversing direction immediately clears positive remainder instead of cancelling it slowly.
        assert_eq!(accumulate_scroll_pixels(&mut accum, -16.0, 16.0), -1);
        assert!((accum - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn scroll_speed_percent_scales_and_clamps_line_and_pixel_deltas() {
        assert!((scroll_speed_scale(10) - 0.25).abs() < f32::EPSILON);
        assert!((scroll_speed_scale(100) - 1.0).abs() < f32::EPSILON);
        assert!((scroll_speed_scale(250) - 2.5).abs() < f32::EPSILON);
        assert!((scroll_speed_scale(999) - 3.0).abs() < f32::EPSILON);

        let mut accum = 0.0_f32;
        // Default 100% speed on 1 line notch => 3 terminal rows
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Lines(gpui::point(0.0, 1.0)),
                &mut accum,
                16.0,
                1.0,
                100,
                true,
            ),
            3
        );
        // 200% speed doubles line scroll delta to 6 rows
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Lines(gpui::point(0.0, 1.0)),
                &mut accum,
                16.0,
                1.0,
                200,
                true,
            ),
            6
        );
        // 300% clamp caps extreme values (e.g. 500%) to 3x => 9 rows
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Lines(gpui::point(0.0, 1.0)),
                &mut accum,
                16.0,
                1.0,
                500,
                true,
            ),
            9
        );

        // Smooth pixel scroll accumulates fractional deltas scaled by speed_percent
        accum = 0.0;
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Pixels(gpui::point(px(0.0), px(8.0))),
                &mut accum,
                16.0,
                1.0,
                100,
                true,
            ),
            0
        );
        assert!((accum - 8.0).abs() < f32::EPSILON);
        // At 200% speed, 8px scales to 16px => immediate 1 row step + remainder kept
        accum = 0.0;
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Pixels(gpui::point(px(0.0), px(8.0))),
                &mut accum,
                16.0,
                1.0,
                200,
                true,
            ),
            1
        );
        assert!((accum - 0.0).abs() < f32::EPSILON);

        // When smooth_scrolling is disabled, pixel deltas snap directly to whole rows
        // and discard any prior fractional accumulator immediately.
        accum = 12.0;
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Pixels(gpui::point(px(0.0), px(6.0))),
                &mut accum,
                16.0,
                1.0,
                100,
                false,
            ),
            1
        );
        assert!((accum - 0.0).abs() < f32::EPSILON);
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Pixels(gpui::point(px(0.0), px(-6.0))),
                &mut accum,
                16.0,
                1.0,
                100,
                false,
            ),
            -1
        );
        assert_eq!(
            compute_scroll_lines_delta(
                ScrollDelta::Pixels(gpui::point(px(0.0), px(0.0))),
                &mut accum,
                16.0,
                1.0,
                100,
                false,
            ),
            0
        );
    }

    #[test]
    fn scrollbar_visibility_modes_control_thumb_and_drag_behavior() {
        // Never: completely hidden and non-interactive regardless of scroll/hover state
        assert!(!scrollbar_interaction_enabled(ScrollbarVisibility::Never));
        let never = resolve_scrollbar_render(ScrollbarVisibility::Never, true, 12, true, true, true);
        assert!(!never.show_thumb);
        assert!(!never.dragging_scrollbar);
        assert!(!never.scrollbar_edge_hovered);
        assert!(never.hide_thumb_colors);

        // Always: visible whenever scrollback exists, hidden when buffer has no scrollback
        assert!(scrollbar_interaction_enabled(ScrollbarVisibility::Always));
        let always_with_history =
            resolve_scrollbar_render(ScrollbarVisibility::Always, true, 0, false, false, false);
        assert!(always_with_history.show_thumb);
        assert!(always_with_history.scrollbar_edge_hovered);
        assert!(!always_with_history.hide_thumb_colors);

        let always_no_history =
            resolve_scrollbar_render(ScrollbarVisibility::Always, false, 0, false, false, false);
        assert!(!always_no_history.show_thumb);
        assert!(!always_no_history.scrollbar_edge_hovered);

        // Automatic: hidden at rest at bottom, shown when scrolled up, edge-hovered, dragging, or find open
        assert!(scrollbar_interaction_enabled(
            ScrollbarVisibility::Automatic
        ));
        let auto_idle =
            resolve_scrollbar_render(ScrollbarVisibility::Automatic, true, 0, false, false, false);
        assert!(!auto_idle.show_thumb);
        assert!(!auto_idle.hide_thumb_colors);

        let auto_scrolled =
            resolve_scrollbar_render(ScrollbarVisibility::Automatic, true, 5, false, false, false);
        assert!(auto_scrolled.show_thumb);

        let auto_hovered =
            resolve_scrollbar_render(ScrollbarVisibility::Automatic, true, 0, false, true, false);
        assert!(auto_hovered.show_thumb);
        assert!(auto_hovered.scrollbar_edge_hovered);

        let auto_find =
            resolve_scrollbar_render(ScrollbarVisibility::Automatic, true, 0, false, false, true);
        assert!(auto_find.show_thumb);
    }

    #[test]
    fn regex_terminal_search_finds_patterns_respects_case_and_handles_invalid_syntax() {
        let engine = TerminalEngine::new_headless(80, 10, 100);
        engine.advance_bytes(
            "INFO server started on port 8080\r\nerror[E0425]: failed at line 42\r\n🚀 ERROR: timeout 504\r\n"
                .as_bytes(),
        );

        // Case-insensitive regex matching both `error` and `ERROR`
        let ci_matches =
            find_terminal_matches(&engine, r"error(\[E\d+\])?:", false, true).expect("valid regex");
        assert_eq!(ci_matches.len(), 2);
        assert_eq!(ci_matches[0].line, 1);
        assert_eq!(ci_matches[0].start_col, 0);
        assert_eq!(ci_matches[0].end_col, 12);
        assert_eq!(ci_matches[1].line, 2);
        // '🚀' occupies cols 0..2, space at col 2, "ERROR:" occupies cols 3..=8
        assert_eq!(ci_matches[1].start_col, 3);
        assert_eq!(ci_matches[1].end_col, 8);

        // Case-sensitive regex matches only uppercase `ERROR:`
        let cs_matches =
            find_terminal_matches(&engine, r"ERROR:", true, true).expect("valid case-sensitive");
        assert_eq!(cs_matches.len(), 1);
        assert_eq!(cs_matches[0].line, 2);
        assert_eq!(cs_matches[0].start_col, 3);
        assert_eq!(cs_matches[0].end_col, 8);

        // Invalid regex returns clean Err instead of panicking
        assert!(find_terminal_matches(&engine, "[unclosed", false, true).is_err());
        assert!(find_terminal_matches(&engine, "(unclosed", false, true).is_err());
        assert!(find_terminal_matches(&engine, "*leading", false, true).is_err());
        assert!(find_terminal_matches(&engine, "a{5,2}", false, true).is_err());
    }

    #[test]
    fn regex_terminal_search_covers_full_scrollback_history() {
        let engine = TerminalEngine::new_headless(80, 4, 100);
        let lines = [
            "err[101]: historical failure",
            "filler 1",
            "filler 2",
            "filler 3",
            "filler 4",
            "err[202]: visible failure",
        ]
        .join("\r\n");
        engine.advance_bytes(lines.as_bytes());
        assert!(engine.history_size() >= 2);

        let matches =
            find_terminal_matches(&engine, r"err\[\d+\]", false, true).expect("valid regex");
        assert_eq!(matches.len(), 2);
        assert!(matches[0].line < 0, "expected match in scrollback history");
        assert!(matches[1].line >= 0, "expected match in visible viewport");
    }

    #[test]
    fn link_pill_formatting_truncates_utf8_safely_and_preserves_file_line_tail() {
        let cwd = Path::new("/workspace/project");

        // Multi-byte UTF-8 URL truncation never slices inside a character
        let url = TerminalLinkTarget::Url(
            "https://example.com/日本語/🚀/very-long-documentation-segment/guide".to_string(),
        );
        let pill = format_link_pill_target(&url, cwd, 32);
        assert!(pill.is_url);
        assert!(pill.label.ends_with('…'));
        assert!(pill.label.chars().count() <= 32);

        // Relative `file:line` target resolves against cwd and keeps filename:line visible
        let file = TerminalLinkTarget::FileLine {
            path: "crates/term_app/src/日本語_module/terminal_view.rs".to_string(),
            line: 428,
        };
        let file_pill = format_link_pill_target(&file, cwd, 34);
        assert!(!file_pill.is_url);
        assert!(file_pill.label.contains('…'));
        assert!(file_pill.label.ends_with("terminal_view.rs:428"));
        assert!(file_pill.label.chars().count() <= 34);
    }

    #[test]
    fn elastic_overscroll_nudges_at_boundaries_and_clamps_to_16px() {
        // Disabled -> always 0.0
        assert_eq!(compute_overscroll_offset(0.0, 3, 100, 100, false), 0.0);
        // Mid-scrollback -> 0.0
        assert_eq!(compute_overscroll_offset(4.0, 2, 50, 100, true), 0.0);
        // At top boundary scrolling up -> positive downward pull
        let top1 = compute_overscroll_offset(0.0, 2, 100, 100, true);
        assert!(top1 > 0.0 && top1 <= 16.0);
        let top_clamped = compute_overscroll_offset(15.5, 6, 100, 100, true);
        assert!((15.5..=16.0).contains(&top_clamped));
        // At bottom boundary scrolling down -> negative upward pull
        let bot1 = compute_overscroll_offset(0.0, -2, 0, 100, true);
        assert!((-16.0..0.0).contains(&bot1));
        let bot_clamped = compute_overscroll_offset(-15.5, -6, 0, 100, true);
        assert!((-16.0..=-15.5).contains(&bot_clamped));
    }

    #[test]
    fn composer_history_cycles_up_down_and_restores_unsent_draft() {
        let mut history = Vec::new();
        record_composer_history(&mut history, "git status");
        record_composer_history(&mut history, "git status"); // consecutive duplicate ignored
        record_composer_history(&mut history, "  "); // blank ignored
        record_composer_history(&mut history, "cargo test");
        record_composer_history(&mut history, "rg TODO");
        assert_eq!(history, vec!["git status", "cargo test", "rg TODO"]);

        let mut cursor: Option<usize> = None;
        let mut draft = String::new();

        // First Up saves live draft and returns newest command
        assert_eq!(
            cycle_composer_history_up(&history, &mut cursor, &mut draft, "git diff "),
            Some("rg TODO".to_string())
        );
        assert_eq!(cursor, Some(2));
        assert_eq!(draft, "git diff ");

        // Subsequent Up walks backward to oldest entry and clamps cleanly
        assert_eq!(
            cycle_composer_history_up(&history, &mut cursor, &mut draft, "rg TODO"),
            Some("cargo test".to_string())
        );
        assert_eq!(
            cycle_composer_history_up(&history, &mut cursor, &mut draft, "cargo test"),
            Some("git status".to_string())
        );
        assert_eq!(cursor, Some(0));
        assert_eq!(
            cycle_composer_history_up(&history, &mut cursor, &mut draft, "git status"),
            None
        );

        // Down walks forward and restores the original unsent draft at the end
        assert_eq!(
            cycle_composer_history_down(&history, &mut cursor, &mut draft),
            Some("cargo test".to_string())
        );
        assert_eq!(
            cycle_composer_history_down(&history, &mut cursor, &mut draft),
            Some("rg TODO".to_string())
        );
        assert_eq!(
            cycle_composer_history_down(&history, &mut cursor, &mut draft),
            Some("git diff ".to_string())
        );
        assert_eq!(cursor, None);
        // Further Down when already at live draft is a no-op
        assert_eq!(
            cycle_composer_history_down(&history, &mut cursor, &mut draft),
            None
        );
    }

    #[test]
    fn completion_insertion_replaces_trailing_token_or_full_history_line() {
        // Path completion carrying full insert_text from suggest_terminal_completions
        let path_full = TerminalCompletion {
            label: "src/main.rs".to_string(),
            insert_text: "cat src/main.rs".to_string(),
            kind: TerminalCompletionKind::Path,
            detail: "File".to_string(),
        };
        assert_eq!(
            apply_terminal_completion("cat src/m", &path_full),
            "cat src/main.rs"
        );

        // Path completion carrying only the replacement token still preserves preceding tokens
        let path_token_only = TerminalCompletion {
            label: "crates/term_app/".to_string(),
            insert_text: "crates/term_app/".to_string(),
            kind: TerminalCompletionKind::Path,
            detail: "Directory".to_string(),
        };
        assert_eq!(
            apply_terminal_completion("ls -la crates/t", &path_token_only),
            "ls -la crates/term_app/"
        );

        // Builtin completion replaces only the trailing token
        let builtin = TerminalCompletion {
            label: "cargo".to_string(),
            insert_text: "cargo".to_string(),
            kind: TerminalCompletionKind::Builtin,
            detail: "Rust package manager".to_string(),
        };
        assert_eq!(apply_terminal_completion("car", &builtin), "cargo");
        assert_eq!(
            apply_terminal_completion("time car", &builtin),
            "time cargo"
        );

        // History completion replaces the whole command line
        let hist = TerminalCompletion {
            label: "cargo test --workspace --offline".to_string(),
            insert_text: "cargo test --workspace --offline".to_string(),
            kind: TerminalCompletionKind::History,
            detail: "History".to_string(),
        };
        assert_eq!(
            apply_terminal_completion("ctw", &hist),
            "cargo test --workspace --offline"
        );
    }

    #[test]
    fn alt_screen_auto_hides_ide_composer_and_blocks_drawer() {
        // Default-on composer shows on primary screen when alive
        assert!(should_show_ide_composer(true, None, false, false));
        // Per-pane override disables even when global setting is enabled
        assert!(!should_show_ide_composer(true, Some(false), false, false));
        // Per-pane override enables even when global setting is disabled
        assert!(should_show_ide_composer(false, Some(true), false, false));
        // Alt-screen (vim, htop, less, claude, omp) ALWAYS hides composer & blocks drawer
        assert!(!should_show_ide_composer(true, None, true, false));
        assert!(!should_show_ide_composer(true, Some(true), true, false));
        assert!(!should_show_blocks_drawer(true, true));
        assert!(should_show_blocks_drawer(true, false));
        assert!(!should_show_blocks_drawer(false, false));
        // Exited PTY hides composer so exited footer has full focus
        assert!(!should_show_ide_composer(true, Some(true), false, true));
    }

    #[test]
    fn blocks_drawer_docking_is_stable_for_outer_width() {
        // Initial unmeasured width (0.0) defaults to side-docked
        assert!(should_side_dock_blocks(0.0, 1.0));
        // Wide outer pane (>= 820px) stays side-docked (never flips when inner PTY shrinks by 336px)
        assert!(should_side_dock_blocks(950.0, 1.0));
        assert!(should_side_dock_blocks(820.0, 1.0));
        // Narrow outer pane (< 820px) stays bottom-docked
        assert!(!should_side_dock_blocks(819.0, 1.0));
        // Zoomed UI (1.25x) scales threshold proportionally (1025px)
        assert!(!should_side_dock_blocks(950.0, 1.25));
        assert!(should_side_dock_blocks(1040.0, 1.25));
    }
}
