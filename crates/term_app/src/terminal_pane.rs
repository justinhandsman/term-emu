use crate::actions::{CopySelection, PasteClipboard, TerminalBackTab, TerminalTab};
use crate::frame_pace::{
    CADENCE_30HZ, CADENCE_BACKGROUND, FramePacer, PROMPT_HOLD_MS, ScrollResampler,
    is_macos_window_occluded,
};
use crate::terminal_element::{
    PaneMetrics, TerminalElement, TerminalOverlayProps, TerminalPrepaintCache,
};
use crate::theme::{AppThemeState, ThemeTokens, popover_shadows, px};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClipboardItem, Context, ElementId, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, UTF16Selection, Window, div,
};
use parking_lot::Mutex;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use term_core::{
    AgentInterfaceMode, AgentKind, AppSettings, BellBehavior, CursorStyleSetting, KeyInput,
    KeyModifiers, MouseAction, MouseButton as CoreMouseButton, OscUrgency, PaneId, SearchMatch,
    SearchOptions, TabId, TerminalEngine, TerminalLinkTarget, TerminalNotification,
    TerminalQueryPalette, TerminalSpawnConfig, encode_key, encode_mouse, encode_paste,
    extract_terminal_link_span_at_col, parse_agent_shell_invocation, pixel_to_grid_point,
    should_report_mouse,
};

/// Smooth asymmetric cursor-blink waveform period (420ms hold on + 240ms fade out +
/// 260ms hold off + 120ms fast fade in = 1040ms).
const BLINK_HOLD_ON_MS: f32 = 420.0;
const BLINK_FADE_OUT_MS: f32 = 240.0;
const BLINK_HOLD_OFF_MS: f32 = 260.0;
const BLINK_FADE_IN_MS: f32 = 120.0;
const BLINK_CYCLE_MS: f32 =
    BLINK_HOLD_ON_MS + BLINK_FADE_OUT_MS + BLINK_HOLD_OFF_MS + BLINK_FADE_IN_MS;

/// Computes smooth asymmetric blink opacity in `0.0..=1.0` starting from a solid hold-on
/// phase right after user input or focus.
#[inline]
pub(crate) fn smooth_blink_alpha(elapsed_ms: f32) -> f32 {
    if !elapsed_ms.is_finite() || elapsed_ms < 0.0 {
        return 1.0;
    }
    let phase = elapsed_ms % BLINK_CYCLE_MS;
    let smoothstep = |u: f32| {
        let t = u.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    if phase < BLINK_HOLD_ON_MS {
        1.0
    } else if phase < BLINK_HOLD_ON_MS + BLINK_FADE_OUT_MS {
        let u = (phase - BLINK_HOLD_ON_MS) / BLINK_FADE_OUT_MS;
        (1.0 - smoothstep(u)).clamp(0.0, 1.0)
    } else if phase < BLINK_HOLD_ON_MS + BLINK_FADE_OUT_MS + BLINK_HOLD_OFF_MS {
        0.0
    } else {
        let u = (phase - (BLINK_HOLD_ON_MS + BLINK_FADE_OUT_MS + BLINK_HOLD_OFF_MS))
            / BLINK_FADE_IN_MS;
        smoothstep(u).clamp(0.0, 1.0)
    }
}

fn query_palette_sig(palette: &TerminalQueryPalette) -> u64 {
    let mut h = DefaultHasher::new();
    palette.fg.hash(&mut h);
    palette.bg.hash(&mut h);
    palette.cursor.hash(&mut h);
    palette.ansi.hash(&mut h);
    h.finish()
}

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
    window_handle: AnyWindowHandle,
    is_tab_visible: bool,
    window_active: bool,
    window_occluded: bool,
    marked_text: Option<String>,
    command_buf: String,
    selecting: bool,
    dragging_scrollbar: bool,
    scrollbar_hovered: bool,
    hovered_link: Option<HoveredLink>,
    pending_paste: Option<String>,
    cursor_blink_on: bool,
    cursor_blink_alpha: f32,
    blink_epoch: Instant,
    blink_task_smooth: bool,
    last_palette_sig: u64,
    last_cursor_lock: bool,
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
    search_cancel: Arc<AtomicBool>,
    search_generation: u64,
    last_live_search_at: Option<Instant>,
    frame_pacer: FramePacer,
    scroll_resampler: ScrollResampler,
    scroll_line_remainder: f32,
    last_scroll_pos: Point<Pixels>,
    _wakeup_task: Task<()>,
    _blink_task: Option<Task<()>>,
    _bell_task: Option<Task<()>>,
    _search_task: Option<Task<()>>,
    _live_search_throttle_task: Option<Task<()>>,
    _prompt_resize_task: Option<Task<()>>,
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
        let window_handle = window.window_handle();
        let initial_occluded = is_macos_window_occluded(window);
        let settings = cx.global::<AppThemeState>().settings.clone();
        let initial_palette = cx.global::<AppThemeState>().tokens.query_palette();
        let initial_palette_sig = query_palette_sig(&initial_palette);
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
        engine.set_query_palette(initial_palette);
        engine.set_cursor_programs_lock(settings.cursor_programs_lock);

        let engine_for_task = Arc::clone(&engine);
        let wakeup_task = cx.spawn_in(window, async move |this, cx| {
            while rx.recv().await.is_ok() {
                let notes = engine_for_task.drain_notifications();
                let mut cadence: Option<Duration> = None;
                let res = this.update_in(cx, |view, window, cx| {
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

                    // Input-hold 120->60/30Hz pacing; skip wakeup repaints completely when
                    // the tab is hidden or the host macOS window is occluded.
                    let occluded = is_macos_window_occluded(window);
                    if view.window_occluded != occluded {
                        view.window_occluded = occluded;
                        let s = cx.global::<AppThemeState>().settings.clone();
                        view.sync_cursor_blink_task(&s, cx);
                    }
                    cadence = view.frame_pacer.coalesce_interval(
                        view.is_tab_visible,
                        view.window_active,
                        view.is_focused,
                        occluded,
                    );
                    if cadence.is_some() {
                        if view.find_open && !view.find_query.is_empty() {
                            view.schedule_throttled_live_search(cx);
                        }
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
                let sleep_dur = cadence.unwrap_or(CADENCE_BACKGROUND);
                cx.background_executor().timer(sleep_dur).await;
            }
        });

        let focus_sub = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            this.is_focused = true;
            this.window_occluded = is_macos_window_occluded(window);
            this.cursor_blink_on = true;
            this.cursor_blink_alpha = 1.0;
            this.blink_epoch = Instant::now();
            this.frame_pacer.note_focus();
            let s = cx.global::<AppThemeState>().settings.clone();
            this.sync_cursor_blink_task(&s, cx);
            cx.emit(TerminalPaneEvent::Focused(this.pane_id));
            cx.notify();
        });
        let blur_sub = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            this.is_focused = false;
            this.cursor_blink_on = true;
            this.cursor_blink_alpha = 1.0;
            this._blink_task = None;
            this.prepaint_cache.lock().cursor_glide.clear_animation();
            cx.notify();
        });
        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            let state = cx.global::<AppThemeState>();
            let s = state.settings.clone();
            let tokens = state.tokens.clone();
            this.engine.update_runtime_options(
                s.cursor_shape,
                s.cursor_blink,
                s.scrollback_lines,
                &s.semantic_escape_chars,
            );
            this.sync_engine_theme_options(&tokens, &s);
            this.sync_cursor_blink_task(&s, cx);
            cx.notify();
        });

        let initially_focused = focus_handle.is_focused(window);
        let mut view = Self {
            pane_id,
            engine,
            metrics: Arc::new(Mutex::new(PaneMetrics::default())),
            prepaint_cache: Arc::new(Mutex::new(TerminalPrepaintCache::default())),
            focus_handle,
            window_handle,
            is_tab_visible: true,
            window_active: true,
            window_occluded: initial_occluded,
            marked_text: None,
            command_buf: String::new(),
            selecting: false,
            dragging_scrollbar: false,
            scrollbar_hovered: false,
            hovered_link: None,
            pending_paste: None,
            cursor_blink_on: true,
            cursor_blink_alpha: 1.0,
            blink_epoch: Instant::now(),
            blink_task_smooth: settings.cursor_smooth_blink,
            last_palette_sig: initial_palette_sig,
            last_cursor_lock: settings.cursor_programs_lock,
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
            search_cancel: Arc::new(AtomicBool::new(false)),
            search_generation: 0,
            last_live_search_at: None,
            frame_pacer: FramePacer::new(),
            scroll_resampler: ScrollResampler::new(),
            scroll_line_remainder: 0.0,
            last_scroll_pos: gpui_kit::point(px(0.0), px(0.0)),
            _wakeup_task: wakeup_task,
            _blink_task: None,
            _bell_task: None,
            _search_task: None,
            _live_search_throttle_task: None,
            _prompt_resize_task: None,
            _subscriptions: vec![focus_sub, blur_sub, theme_sub],
        };
        view.sync_cursor_blink_task(&settings, cx);
        view
    }

    fn sync_engine_theme_options(&mut self, tokens: &ThemeTokens, settings: &AppSettings) {
        let palette = tokens.query_palette();
        let sig = query_palette_sig(&palette);
        if sig != self.last_palette_sig {
            self.last_palette_sig = sig;
            self.engine.set_query_palette(palette);
        }
        if settings.cursor_programs_lock != self.last_cursor_lock {
            self.last_cursor_lock = settings.cursor_programs_lock;
            self.engine
                .set_cursor_programs_lock(settings.cursor_programs_lock);
        }
    }

    pub fn set_tab_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.is_tab_visible == visible {
            return;
        }
        self.is_tab_visible = visible;
        if visible {
            self.frame_pacer.note_focus();
        } else {
            self.prepaint_cache.lock().cursor_glide.clear_animation();
        }
        let s = cx.global::<AppThemeState>().settings.clone();
        self.sync_cursor_blink_task(&s, cx);
        if visible {
            if self.find_open && !self.find_query.is_empty() {
                self.schedule_throttled_live_search(cx);
            }
            cx.notify();
        }
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.window_active == active {
            return;
        }
        self.window_active = active;
        if active {
            self.window_occluded = false;
            self.frame_pacer.note_focus();
        } else {
            self.prepaint_cache.lock().cursor_glide.clear_animation();
        }
        let s = cx.global::<AppThemeState>().settings.clone();
        self.sync_cursor_blink_task(&s, cx);
        if active && self.is_tab_visible {
            if self.find_open && !self.find_query.is_empty() {
                self.schedule_throttled_live_search(cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn schedule_debounced_pty_resize(
        &mut self,
        cols: u16,
        rows: u16,
        cell_width: u16,
        cell_height: u16,
        cx: &mut Context<Self>,
    ) {
        let engine = Arc::clone(&self.engine);
        self._prompt_resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(PROMPT_HOLD_MS))
                .await;
            engine.flush_pty_resize(cols, rows, cell_width, cell_height);
            let _ = this.update(cx, |v, _| {
                v._prompt_resize_task = None;
            });
        }));
    }

    pub(crate) fn cancel_debounced_pty_resize(&mut self) {
        self._prompt_resize_task = None;
    }

    fn sync_cursor_blink_task(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        let should_run = settings.cursor_blink
            && !settings.reduce_motion
            && self.is_focused
            && self.is_tab_visible
            && self.window_active
            && !self.window_occluded
            && self.frame_pacer.should_blink();
        if !should_run {
            self._blink_task = None;
            self.cursor_blink_on = true;
            self.cursor_blink_alpha = 1.0;
            return;
        }
        let smooth = settings.cursor_smooth_blink;
        if self._blink_task.is_some() && self.blink_task_smooth == smooth {
            return;
        }
        self.blink_task_smooth = smooth;
        self.blink_epoch = Instant::now();
        self.cursor_blink_on = true;
        self.cursor_blink_alpha = 1.0;
        let window_handle = self.window_handle;

        if smooth {
            // 30Hz smooth asymmetric fade blink; stops completely after 10s idle or occlusion (0 FPS).
            self._blink_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(CADENCE_30HZ).await;
                    let occluded = window_handle
                        .update(cx, |_, window, _| is_macos_window_occluded(window))
                        .unwrap_or(false);
                    let mut keep_running = true;
                    let ok = this.update(cx, |v, cx| {
                        let (cursor_blink, smooth_blink, reduce_motion) = {
                            let s = &cx.global::<AppThemeState>().settings;
                            (s.cursor_blink, s.cursor_smooth_blink, s.reduce_motion)
                        };
                        if occluded
                            || !cursor_blink
                            || !smooth_blink
                            || reduce_motion
                            || !v.is_focused
                            || !v.is_tab_visible
                            || !v.window_active
                            || !v.frame_pacer.should_blink()
                        {
                            let changed =
                                !v.cursor_blink_on || (v.cursor_blink_alpha - 1.0).abs() > 0.002;
                            v.window_occluded = occluded;
                            v.cursor_blink_on = true;
                            v.cursor_blink_alpha = 1.0;
                            v._blink_task = None;
                            keep_running = false;
                            if changed && !occluded {
                                cx.notify();
                            }
                            return;
                        }
                        let elapsed_ms = v.blink_epoch.elapsed().as_secs_f32() * 1000.0;
                        let next_alpha = smooth_blink_alpha(elapsed_ms);
                        if (next_alpha - v.cursor_blink_alpha).abs() > 0.002 {
                            v.cursor_blink_alpha = next_alpha;
                            v.cursor_blink_on = next_alpha > 0.004;
                            cx.notify();
                        }
                    });
                    if ok.is_err() || !keep_running {
                        break;
                    }
                }
            }));
        } else {
            // Classic binary step blink (530ms); also stops completely after 10s idle or occlusion.
            self._blink_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(530))
                        .await;
                    let occluded = window_handle
                        .update(cx, |_, window, _| is_macos_window_occluded(window))
                        .unwrap_or(false);
                    let mut keep_running = true;
                    let ok = this.update(cx, |v, cx| {
                        let (cursor_blink, smooth_blink, reduce_motion) = {
                            let s = &cx.global::<AppThemeState>().settings;
                            (s.cursor_blink, s.cursor_smooth_blink, s.reduce_motion)
                        };
                        if occluded
                            || !cursor_blink
                            || smooth_blink
                            || reduce_motion
                            || !v.is_focused
                            || !v.is_tab_visible
                            || !v.window_active
                            || !v.frame_pacer.should_blink()
                        {
                            let changed =
                                !v.cursor_blink_on || (v.cursor_blink_alpha - 1.0).abs() > 0.002;
                            v.window_occluded = occluded;
                            v.cursor_blink_on = true;
                            v.cursor_blink_alpha = 1.0;
                            v._blink_task = None;
                            keep_running = false;
                            if changed && !occluded {
                                cx.notify();
                            }
                            return;
                        }
                        v.cursor_blink_on = !v.cursor_blink_on;
                        v.cursor_blink_alpha = if v.cursor_blink_on { 1.0 } else { 0.0 };
                        cx.notify();
                    });
                    if ok.is_err() || !keep_running {
                        break;
                    }
                }
            }));
        }
    }

    fn reset_blink_solid(&mut self, cx: &mut Context<Self>) {
        self.frame_pacer.note_input();
        self.cursor_blink_on = true;
        self.cursor_blink_alpha = 1.0;
        self.blink_epoch = Instant::now();
        let s = cx.global::<AppThemeState>().settings.clone();
        if s.cursor_blink && !s.reduce_motion {
            self._blink_task = None;
            self.sync_cursor_blink_task(&s, cx);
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

    fn start_search(&mut self, scroll_to_first: bool, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_generation = self.search_generation.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Arc::clone(&cancel);

        if self.find_query.is_empty() {
            self._search_task = None;
            self._live_search_throttle_task = None;
            self.search_matches = Arc::new(Vec::new());
            self.find_error = None;
            self.active_match_idx = 0;
            self.search_rev = self.search_rev.wrapping_add(1);
            cx.notify();
            return;
        }

        let generation = self.search_generation;
        let query = self.find_query.clone();
        let opts = SearchOptions {
            case_sensitive: self.find_case_sensitive,
            regex: self.find_regex,
        };
        let engine = Arc::clone(&self.engine);
        self.last_live_search_at = Some(Instant::now());

        self._search_task = Some(cx.spawn(async move |this, cx| {
            let cancel_bg = Arc::clone(&cancel);
            let result = cx
                .background_executor()
                .spawn(async move {
                    engine.search_with_options_cancellable(&query, opts, &cancel_bg)
                })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update(cx, |view, cx| {
                if view.search_generation != generation || !view.find_open {
                    return;
                }
                match result {
                    Ok(hits) => {
                        view.search_matches = Arc::new(hits);
                        view.find_error = None;
                        if view.active_match_idx >= view.search_matches.len() {
                            view.active_match_idx = 0;
                        }
                        if scroll_to_first
                            && let Some(first) = view.search_matches.first()
                        {
                            view.engine.scroll_to_line(first.line);
                        }
                    }
                    Err(err) => {
                        view.search_matches = Arc::new(Vec::new());
                        view.active_match_idx = 0;
                        view.find_error = Some(err);
                    }
                }
                view.search_rev = view.search_rev.wrapping_add(1);
                cx.notify();
            });
        }));
    }

    fn schedule_throttled_live_search(&mut self, cx: &mut Context<Self>) {
        const LIVE_SEARCH_MIN_INTERVAL: Duration = Duration::from_millis(250);
        if !self.find_open || self.find_query.is_empty() {
            return;
        }
        let elapsed = self.last_live_search_at.map(|t| t.elapsed());
        if elapsed.is_none_or(|e| e >= LIVE_SEARCH_MIN_INTERVAL) {
            self._live_search_throttle_task = None;
            self.start_search(false, cx);
        } else if self._live_search_throttle_task.is_none() {
            let remaining = LIVE_SEARCH_MIN_INTERVAL.saturating_sub(elapsed.unwrap());
            self._live_search_throttle_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(remaining).await;
                let _ = this.update(cx, |view, cx| {
                    view._live_search_throttle_task = None;
                    if view.find_open && !view.find_query.is_empty() {
                        view.start_search(false, cx);
                    }
                });
            }));
        }
    }

    pub fn toggle_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = !self.find_open;
        if !self.find_open {
            self.search_cancel.store(true, Ordering::Relaxed);
            self.search_generation = self.search_generation.wrapping_add(1);
            self._search_task = None;
            self._live_search_throttle_task = None;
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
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
                self.start_search(false, cx);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if !ks.modifiers.platform && !ks.modifiers.control
                && let Some(ch) = ks.key_char.as_deref()
            {
                self.find_query.push_str(ch);
                self.start_search(true, cx);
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
        self.window_occluded = is_macos_window_occluded(window);
        let s = cx.global::<AppThemeState>().settings.clone();
        self.sync_cursor_blink_task(&s, cx);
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
            self.frame_pacer.note_input();
            self.scroll_from_scrollbar_y(event.position.y);
            cx.notify();
            return;
        }
        if self.selecting {
            self.frame_pacer.note_input();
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

    fn apply_scroll_lines(&self, lines: i32, pos: Point<Pixels>) {
        if lines == 0 {
            return;
        }
        let mode = self.engine.mode();
        let mods = KeyModifiers::default();
        if should_report_mouse(mode, mods) {
            let (pt, _) = self.grid_point_from_window(pos);
            let btn = if lines > 0 {
                CoreMouseButton::WheelUp
            } else {
                CoreMouseButton::WheelDown
            };
            let steps = lines.unsigned_abs().min(5);
            for _ in 0..steps {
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
            }
        } else {
            self.engine.scroll_display(lines);
        }
    }

    fn apply_resampled_pixels(&mut self, delta_px: f32) -> bool {
        let line_h = f32::from(self.metrics.lock().line_height);
        let lines = accumulate_scroll_lines(&mut self.scroll_line_remainder, delta_px, line_h);
        if lines != 0 {
            self.apply_scroll_lines(lines, self.last_scroll_pos);
            true
        } else {
            false
        }
    }

    fn sample_resampled_scroll(&mut self, now: Instant) -> bool {
        let sampled_px = self.scroll_resampler.sample(now);
        self.apply_resampled_pixels(sampled_px)
    }

    /// Drains all queued trackpad scroll delta immediately before clicks/keystrokes so
    /// non-scroll input never overtakes pending scroll motion.
    fn flush_pending_scroll(&mut self) -> bool {
        let remaining_px = self.scroll_resampler.flush();
        let line_h = f32::from(self.metrics.lock().line_height).max(12.0);
        let total_lines = self.scroll_line_remainder + remaining_px / line_h;
        self.scroll_line_remainder = 0.0;
        let lines = total_lines.round() as i32;
        if lines != 0 {
            self.apply_scroll_lines(lines, self.last_scroll_pos);
            true
        } else {
            false
        }
    }

    fn handle_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.frame_pacer.note_input();
        self.last_scroll_pos = event.position;
        let speed = (cx.global::<AppThemeState>().settings.scroll_speed_percent as f32 / 100.0)
            .clamp(0.5, 2.5);
        match event.delta {
            ScrollDelta::Lines(p) => {
                self.flush_pending_scroll();
                let lines = (p.y * 3.0 * speed).round() as i32;
                if lines != 0 {
                    self.apply_scroll_lines(lines, event.position);
                    cx.notify();
                }
            }
            ScrollDelta::Pixels(p) => {
                let now = Instant::now();
                let delta_px = f32::from(p.y) * speed;
                self.scroll_resampler.push(now, delta_px);
                let moved = self.sample_resampled_scroll(now);
                let pending = self.scroll_resampler.has_pending();
                if pending {
                    window.request_animation_frame();
                }
                if moved || pending {
                    cx.notify();
                }
            }
        }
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
        self.marked_text = None;
        if self.find_open {
            self.find_query.push_str(text);
            self.start_search(true, cx);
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
        self.flush_pending_scroll();
        self.frame_pacer.note_input();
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
        let m = *self.metrics.lock();
        if f32::from(m.cell_width) <= 0.0 || f32::from(m.line_height) <= 0.0 {
            return None;
        }
        let origin = gpui_kit::point(
            m.content_origin.x + m.cell_width * (m.cursor_col as f32),
            m.content_origin.y + m.line_height * (m.cursor_row as f32),
        );
        Some(Bounds::new(
            origin,
            gpui_kit::size(m.cell_width, m.line_height),
        ))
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
        if self.scroll_resampler.has_pending() {
            let now = Instant::now();
            self.sample_resampled_scroll(now);
            if self.scroll_resampler.has_pending() {
                window.request_animation_frame();
            }
        }

        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let is_focused = self.focus_handle.is_focused(window);
        let occluded = is_macos_window_occluded(window);
        if self.window_occluded != occluded {
            self.window_occluded = occluded;
            self.sync_cursor_blink_task(&settings, cx);
        }
        let is_dark = tokens.is_dark;

        let top_clearance_base = match settings.layout {
            term_core::LayoutMode::Float => 54.0,
            term_core::LayoutMode::Rail
                if settings.rail_side == term_core::RailSide::Right =>
            {
                34.0
            }
            _ => 0.0,
        };
        let overlay_top_clearance = if top_clearance_base > 0.0 {
            let m = *self.metrics.lock();
            let clear = px(top_clearance_base);
            if f32::from(m.pane_size.height) <= 0.0 {
                clear
            } else if m.pane_origin.y < clear {
                clear - m.pane_origin.y
            } else {
                gpui_kit::px(0.0)
            }
        } else {
            gpui_kit::px(0.0)
        };

        let blink_active = settings.cursor_blink && !settings.reduce_motion;
        let blink_alpha = if !is_focused || !blink_active {
            1.0
        } else if settings.cursor_smooth_blink {
            self.cursor_blink_alpha.clamp(0.0, 1.0)
        } else if self.cursor_blink_on {
            1.0
        } else {
            0.0
        };
        let cursor_glide_enabled = settings.cursor_glide
            && !settings.reduce_motion
            && is_focused
            && self.is_tab_visible
            && self.window_active
            && !occluded;
        let (glide_from, glide_progress) = if cursor_glide_enabled {
            self.prepaint_cache
                .lock()
                .cursor_glide
                .peek(Instant::now())
        } else {
            (None, 1.0)
        };

        let overlay = TerminalOverlayProps {
            is_focused,
            cursor_blink_on: self.cursor_blink_on || !blink_active,
            search_matches: Arc::clone(&self.search_matches),
            search_rev: self.search_rev,
            active_match_idx: self.active_match_idx,
            marked_text: self.marked_text.clone().map(SharedString::from),
            hovered_link: self.hovered_link.as_ref().map(|h| (h.row, h.cols.clone())),
            scrollbar_visibility: settings.scrollbar_visibility,
            scrollbar_hovered: self.scrollbar_hovered,
            dragging_scrollbar: self.dragging_scrollbar,
            top_clearance_px: top_clearance_base,
            font_ligatures: settings.font_ligatures,
            soft_block: settings.cursor_shape == CursorStyleSetting::SoftBlock,
            blink_alpha,
            glide_from,
            glide_progress,
            cursor_glide_enabled,
            pointer_shape: settings.pointer_shape,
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
                let top_offset = if f32::from(overlay_top_clearance) > 0.0 {
                    px(10.0) + overlay_top_clearance
                } else {
                    px(10.0)
                };
                el.child(
                    div()
                        .id("terminal-paste-guard")
                        .absolute()
                        .top(top_offset)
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
                let find_top = if f32::from(overlay_top_clearance) > 0.0 {
                    px(10.0) + overlay_top_clearance
                } else {
                    px(8.0)
                };
                el.child(
                    div()
                        .id("terminal-find-bar")
                        .absolute()
                        .top(find_top)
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
                                    this.start_search(false, cx);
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
                                    this.start_search(false, cx);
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

/// Accumulates fractional pixel scroll deltas into integer terminal rows without
/// dropping sub-line trackpad increments across 120 Hz resampled frames.
#[inline]
pub(crate) fn accumulate_scroll_lines(remainder: &mut f32, delta_px: f32, line_height: f32) -> i32 {
    if delta_px == 0.0 || !delta_px.is_finite() {
        return 0;
    }
    let lh = line_height.max(12.0);
    *remainder += delta_px / lh;
    let lines = remainder.trunc() as i32;
    *remainder -= lines as f32;
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_preview_normalizes_newlines_and_truncates() {
        assert_eq!(paste_preview("echo hi\r\nnext"), "echo hi ↵ next");
        let long = "a".repeat(200);
        let p = paste_preview(&long);
        assert!(p.ends_with('…'));
        assert!(p.chars().count() <= 151);
    }

    #[test]
    fn accumulate_scroll_lines_conserves_fractional_120hz_deltas() {
        let mut rem = 0.0f32;
        let mut total_lines = 0i32;
        // 17 frames of +6px each = 102px = exactly 6 lines at line_height=17px.
        for _ in 0..17 {
            total_lines += accumulate_scroll_lines(&mut rem, 6.0, 17.0);
        }
        assert_eq!(total_lines, 6);
        assert!(rem.abs() < 1e-4);
    }

    #[test]
    fn smooth_blink_alpha_clamps_and_follows_asymmetric_phases() {
        // Hold-on plateau right after input/focus.
        assert_eq!(smooth_blink_alpha(0.0), 1.0);
        assert_eq!(smooth_blink_alpha(419.0), 1.0);

        // Soft fade-out phase (420..660ms) is monotonically decreasing within (0, 1).
        let fade_out_early = smooth_blink_alpha(480.0);
        let fade_out_mid = smooth_blink_alpha(540.0);
        let fade_out_late = smooth_blink_alpha(600.0);
        assert!(fade_out_early < 1.0 && fade_out_early > fade_out_mid);
        assert!(fade_out_mid > fade_out_late && fade_out_late > 0.0);

        // Hold-off plateau (660..920ms).
        assert_eq!(smooth_blink_alpha(660.0), 0.0);
        assert_eq!(smooth_blink_alpha(919.0), 0.0);

        // Fast fade-in phase (920..1040ms) is monotonically increasing within (0, 1).
        let fade_in_early = smooth_blink_alpha(950.0);
        let fade_in_mid = smooth_blink_alpha(980.0);
        let fade_in_late = smooth_blink_alpha(1010.0);
        assert!(fade_in_early > 0.0 && fade_in_early < fade_in_mid);
        assert!(fade_in_mid < fade_in_late && fade_in_late < 1.0);

        // Periodic wrap & invalid inputs stay clamped in 0.0..=1.0.
        assert_eq!(smooth_blink_alpha(BLINK_CYCLE_MS), 1.0);
        assert_eq!(smooth_blink_alpha(-10.0), 1.0);
        assert_eq!(smooth_blink_alpha(f32::NAN), 1.0);
    }
}
