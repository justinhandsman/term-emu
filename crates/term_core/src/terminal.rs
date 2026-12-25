use crate::osc::{OscEvent, OscScanner};
use crate::selection;
use crate::settings::{AppSettings, CursorStyleSetting};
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
use std::io::{Read, Write};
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
        }
    }
}

#[derive(Debug, Clone)]
pub enum TerminalNotification {
    Title(String),
    ResetTitle,
    CwdChanged(PathBuf),
    Bell,
    Notification { title: Option<String>, body: String },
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
            let last_input_ms = Arc::clone(&last_input_ms);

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
                                let term_mode = {
                                    let mut proc = processor.lock();
                                    let mut term_guard = term.lock();
                                    proc.advance(&mut *term_guard, chunk);
                                    *term_guard.mode()
                                };
                                let now_ms = now_unix_ms();
                                let last_in = last_input_ms.load(Ordering::Relaxed);
                                let ms_since_input = if last_in == 0 {
                                    u64::MAX
                                } else {
                                    now_ms.saturating_sub(last_in)
                                };
                                {
                                    let mut ev = events.lock();
                                    if should_report_output_activity(chunk, term_mode, ms_since_input)
                                    {
                                        ev.push(TerminalNotification::OutputActivity);
                                    }
                                    for oe in osc_events {
                                        match oe {
                                            OscEvent::CwdChanged(path) => {
                                                *live_cwd.lock() = path.clone();
                                                ev.push(TerminalNotification::CwdChanged(path));
                                            }
                                            OscEvent::Notification { title, body } => {
                                                ev.push(TerminalNotification::Notification {
                                                    title,
                                                    body,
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
        })
    }

    pub fn advance_bytes(&self, bytes: &[u8]) {
        let osc_events = self.osc_scanner.lock().advance(bytes);
        {
            let mut proc = self.processor.lock();
            let mut term_guard = self.term.lock();
            proc.advance(&mut *term_guard, bytes);
        }
        let mut ev = self.events.lock();
        for oe in osc_events {
            if let OscEvent::CwdChanged(path) = oe {
                *self.live_cwd.lock() = path.clone();
                ev.push(TerminalNotification::CwdChanged(path));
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
        (self.wakeup_cb)();
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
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
        }
    }

    pub fn start_selection(&self, kind: SelectionType, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::start_selection(&mut term, kind, point, side);
    }

    pub fn update_selection(&self, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::update_selection(&mut term, point, side);
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    pub fn search(&self, query: &str) -> Vec<SearchMatch> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let needle_lower = needle.to_lowercase();
        let term = self.term.lock();
        let grid = term.grid();
        let history = grid.history_size() as i32;
        let screen_lines = term.screen_lines() as i32;
        let cols = term.columns();
        let mut matches = Vec::new();

        for line_idx in -history..screen_lines {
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
            let lower = text.to_lowercase();
            let mut start = 0;
            while let Some(pos) = lower[start..].find(&needle_lower) {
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
                    return matches;
                }
            }
        }
        matches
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
