use crate::osc::{OscEvent, OscScanner, OscUrgency};
use crate::prompt_render::{native_prompt_config_path, should_use_native_prompt};
use crate::selection;
use crate::settings::{
    AppSettings, CursorStyleSetting, DEFAULT_SEMANTIC_ESCAPE_CHARS, TerminalPromptSettings,
};
use crate::split_tree::PaneId;
use crate::workspace::TabId;
use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, CursorStyle, Processor};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use regex::RegexBuilder;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct TerminalSpawnConfig {
    pub cwd: PathBuf,
    pub shell: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback_lines: usize,
    pub cursor_shape: CursorStyleSetting,
    pub cursor_blink: bool,
    pub semantic_escape_chars: String,
    pub prompt: TerminalPromptSettings,
    pub pane_id: Option<PaneId>,
    pub tab_id: Option<TabId>,
    pub notify_sock: Option<PathBuf>,
}

impl TerminalSpawnConfig {
    pub fn from_settings(cwd: PathBuf, settings: &AppSettings) -> Self {
        Self {
            cwd,
            shell: settings.default_shell.clone(),
            cols: 100,
            rows: 30,
            scrollback_lines: settings.scrollback_lines,
            cursor_shape: settings.cursor_shape,
            cursor_blink: settings.cursor_blink,
            semantic_escape_chars: settings.semantic_escape_chars.clone(),
            prompt: settings.prompt.clone(),
            pane_id: None,
            tab_id: None,
            notify_sock: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalLinkTarget {
    Url(String),
    FileLine { path: String, line: usize },
}

#[derive(Debug, Clone)]
pub enum TerminalNotification {
    Title(String),
    ResetTitle,
    CwdChanged(PathBuf),
    Bell,
    Notification {
        title: Option<String>,
        body: String,
        urgency: OscUrgency,
    },
    Progress {
        state: u8,
        percent: Option<u8>,
    },
    ClipboardStore(String),
    Exited(Option<i32>),
    OutputActivity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: i32,
    pub start_col: usize,
    pub end_col: usize,
}

#[derive(Debug, Clone)]
pub struct RenderCell {
    pub c: char,
    pub zerowidth: Option<Vec<char>>,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub selected: bool,
    pub search_match: bool,
    pub search_active: bool,
}

#[derive(Debug, Clone)]
pub struct RenderRow {
    pub cells: Vec<RenderCell>,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderCursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
    pub visible: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub display_offset: usize,
    pub history_size: usize,
    pub mode: TermMode,
    pub cursor: RenderCursor,
    pub grid: Vec<RenderRow>,
}

struct TermDimensions {
    cols: usize,
    rows: usize,
}

impl Dimensions for TermDimensions {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone)]
struct TermEventProxy {
    events: Arc<Mutex<Vec<TerminalNotification>>>,
    pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    wakeup_pending: Arc<AtomicBool>,
    live_title: Arc<Mutex<Option<String>>>,
}

impl TermEventProxy {
    fn trigger_wakeup(&self) {
        if !self.wakeup_pending.swap(true, Ordering::AcqRel) {
            (self.wakeup_cb)();
        }
    }
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::Title(title) => {
                *self.live_title.lock() = Some(title.clone());
                self.events.lock().push(TerminalNotification::Title(title));
                self.trigger_wakeup();
            }
            Event::ResetTitle => {
                *self.live_title.lock() = None;
                self.events.lock().push(TerminalNotification::ResetTitle);
                self.trigger_wakeup();
            }
            Event::Bell => {
                self.events.lock().push(TerminalNotification::Bell);
                self.trigger_wakeup();
            }
            Event::ClipboardStore(_, data) => {
                self.events
                    .lock()
                    .push(TerminalNotification::ClipboardStore(data));
                self.trigger_wakeup();
            }
            Event::PtyWrite(text) => {
                if let Some(writer) = self.pty_writer.lock().as_mut() {
                    let _ = writer.write_all(text.as_bytes());
                    let _ = writer.flush();
                }
            }
            Event::Wakeup => {
                self.trigger_wakeup();
            }
            _ => {}
        }
    }
}

fn to_cursor_shape(setting: CursorStyleSetting) -> CursorShape {
    match setting {
        CursorStyleSetting::Block => CursorShape::Block,
        CursorStyleSetting::Beam => CursorShape::Beam,
        CursorStyleSetting::Underline => CursorShape::Underline,
    }
}

/// Counts visible non-whitespace characters after stripping ANSI escape sequences.
fn count_visible_non_ws_bytes(chunk: &[u8]) -> usize {
    #[derive(Clone, Copy)]
    enum State {
        Ground,
        Esc,
        Csi,
        Osc,
        OscEsc,
    }
    let mut state = State::Ground;
    let mut visible = 0usize;
    for &b in chunk {
        match state {
            State::Ground => match b {
                0x1b => state = State::Esc,
                0x00..=0x20 | 0x7f => {}
                _ => visible += 1,
            },
            State::Esc => match b {
                b'[' => state = State::Csi,
                b']' => state = State::Osc,
                _ => state = State::Ground,
            },
            State::Csi => {
                if (0x40..=0x7e).contains(&b) {
                    state = State::Ground;
                }
            }
            State::Osc => match b {
                0x07 => state = State::Ground,
                0x1b => state = State::OscEsc,
                _ => {}
            },
            State::OscEsc => state = if b == b'\\' { State::Ground } else { State::Osc },
        }
    }
    visible
}

/// Filters out user-typing echoes, escape-only redraws, and idle TUI refreshes so interactive
/// TUIs never falsely flash "running".
pub fn should_report_output_activity(chunk: &[u8], mode: TermMode, ms_since_input: u64) -> bool {
    if ms_since_input < 450 {
        return false;
    }
    let visible = count_visible_non_ws_bytes(chunk);
    if visible == 0 {
        return false;
    }
    let interactive_tui = mode.intersects(
        TermMode::ALT_SCREEN
            | TermMode::MOUSE_MODE
            | TermMode::FOCUS_IN_OUT
            | TermMode::KITTY_KEYBOARD_PROTOCOL,
    );
    if interactive_tui {
        return ms_since_input >= 650 && visible >= 128;
    }
    true
}

pub struct TerminalEngine {
    term: Arc<FairMutex<Term<TermEventProxy>>>,
    processor: Arc<Mutex<Processor>>,
    osc_scanner: Arc<Mutex<OscScanner>>,
    events: Arc<Mutex<Vec<TerminalNotification>>>,
    pty_master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    child: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>,
    wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    wakeup_pending: Arc<AtomicBool>,
    live_title: Arc<Mutex<Option<String>>>,
    live_cwd: Arc<Mutex<PathBuf>>,
    exited: Arc<AtomicBool>,
    last_input_ms: Arc<AtomicU64>,
    grid_revision: Arc<AtomicU64>,
}

impl TerminalEngine {
    pub fn new_headless(cols: usize, rows: usize, scrollback_lines: usize) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> = Arc::new(Mutex::new(None));
        let wakeup_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let live_title = Arc::new(Mutex::new(None));
        let live_cwd = Arc::new(Mutex::new(PathBuf::from("/")));

        let proxy = TermEventProxy {
            events: Arc::clone(&events),
            pty_writer: Arc::clone(&pty_writer),
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            live_title: Arc::clone(&live_title),
        };
        let config = TermConfig {
            scrolling_history: scrollback_lines,
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        let dims = TermDimensions {
            cols: cols.max(2),
            rows: rows.max(1),
        };
        Self {
            term: Arc::new(FairMutex::new(Term::new(config, &dims, proxy))),
            processor: Arc::new(Mutex::new(Processor::new())),
            osc_scanner: Arc::new(Mutex::new(OscScanner::new())),
            events,
            pty_master: Arc::new(Mutex::new(None)),
            pty_writer,
            child: Arc::new(Mutex::new(None)),
            wakeup_cb,
            wakeup_pending,
            live_title,
            live_cwd,
            exited: Arc::new(AtomicBool::new(false)),
            last_input_ms: Arc::new(AtomicU64::new(0)),
            grid_revision: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn spawn(
        cfg: TerminalSpawnConfig,
        wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let cols = cfg.cols.max(2);
        let rows = cfg.rows.max(1);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to open PTY pair")?;

        let shell_path = cfg
            .shell
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "/bin/zsh".to_string());

        let mut cmd = CommandBuilder::new(&shell_path);
        if shell_path.ends_with("zsh") || shell_path.ends_with("bash") || shell_path.ends_with("fish") {
            cmd.arg("-l");
        }
        let spawn_dir = if cfg.cwd.is_dir() {
            cfg.cwd.clone()
        } else {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        };
        cmd.cwd(&spawn_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "term-emu");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if let Some(pid) = cfg.pane_id {
            cmd.env("TERMEMU_PANE_ID", pid.0.to_string());
        }
        if let Some(tid) = cfg.tab_id {
            cmd.env("TERMEMU_TAB_ID", tid.0.to_string());
        }
        if let Some(sock) = &cfg.notify_sock {
            cmd.env("TERMEMU_NOTIFY_SOCK", sock.to_string_lossy().as_ref());
        }
        // Sync Native Prompt Studio files and inject non-invasive zsh ZDOTDIR shim
        let _ = crate::prompt_render::write_native_prompt_config(&cfg.prompt);
        let _ = write_native_prompt_env(&cfg.prompt);
        if let Ok(exe) = std::env::current_exe() {
            cmd.env("TERM_EMU_BIN", exe);
        }
        if let Some(cfg_path) = native_prompt_config_path() {
            cmd.env("TERM_EMU_PROMPT_CONFIG", cfg_path);
        }
        if let Some(env_path) = native_prompt_env_path() {
            cmd.env("TERM_EMU_PROMPT_ENV_FILE", env_path);
        }
        if shell_path.ends_with("zsh")
            && let Ok(shim_dir) = ensure_zsh_integration_dir()
        {
            if let Ok(orig_zdotdir) = std::env::var("ZDOTDIR")
                && !orig_zdotdir.is_empty()
                && Path::new(&orig_zdotdir) != shim_dir.as_path()
            {
                cmd.env("TERM_EMU_ORIG_ZDOTDIR", orig_zdotdir);
            }
            cmd.env("ZDOTDIR", shim_dir);
        }
        if std::env::var("LANG").is_err() {
            cmd.env("LANG", "en_US.UTF-8");
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn shell {shell_path}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone PTY reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to take PTY writer")?;

        let events = Arc::new(Mutex::new(Vec::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> =
            Arc::new(Mutex::new(Some(writer)));
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let live_title = Arc::new(Mutex::new(None));
        let live_cwd = Arc::new(Mutex::new(spawn_dir));
        let exited = Arc::new(AtomicBool::new(false));
        let last_input_ms = Arc::new(AtomicU64::new(0));
        let grid_revision = Arc::new(AtomicU64::new(1));

        let proxy = TermEventProxy {
            events: Arc::clone(&events),
            pty_writer: Arc::clone(&pty_writer),
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            live_title: Arc::clone(&live_title),
        };
        let term_config = TermConfig {
            scrolling_history: cfg.scrollback_lines,
            default_cursor_style: CursorStyle {
                shape: to_cursor_shape(cfg.cursor_shape),
                blinking: cfg.cursor_blink,
            },
            semantic_escape_chars: if cfg.semantic_escape_chars.is_empty() {
                DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string()
            } else {
                cfg.semantic_escape_chars.clone()
            },
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        let dims = TermDimensions {
            cols: cols as usize,
            rows: rows as usize,
        };
        let term = Arc::new(FairMutex::new(Term::new(term_config, &dims, proxy)));
        let processor = Arc::new(Mutex::new(Processor::new()));
        let osc_scanner = Arc::new(Mutex::new(OscScanner::new()));
        let child_arc: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>> =
            Arc::new(Mutex::new(Some(child)));

        {
            let term = Arc::clone(&term);
            let processor = Arc::clone(&processor);
            let osc_scanner = Arc::clone(&osc_scanner);
            let events = Arc::clone(&events);
            let live_cwd = Arc::clone(&live_cwd);
            let wakeup_cb = Arc::clone(&wakeup_cb);
            let wakeup_pending = Arc::clone(&wakeup_pending);
            let child_arc = Arc::clone(&child_arc);
            let exited = Arc::clone(&exited);
            let grid_revision = Arc::clone(&grid_revision);

            thread::Builder::new()
                .name("pane-pty-reader".to_string())
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let chunk = &buf[..n];
                                let osc_events = osc_scanner.lock().advance(chunk);
                                {
                                    let mut proc = processor.lock();
                                    let mut term_guard = term.lock();
                                    proc.advance(&mut *term_guard, chunk);
                                }
                                grid_revision.fetch_add(1, Ordering::Release);
                                if !osc_events.is_empty() {
                                    let mut ev = events.lock();
                                    for oe in osc_events {
                                        match oe {
                                            OscEvent::CwdChanged(path) => {
                                                *live_cwd.lock() = path.clone();
                                                ev.push(TerminalNotification::CwdChanged(path));
                                            }
                                            OscEvent::Notification {
                                                title,
                                                body,
                                                urgency,
                                            } => {
                                                ev.push(TerminalNotification::Notification {
                                                    title,
                                                    body,
                                                    urgency,
                                                });
                                            }
                                            OscEvent::Progress { state, percent } => {
                                                ev.push(TerminalNotification::Progress {
                                                    state,
                                                    percent,
                                                });
                                            }
                                            OscEvent::Bell => {}
                                        }
                                    }
                                }
                                if !wakeup_pending.swap(true, Ordering::AcqRel) {
                                    (wakeup_cb)();
                                }
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }

                    let exit_code = child_arc
                        .lock()
                        .as_mut()
                        .and_then(|c| c.wait().ok())
                        .map(|status| status.exit_code() as i32);
                    exited.store(true, Ordering::Release);
                    events.lock().push(TerminalNotification::Exited(exit_code));
                    wakeup_pending.store(false, Ordering::Release);
                    (wakeup_cb)();
                })
                .context("failed to spawn PTY reader thread")?;
        }

        Ok(Self {
            term,
            processor,
            osc_scanner,
            events,
            pty_master: Arc::new(Mutex::new(Some(pair.master))),
            pty_writer,
            child: child_arc,
            wakeup_cb,
            wakeup_pending,
            live_title,
            live_cwd,
            exited,
            last_input_ms,
            grid_revision,
        })
    }

    pub fn grid_revision(&self) -> u64 {
        self.grid_revision.load(Ordering::Acquire)
    }

    pub fn advance_bytes(&self, bytes: &[u8]) {
        let osc_events = self.osc_scanner.lock().advance(bytes);
        {
            let mut proc = self.processor.lock();
            let mut term_guard = self.term.lock();
            proc.advance(&mut *term_guard, bytes);
        }
        self.grid_revision.fetch_add(1, Ordering::Release);
        let mut ev = self.events.lock();
        for oe in osc_events {
            match oe {
                OscEvent::CwdChanged(path) => {
                    *self.live_cwd.lock() = path.clone();
                    ev.push(TerminalNotification::CwdChanged(path));
                }
                OscEvent::Notification {
                    title,
                    body,
                    urgency,
                } => {
                    ev.push(TerminalNotification::Notification {
                        title,
                        body,
                        urgency,
                    });
                }
                OscEvent::Progress { state, percent } => {
                    ev.push(TerminalNotification::Progress { state, percent });
                }
                OscEvent::Bell => {}
            }
        }
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.last_input_ms.store(now_unix_ms(), Ordering::Relaxed);
        if let Some(writer) = self.pty_writer.lock().as_mut() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    pub fn has_user_input(&self) -> bool {
        self.last_input_ms.load(Ordering::Relaxed) > 0
    }

    pub fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let dims = TermDimensions {
            cols: cols as usize,
            rows: rows as usize,
        };
        {
            let mut term = self.term.lock();
            if term.columns() == dims.cols && term.screen_lines() == dims.rows {
                return;
            }
            term.resize(dims);
        }
        self.grid_revision.fetch_add(1, Ordering::Release);
        if let Some(master) = self.pty_master.lock().as_ref() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: cols.saturating_mul(cell_width),
                pixel_height: rows.saturating_mul(cell_height),
            });
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn title(&self) -> Option<String> {
        self.live_title.lock().clone()
    }

    pub fn cwd(&self) -> PathBuf {
        self.live_cwd.lock().clone()
    }

    pub fn drain_notifications(&self) -> Vec<TerminalNotification> {
        self.wakeup_pending.store(false, Ordering::Release);
        std::mem::take(&mut *self.events.lock())
    }

    pub fn scroll_display(&self, delta: i32) {
        if delta == 0 {
            return;
        }
        self.term.lock().scroll_display(Scroll::Delta(delta));
        self.grid_revision.fetch_add(1, Ordering::Release);
        (self.wakeup_cb)();
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
        self.grid_revision.fetch_add(1, Ordering::Release);
        (self.wakeup_cb)();
    }

    pub fn scroll_to_offset(&self, target_offset: usize) {
        let mut term = self.term.lock();
        let history = term.grid().history_size();
        let clamped = target_offset.min(history) as i32;
        let cur = term.grid().display_offset() as i32;
        let delta = clamped - cur;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
            self.grid_revision.fetch_add(1, Ordering::Release);
        }
        drop(term);
        (self.wakeup_cb)();
    }

    pub fn scroll_to_line(&self, line: i32) {
        let mut term = self.term.lock();
        let rows = term.screen_lines() as i32;
        let history = term.grid().history_size() as i32;
        let target_offset = (-line + rows / 2).clamp(0, history);
        let cur = term.grid().display_offset() as i32;
        let delta = target_offset - cur;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
            self.grid_revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn start_selection(&self, kind: SelectionType, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::start_selection(&mut term, kind, point, side);
        self.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn update_selection(&self, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::update_selection(&mut term, point, side);
        self.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
        self.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    pub fn search(&self, query: &str) -> Vec<SearchMatch> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        self.search_with_options(needle, SearchOptions::default())
            .unwrap_or_default()
    }

    pub fn search_with_options(
        &self,
        query: &str,
        options: SearchOptions,
    ) -> Result<Vec<SearchMatch>, String> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let compiled_regex = if options.regex {
            Some(
                RegexBuilder::new(query)
                    .case_insensitive(!options.case_sensitive)
                    .build()
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        let needle_lower = if !options.case_sensitive {
            query.to_lowercase()
        } else {
            query.to_string()
        };

        let term = self.term.lock();
        let grid = term.grid();
        let history = grid.history_size() as i32;
        let screen_lines = grid.screen_lines() as i32;
        let cols = grid.columns();
        let mut matches = Vec::new();

        for line_idx in (-history)..screen_lines {
            let row = &grid[Line(line_idx)];
            let mut text = String::with_capacity(cols);
            let mut col_offsets = Vec::with_capacity(cols + 1);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                col_offsets.push((text.len(), col));
                text.push(cell.c);
            }
            col_offsets.push((text.len(), cols));

            if let Some(re) = &compiled_regex {
                for m in re.find_iter(&text) {
                    if m.start() == m.end() {
                        continue;
                    }
                    let start_col = col_offsets
                        .iter()
                        .find(|(off, _)| *off >= m.start())
                        .map_or(0, |(_, c)| *c);
                    let end_col = col_offsets
                        .iter()
                        .find(|(off, _)| *off >= m.end())
                        .map_or(cols, |(_, c)| *c);
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col: end_col.max(start_col + 1),
                    });
                    if matches.len() >= 2000 {
                        return Ok(matches);
                    }
                }
            } else {
                let haystack = if options.case_sensitive {
                    text.clone()
                } else {
                    text.to_lowercase()
                };
                let mut start = 0;
                while let Some(pos) = haystack[start..].find(&needle_lower) {
                    let byte_start = start + pos;
                    let byte_end = byte_start + needle_lower.len();
                    let start_col = col_offsets
                        .iter()
                        .find(|(off, _)| *off >= byte_start)
                        .map_or(0, |(_, c)| *c);
                    let end_col = col_offsets
                        .iter()
                        .find(|(off, _)| *off >= byte_end)
                        .map_or(cols, |(_, c)| *c);
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col: end_col.max(start_col + 1),
                    });
                    start = byte_end;
                    if matches.len() >= 2000 {
                        return Ok(matches);
                    }
                }
            }
        }
        Ok(matches)
    }

    pub fn line_text_at_viewport_row(&self, viewport_row: usize) -> Option<String> {
        let term = self.term.lock();
        let rows = term.screen_lines();
        if viewport_row >= rows {
            return None;
        }
        let cols = term.columns();
        let display_offset = term.grid().display_offset() as i32;
        let grid_line = Line(viewport_row as i32 - display_offset);
        let row = &term.grid()[grid_line];
        let mut out = String::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(cell.c);
        }
        Some(out)
    }

    pub fn extract_selection_trimmed(&self, trim_trailing: bool) -> Option<String> {
        let raw = self.selected_text()?;
        if !trim_trailing {
            return Some(raw);
        }
        let trimmed = raw
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn is_running(&self) -> bool {
        !self.exited.load(Ordering::Acquire) && self.has_user_input()
    }

    pub fn update_runtime_options(
        &self,
        shape: CursorStyleSetting,
        blinking: bool,
        scrollback_lines: usize,
        semantic_escape_chars: &str,
    ) {
        let mut term = self.term.lock();
        let config = TermConfig {
            scrolling_history: scrollback_lines,
            default_cursor_style: CursorStyle {
                shape: to_cursor_shape(shape),
                blinking,
            },
            semantic_escape_chars: if semantic_escape_chars.is_empty() {
                DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string()
            } else {
                semantic_escape_chars.to_string()
            },
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        term.set_options(config);
        self.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn snapshot(
        &self,
        search_matches: &[SearchMatch],
        active_match: Option<usize>,
    ) -> TerminalSnapshot {
        let term = self.term.lock();
        let content = term.renderable_content();
        let cols = term.columns();
        let rows = term.screen_lines();
        let display_offset = content.display_offset;
        let history_size = term.grid().history_size();
        let mode = content.mode;
        let selection_range = content.selection;

        let cursor_point = content.cursor.point;
        let cursor_row_i32 = cursor_point.line.0 + display_offset as i32;
        let cursor_visible = content.cursor.shape != CursorShape::Hidden
            && cursor_row_i32 >= 0
            && (cursor_row_i32 as usize) < rows;

        let cursor = RenderCursor {
            row: cursor_row_i32.clamp(0, rows.saturating_sub(1) as i32) as usize,
            col: cursor_point.column.0.min(cols.saturating_sub(1)),
            shape: content.cursor.shape,
            visible: cursor_visible,
        };

        let mut grid = Vec::with_capacity(rows);
        for _ in 0..rows {
            grid.push(RenderRow {
                cells: vec![
                    RenderCell {
                        c: ' ',
                        zerowidth: None,
                        fg: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Foreground),
                        bg: Color::Named(alacritty_terminal::vte::ansi::NamedColor::Background),
                        flags: Flags::empty(),
                        selected: false,
                        search_match: false,
                        search_active: false,
                    };
                    cols
                ],
            });
        }

        for indexed in content.display_iter {
            let screen_row = indexed.point.line.0 + display_offset as i32;
            if screen_row < 0 || (screen_row as usize) >= rows {
                continue;
            }
            let col = indexed.point.column.0;
            if col >= cols {
                continue;
            }
            let selected = selection_range.is_some_and(|range| {
                range.contains_cell(&indexed, cursor_point, content.cursor.shape)
            });
            grid[screen_row as usize].cells[col] = RenderCell {
                c: indexed.cell.c,
                zerowidth: indexed.cell.zerowidth().map(|z| z.to_vec()),
                fg: indexed.cell.fg,
                bg: indexed.cell.bg,
                flags: indexed.cell.flags,
                selected,
                search_match: false,
                search_active: false,
            };
        }

        for (idx, m) in search_matches.iter().enumerate() {
            let screen_row = m.line + display_offset as i32;
            if screen_row < 0 || (screen_row as usize) >= rows {
                continue;
            }
            let is_active = active_match == Some(idx);
            let row = &mut grid[screen_row as usize];
            for col in m.start_col.min(cols)..m.end_col.min(cols) {
                row.cells[col].search_match = true;
                if is_active {
                    row.cells[col].search_active = true;
                }
            }
        }

        TerminalSnapshot {
            cols,
            rows,
            display_offset,
            history_size,
            mode,
            cursor,
            grid,
        }
    }

    pub fn kill(&self) {
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
        }
    }

    pub fn update_cursor_style(&self, shape: CursorStyleSetting, blink: bool, scrollback: usize) {
        let mut term = self.term.lock();
        let cfg = TermConfig {
            scrolling_history: scrollback,
            default_cursor_style: CursorStyle {
                shape: to_cursor_shape(shape),
                blinking: blink,
            },
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        term.set_options(cfg);
        self.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn default_cwd_fallback(cwd: &Path) -> PathBuf {
        if cwd.is_dir() {
            cwd.to_path_buf()
        } else {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        }
    }
}

impl Drop for TerminalEngine {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Extracts a clickable URL or `file:line` target AND its character column span at `col`.
pub fn extract_terminal_link_span_at_col(
    line: &str,
    col: usize,
) -> Option<(Range<usize>, TerminalLinkTarget)> {
    let chars: Vec<char> = line.chars().collect();
    let clicked = *chars.get(col)?;
    if clicked.is_whitespace() {
        return None;
    }

    let mut start = col;
    while start > 0 && chars.get(start - 1).is_some_and(|c| !c.is_whitespace()) {
        start -= 1;
    }
    let mut end = col + 1;
    while chars.get(end).is_some_and(|c| !c.is_whitespace()) {
        end += 1;
    }

    let leading = ['"', '\'', '`', '(', '[', '{', '<'];
    let trailing = [',', ';', '.', ':', ')', ']', '}', '>', '\'', '"', '`'];
    while start < end && leading.contains(&chars[start]) {
        start += 1;
    }
    while end > start && trailing.contains(&chars[end - 1]) {
        end -= 1;
    }
    if start >= end {
        return None;
    }

    let token: String = chars[start..end].iter().collect();
    if let Some(rest) = token
        .strip_prefix("https://")
        .or_else(|| token.strip_prefix("http://"))
    {
        if !rest.is_empty() {
            return Some((start..end, TerminalLinkTarget::Url(token)));
        }
        return None;
    }

    parse_file_line_target(&token).map(|target| (start..end, target))
}

pub fn extract_terminal_link_at_col(line: &str, col: usize) -> Option<TerminalLinkTarget> {
    extract_terminal_link_span_at_col(line, col).map(|(_, t)| t)
}

fn parse_file_line_target(token: &str) -> Option<TerminalLinkTarget> {
    let (left, last) = token.rsplit_once(':')?;
    let last_num = last.parse::<usize>().ok()?;
    let (path, line) = if let Some((path_candidate, line_str)) = left.rsplit_once(':')
        && let Ok(line_num) = line_str.parse::<usize>()
        && is_valid_file_path_candidate(path_candidate)
    {
        (path_candidate, line_num)
    } else {
        (left, last_num)
    };
    if line >= 1 && is_valid_file_path_candidate(path) {
        Some(TerminalLinkTarget::FileLine {
            path: path.to_string(),
            line,
        })
    } else {
        None
    }
}

fn is_valid_file_path_candidate(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && !path.contains("://")
        && (path.contains('/') || path.contains('.'))
}

/// Path to the live shell-readable native prompt environment file synced from `AppSettings::prompt`.
pub fn native_prompt_env_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("term-emu").join("native-prompt.env"))
}

fn sanitize_prompt_glyph(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\'' | '"' | '`' | '$' | '\\'))
        .take(8)
        .collect();
    if cleaned.is_empty() {
        "❯".to_string()
    } else {
        cleaned
    }
}

pub fn format_native_prompt_env(prompt: &TerminalPromptSettings) -> String {
    let active = should_use_native_prompt(prompt, dirs::home_dir().as_deref());
    let glyph = sanitize_prompt_glyph(&prompt.custom_prompt_glyph);
    format!(
        "TERM_EMU_NATIVE_PROMPT={}\nTERM_EMU_PROMPT_GLYPH='{}'\nTERM_EMU_PROMPT_BLANK_LINE={}\n",
        if active { 1 } else { 0 },
        glyph,
        if prompt.blank_line { 1 } else { 0 },
    )
}

pub fn write_native_prompt_env(prompt: &TerminalPromptSettings) -> Result<()> {
    let Some(path) = native_prompt_env_path() else {
        return Ok(());
    };
    write_file_if_changed_atomic(&path, &format_native_prompt_env(prompt))
}

/// Ensures `~/.config/term-emu/shell-integration/zsh` exists with non-invasive zsh startup shims
/// that preserve the user's real `~/.zshenv`, `~/.zprofile`, `~/.zshrc`, and `~/.zlogin`.
pub fn ensure_zsh_integration_dir() -> Result<PathBuf> {
    let base = dirs::config_dir()
        .context("could not resolve user config directory")?
        .join("term-emu")
        .join("shell-integration")
        .join("zsh");
    std::fs::create_dir_all(&base)
        .with_context(|| format!("failed to create zsh integration dir {}", base.display()))?;

    let zshenv = r#"# term-emu zsh integration (.zshenv)
_term_emu_user_zdotdir="${TERM_EMU_ORIG_ZDOTDIR:-$HOME}"
export HISTFILE="${HISTFILE:-${_term_emu_user_zdotdir}/.zsh_history}"
if [[ -f "${_term_emu_user_zdotdir}/.zshenv" ]]; then
  builtin source "${_term_emu_user_zdotdir}/.zshenv"
fi
"#;

    let zprofile = r#"# term-emu zsh integration (.zprofile)
_term_emu_user_zdotdir="${TERM_EMU_ORIG_ZDOTDIR:-$HOME}"
if [[ -f "${_term_emu_user_zdotdir}/.zprofile" ]]; then
  builtin source "${_term_emu_user_zdotdir}/.zprofile"
fi
"#;

    let zshrc = r#"# term-emu zsh integration (.zshrc)
_term_emu_orig_zdotdir="${TERM_EMU_ORIG_ZDOTDIR:-}"
_term_emu_user_zdotdir="${_term_emu_orig_zdotdir:-$HOME}"
if [[ -n "$_term_emu_orig_zdotdir" ]]; then
  export ZDOTDIR="$_term_emu_orig_zdotdir"
else
  unset ZDOTDIR
fi
if [[ -f "${_term_emu_user_zdotdir}/.zshrc" ]]; then
  builtin source "${_term_emu_user_zdotdir}/.zshrc"
fi
zmodload zsh/datetime 2>/dev/null
typeset -g _TERM_EMU_ORIG_PROMPT="${PROMPT:-%n@%m %1~ %# }"
typeset -g _TERM_EMU_ORIG_RPROMPT="${RPROMPT:-}"
typeset -g _TERM_EMU_HAD_CMD=0
typeset -g _TERM_EMU_LAST_EC=0
typeset -g _TERM_EMU_CMD_START_MS=0
_term_emu_now_ms() {
  if [[ -n "${EPOCHREALTIME:-}" ]]; then
    local _s="${EPOCHREALTIME%.*}"
    local _f="${EPOCHREALTIME#*.}"
    _f="${_f:0:3}"
    while (( ${#_f} < 3 )); do _f="${_f}0"; done
    REPLY=$(( _s * 1000 + 10#${_f} ))
  else
    REPLY=0
  fi
}
_term_emu_preexec() {
  _TERM_EMU_HAD_CMD=1
  _term_emu_now_ms
  _TERM_EMU_CMD_START_MS=$REPLY
  builtin printf '\033]133;C\007'
}
_term_emu_precmd() {
  local _ec=$?
  _TERM_EMU_LAST_EC=$_ec
  local _dur_ms=0
  if (( _TERM_EMU_HAD_CMD )); then
    builtin printf '\033]133;D;%d\007' "$_ec"
    if (( _TERM_EMU_CMD_START_MS > 0 )); then
      _term_emu_now_ms
      if (( REPLY > _TERM_EMU_CMD_START_MS )); then
        local _elapsed=$(( REPLY - _TERM_EMU_CMD_START_MS ))
        if (( _elapsed >= 100 )); then
          _dur_ms=$_elapsed
        fi
      fi
    fi
  fi
  builtin printf '\033]7;file://%s%s\007' "${HOST:-localhost}" "$PWD"
  local _env_file="${TERM_EMU_PROMPT_ENV_FILE:-}"
  if [[ -n "$_env_file" && -r "$_env_file" ]]; then
    builtin source "$_env_file" 2>/dev/null
  fi
  if [[ "${TERM_EMU_NATIVE_PROMPT:-1}" == "1" ]]; then
    if (( _TERM_EMU_HAD_CMD )) && [[ "${TERM_EMU_PROMPT_BLANK_LINE:-1}" == "1" ]]; then
      builtin printf '\n'
    fi
    local _rendered=""
    if [[ -n "${TERM_EMU_BIN:-}" && -x "$TERM_EMU_BIN" ]]; then
      _rendered="$("$TERM_EMU_BIN" --render-prompt --cols "${COLUMNS:-80}" --exit "$_ec" --duration-ms "$_dur_ms" --shell zsh 2>/dev/null)"
    fi
    if [[ -n "$_rendered" ]]; then
      PROMPT="$_rendered"
    else
      local _g="${TERM_EMU_PROMPT_GLYPH:-❯}"
      if (( _ec == 0 )); then
        PROMPT=$'%{\033]133;A\007%}%F{141}'"${_g}"$'%f %{\033]133;B\007%}'
      else
        PROMPT=$'%{\033]133;A\007%}%F{203}'"${_g}"$'%f %{\033]133;B\007%}'
      fi
    fi
    RPROMPT=""
  else
    PROMPT="$_TERM_EMU_ORIG_PROMPT"
    RPROMPT="$_TERM_EMU_ORIG_RPROMPT"
  fi
  _TERM_EMU_HAD_CMD=0
  _TERM_EMU_CMD_START_MS=0
}
autoload -Uz add-zsh-hook 2>/dev/null
if typeset -f add-zsh-hook >/dev/null 2>&1; then
  add-zsh-hook precmd _term_emu_precmd
  add-zsh-hook preexec _term_emu_preexec
fi
TRAPWINCH() {
  if [[ "${TERM_EMU_NATIVE_PROMPT:-1}" == "1" && -n "${TERM_EMU_BIN:-}" && -x "$TERM_EMU_BIN" ]]; then
    local _r=""
    _r="$("$TERM_EMU_BIN" --render-prompt --cols "${COLUMNS:-80}" --exit "${_TERM_EMU_LAST_EC:-0}" --duration-ms 0 --shell zsh 2>/dev/null)"
    if [[ -n "$_r" ]]; then
      PROMPT="$_r"
      zle && zle reset-prompt 2>/dev/null
    fi
  fi
}
if [[ -o interactive ]] && [[ -z "$(bindkey '^[[Z' 2>/dev/null)" ]]; then
  bindkey '^[[Z' reverse-menu-complete 2>/dev/null
fi
if [[ -n "${TERM_EMU_BIN:-}" && -x "$TERM_EMU_BIN" ]] && ! whence -p term-emu >/dev/null 2>&1; then
  term-emu() { "$TERM_EMU_BIN" "$@"; }
fi
"#;

    let zlogin = r#"# term-emu zsh integration (.zlogin)
_term_emu_user_zdotdir="${TERM_EMU_ORIG_ZDOTDIR:-$HOME}"
if [[ -f "${_term_emu_user_zdotdir}/.zlogin" ]]; then
  builtin source "${_term_emu_user_zdotdir}/.zlogin"
fi
"#;

    write_file_if_changed_atomic(&base.join(".zshenv"), zshenv)?;
    write_file_if_changed_atomic(&base.join(".zprofile"), zprofile)?;
    write_file_if_changed_atomic(&base.join(".zshrc"), zshrc)?;
    write_file_if_changed_atomic(&base.join(".zlogin"), zlogin)?;
    Ok(base)
}

fn write_file_if_changed_atomic(path: &Path, content: &str) -> Result<()> {
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing == content
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("term-emu"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, content)
        .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to rename {} -> {}", tmp_path.display(), path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_terminal_renders_and_searches() {
        let engine = TerminalEngine::new_headless(80, 24, 500);
        engine.advance_bytes(b"hello term-emu\r\nsecond line\r\n");
        let hits = engine.search("term-emu");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_col, 6);
        let snap = engine.snapshot(&hits, Some(0));
        assert_eq!(snap.grid[0].cells[0].c, 'h');
        assert!(snap.grid[0].cells[6].search_active);
    }

    #[test]
    fn smart_activity_suppresses_tui_idle_repaints() {
        assert!(!should_report_output_activity(b"ls", TermMode::empty(), 100));
        assert!(!should_report_output_activity(
            b"\x1b[24;1H idle status ",
            TermMode::ALT_SCREEN,
            5_000
        ));
        assert!(should_report_output_activity(
            b"Compiling term_app\r\n",
            TermMode::empty(),
            2_000
        ));
    }
}
