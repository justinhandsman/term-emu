use crate::osc::{OscEvent, OscScanner, OscUrgency};
use crate::prompt_render::{native_prompt_config_path, should_use_native_prompt};
use crate::scrollback_archive::{ArchivedRow, PAGE_LINES, ScrollbackArchive};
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
use alacritty_terminal::vte::ansi::{
    Color, CursorShape, CursorStyle, NamedColor, Processor, Rgb, Timeout,
};
use anyhow::{Context, Result};
use foldhash::fast::FixedState;
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use regex::RegexBuilder;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum duration DEC 2026 synchronized output may hold a frozen snapshot before forcing thaw.
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(2);
/// Headroom above `live_scrollback_cap` so live scrollback spills cleanly into `ScrollbackArchive`
/// in [`PAGE_LINES`] pages without losing lines to ring-buffer overwrite.
const SPILL_HEADROOM: usize = PAGE_LINES * 4;
const MAX_SEARCH_MATCHES: usize = 2000;

#[inline]
fn alacritty_history_limit(live_cap: usize) -> usize {
    if live_cap == 0 {
        0
    } else {
        live_cap.saturating_add(SPILL_HEADROOM)
    }
}

#[inline]
fn pack_color(color: Color) -> u32 {
    match color {
        Color::Named(named) => (1u32 << 24) | (named as u32),
        Color::Indexed(idx) => (2u32 << 24) | (idx as u32),
        Color::Spec(rgb) => {
            (3u32 << 24) | ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32)
        }
    }
}

/// Computes a deterministic, fast per-row content/style stamp using `foldhash::fast::FixedState`.
fn compute_row_stamp(cells: &[RenderCell]) -> u64 {
    const STAMP_HASHER: FixedState = FixedState::with_seed(0x517c_c1b7_2722_0a95);
    let mut hasher = STAMP_HASHER.build_hasher();
    hasher.write_usize(cells.len());
    for cell in cells {
        let has_zw = cell.zerowidth.as_ref().is_some_and(|zw| !zw.is_empty());
        let has_ul = cell.underline_color.is_some();
        let attrs = ((has_ul as u32) << 20)
            | ((has_zw as u32) << 19)
            | ((cell.flags.bits() as u32) << 3)
            | ((cell.selected as u32) << 2)
            | ((cell.search_match as u32) << 1)
            | (cell.search_active as u32);
        hasher.write_u64(((cell.c as u64) << 32) | (attrs as u64));
        hasher.write_u64(((pack_color(cell.fg) as u64) << 32) | (pack_color(cell.bg) as u64));
        if let Some(ul) = cell.underline_color {
            hasher.write_u32(pack_color(ul));
        }
        if let Some(zw) = &cell.zerowidth
            && !zw.is_empty()
        {
            hasher.write_usize(zw.len());
            for &zc in zw {
                hasher.write_u32(zc as u32);
            }
        }
    }
    hasher.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlEventKind {
    SyncBegin,
    SyncEnd,
    PromptIdle(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ControlEvent {
    end_offset: usize,
    kind: ControlEventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlScanState {
    Ground,
    Esc,
    Csi,
    Dcs,
    DcsEsc,
    Osc,
    OscEsc,
}

/// SIMD `memchr`-accelerated streaming scanner for DEC 2026 synchronized output
/// (`CSI ? 2026 h/l`, `DCS = 1 s / = 2 s ST`) and OSC 133 prompt markers (`A`/`B`/`C`/`D`).
struct ControlSeqScanner {
    state: ControlScanState,
    buf: [u8; 32],
    len: usize,
    overflow: bool,
}

impl ControlSeqScanner {
    fn new() -> Self {
        Self {
            state: ControlScanState::Ground,
            buf: [0u8; 32],
            len: 0,
            overflow: false,
        }
    }

    fn reset_buf(&mut self) {
        self.len = 0;
        self.overflow = false;
    }

    fn push_byte(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        } else {
            self.overflow = true;
        }
    }

    fn advance(&mut self, chunk: &[u8]) -> Vec<ControlEvent> {
        let mut events = Vec::new();
        let mut pos = 0usize;

        while pos < chunk.len() {
            match self.state {
                ControlScanState::Ground => {
                    match memchr::memchr(0x1b, &chunk[pos..]) {
                        Some(rel) => {
                            pos += rel + 1;
                            self.state = ControlScanState::Esc;
                        }
                        None => break,
                    }
                }
                ControlScanState::Esc => {
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        b'[' => {
                            self.reset_buf();
                            self.state = ControlScanState::Csi;
                        }
                        b'P' => {
                            self.reset_buf();
                            self.state = ControlScanState::Dcs;
                        }
                        b']' => {
                            self.reset_buf();
                            self.state = ControlScanState::Osc;
                        }
                        0x1b => {
                            // Stay in Esc.
                        }
                        _ => {
                            self.state = ControlScanState::Ground;
                        }
                    }
                }
                ControlScanState::Csi => {
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        0x40..=0x7e => {
                            if !self.overflow
                                && self.len >= 2
                                && self.buf[0] == b'?'
                                && (b == b'h' || b == b'l')
                                && self.buf[1..self.len]
                                    .split(|&c| c == b';')
                                    .any(|p| p == b"2026")
                            {
                                let kind = if b == b'h' {
                                    ControlEventKind::SyncBegin
                                } else {
                                    ControlEventKind::SyncEnd
                                };
                                events.push(ControlEvent {
                                    end_offset: pos,
                                    kind,
                                });
                            }
                            self.state = ControlScanState::Ground;
                        }
                        0x20..=0x3f => self.push_byte(b),
                        0x1b => self.state = ControlScanState::Esc,
                        0x18 | 0x1a => self.state = ControlScanState::Ground,
                        _ => {}
                    }
                }
                ControlScanState::Dcs => {
                    // Once we have buffered > 4 bytes (cannot be `=1s`/`=2s`), jump to ESC/BEL via SIMD.
                    if self.len >= 4 || self.overflow {
                        match memchr::memchr2(0x1b, 0x07, &chunk[pos..]) {
                            Some(rel) => {
                                pos += rel;
                                let b = chunk[pos];
                                pos += 1;
                                if b == 0x07 {
                                    self.state = ControlScanState::Ground;
                                } else {
                                    self.state = ControlScanState::DcsEsc;
                                }
                            }
                            None => break,
                        }
                        continue;
                    }
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        0x1b => self.state = ControlScanState::DcsEsc,
                        0x07 => {
                            if let Some(kind) = self.classify_dcs() {
                                events.push(ControlEvent {
                                    end_offset: pos,
                                    kind,
                                });
                            }
                            self.state = ControlScanState::Ground;
                        }
                        _ => self.push_byte(b),
                    }
                }
                ControlScanState::DcsEsc => {
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        b'\\' => {
                            if let Some(kind) = self.classify_dcs() {
                                events.push(ControlEvent {
                                    end_offset: pos,
                                    kind,
                                });
                            }
                            self.state = ControlScanState::Ground;
                        }
                        b'[' => {
                            self.reset_buf();
                            self.state = ControlScanState::Csi;
                        }
                        b'P' => {
                            self.reset_buf();
                            self.state = ControlScanState::Dcs;
                        }
                        b']' => {
                            self.reset_buf();
                            self.state = ControlScanState::Osc;
                        }
                        0x1b => self.state = ControlScanState::Esc,
                        _ => self.state = ControlScanState::Ground,
                    }
                }
                ControlScanState::Osc => {
                    // Only the first 6 bytes (`133;A;`) matter for OSC 133; skip long payloads via SIMD.
                    if self.len >= 8 {
                        match memchr::memchr2(0x1b, 0x07, &chunk[pos..]) {
                            Some(rel) => {
                                pos += rel;
                                let b = chunk[pos];
                                pos += 1;
                                if b == 0x07 {
                                    if let Some(kind) = self.classify_osc133() {
                                        events.push(ControlEvent {
                                            end_offset: pos,
                                            kind,
                                        });
                                    }
                                    self.state = ControlScanState::Ground;
                                } else {
                                    self.state = ControlScanState::OscEsc;
                                }
                            }
                            None => break,
                        }
                        continue;
                    }
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        0x07 => {
                            if let Some(kind) = self.classify_osc133() {
                                events.push(ControlEvent {
                                    end_offset: pos,
                                    kind,
                                });
                            }
                            self.state = ControlScanState::Ground;
                        }
                        0x1b => self.state = ControlScanState::OscEsc,
                        _ => self.push_byte(b),
                    }
                }
                ControlScanState::OscEsc => {
                    let b = chunk[pos];
                    pos += 1;
                    match b {
                        b'\\' => {
                            if let Some(kind) = self.classify_osc133() {
                                events.push(ControlEvent {
                                    end_offset: pos,
                                    kind,
                                });
                            }
                            self.state = ControlScanState::Ground;
                        }
                        b']' => {
                            self.reset_buf();
                            self.state = ControlScanState::Osc;
                        }
                        b'[' => {
                            self.reset_buf();
                            self.state = ControlScanState::Csi;
                        }
                        b'P' => {
                            self.reset_buf();
                            self.state = ControlScanState::Dcs;
                        }
                        0x1b => self.state = ControlScanState::Esc,
                        _ => self.state = ControlScanState::Ground,
                    }
                }
            }
        }

        events
    }

    fn classify_dcs(&self) -> Option<ControlEventKind> {
        if self.overflow {
            return None;
        }
        match &self.buf[..self.len] {
            b"=1s" => Some(ControlEventKind::SyncBegin),
            b"=2s" => Some(ControlEventKind::SyncEnd),
            _ => None,
        }
    }

    fn classify_osc133(&self) -> Option<ControlEventKind> {
        if self.len < 5 || &self.buf[..4] != b"133;" {
            return None;
        }
        if self.len > 5 && self.buf[5] != b';' {
            return None;
        }
        match self.buf[4] {
            b'A' | b'B' => Some(ControlEventKind::PromptIdle(true)),
            b'C' | b'D' => Some(ControlEventKind::PromptIdle(false)),
            _ => None,
        }
    }
}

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

/// Resolved RGB palette used to answer OSC 4 / 10 / 11 / 12 terminal color queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalQueryPalette {
    pub fg: (u8, u8, u8),
    pub bg: (u8, u8, u8),
    pub cursor: (u8, u8, u8),
    pub ansi: [(u8, u8, u8); 16],
}

impl Default for TerminalQueryPalette {
    fn default() -> Self {
        Self {
            fg: (0xE6, 0xEC, 0xF5),
            bg: (0x0C, 0x0F, 0x16),
            cursor: (0xA7, 0x8B, 0xFA),
            ansi: [
                (0x18, 0x1C, 0x26),
                (0xF8, 0x71, 0x71),
                (0x34, 0xD3, 0x99),
                (0xFB, 0xBF, 0x24),
                (0x60, 0xA5, 0xFA),
                (0xC0, 0x84, 0xFC),
                (0x22, 0xD3, 0xEE),
                (0xCB, 0xD5, 0xE1),
                (0x47, 0x55, 0x69),
                (0xFC, 0xA5, 0xA5),
                (0x6E, 0xE7, 0xB7),
                (0xFD, 0xE6, 0x8A),
                (0x93, 0xC5, 0xFD),
                (0xD8, 0xB4, 0xFE),
                (0x67, 0xE8, 0xF9),
                (0xF8, 0xFA, 0xFC),
            ],
        }
    }
}

/// Resolves an Alacritty color table index (ANSI 0..=15, xterm-256 16..=255, or
/// `NamedColor::{Foreground, Background, Cursor}`) into an `Rgb` value for OSC query replies.
pub fn resolve_query_palette_rgb(palette: &TerminalQueryPalette, index: usize) -> Rgb {
    let to_rgb = |(r, g, b): (u8, u8, u8)| Rgb { r, g, b };
    match index {
        0..=15 => to_rgb(palette.ansi[index]),
        16..=231 => {
            const CUBE: [u8; 6] = [0x00, 0x5F, 0x87, 0xAF, 0xD7, 0xFF];
            let n = index - 16;
            let r = CUBE[n / 36];
            let g = CUBE[(n / 6) % 6];
            let b = CUBE[n % 6];
            Rgb { r, g, b }
        }
        232..=255 => {
            let v = 8u8.saturating_add(((index - 232) as u8).saturating_mul(10));
            Rgb { r: v, g: v, b: v }
        }
        idx if idx == NamedColor::Foreground as usize
            || idx == NamedColor::BrightForeground as usize
            || idx == NamedColor::DimForeground as usize =>
        {
            to_rgb(palette.fg)
        }
        idx if idx == NamedColor::Background as usize => to_rgb(palette.bg),
        idx if idx == NamedColor::Cursor as usize => to_rgb(palette.cursor),
        idx if idx >= NamedColor::DimBlack as usize && idx <= NamedColor::DimWhite as usize => {
            let (r, g, b) = palette.ansi[idx - NamedColor::DimBlack as usize];
            Rgb {
                r: ((r as u16 * 2) / 3) as u8,
                g: ((g as u16 * 2) / 3) as u8,
                b: ((b as u16 * 2) / 3) as u8,
            }
        }
        _ => to_rgb(palette.fg),
    }
}

#[derive(Debug, Clone)]
pub struct RenderCell {
    pub c: char,
    pub zerowidth: Option<Vec<char>>,
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Option<Color>,
    pub flags: Flags,
    pub selected: bool,
    pub search_match: bool,
    pub search_active: bool,
}

#[derive(Debug, Clone)]
pub struct RenderRow {
    pub abs_line: i64,
    pub stamp: u64,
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
    query_palette: Arc<Mutex<TerminalQueryPalette>>,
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
            Event::ColorRequest(index, formatter) => {
                let palette = *self.query_palette.lock();
                let rgb = resolve_query_palette_rgb(&palette, index);
                let reply = formatter(rgb);
                if let Some(writer) = self.pty_writer.lock().as_mut() {
                    let _ = writer.write_all(reply.as_bytes());
                    let _ = writer.flush();
                }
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
        CursorStyleSetting::Block | CursorStyleSetting::SoftBlock => CursorShape::Block,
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

/// Disables `vte`'s internal 2 MiB sync byte buffer so all bytes inside DEC 2026 blocks still
/// reach `alacritty_terminal::Term` immediately (preventing DA/DSR deadlocks) while
/// `TerminalEngine` freezes the rendered snapshot in `sync_frozen`.
#[derive(Default)]
struct PassthroughSyncTimeout;

impl Timeout for PassthroughSyncTimeout {
    #[inline]
    fn set_timeout(&mut self, _duration: Duration) {}
    #[inline]
    fn clear_timeout(&mut self) {}
    #[inline]
    fn pending_timeout(&self) -> bool {
        false
    }
}

#[derive(Clone)]
struct OutputPipeline {
    term: Arc<FairMutex<Term<TermEventProxy>>>,
    processor: Arc<Mutex<Processor<PassthroughSyncTimeout>>>,
    osc_scanner: Arc<Mutex<OscScanner>>,
    control_scanner: Arc<Mutex<ControlSeqScanner>>,
    events: Arc<Mutex<Vec<TerminalNotification>>>,
    live_cwd: Arc<Mutex<PathBuf>>,
    wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    wakeup_pending: Arc<AtomicBool>,
    grid_revision: Arc<AtomicU64>,
    sync_frozen: Arc<Mutex<Option<(TerminalSnapshot, Instant)>>>,
    at_idle_prompt: Arc<AtomicBool>,
    history_pushed_total: Arc<AtomicU64>,
    tracked_primary_history: Arc<Mutex<usize>>,
    live_scrollback_cap: Arc<AtomicUsize>,
    scrollback_archive: Arc<Mutex<ScrollbackArchive>>,
    default_cursor_shape: Arc<Mutex<CursorShape>>,
    cursor_programs_lock: Arc<AtomicBool>,
}

impl OutputPipeline {
    fn locked_cursor_shape(&self) -> Option<CursorShape> {
        self.cursor_programs_lock
            .load(Ordering::Acquire)
            .then(|| *self.default_cursor_shape.lock())
    }

    fn trigger_wakeup(&self) {
        if !self.wakeup_pending.swap(true, Ordering::AcqRel) {
            (self.wakeup_cb)();
        }
    }

    fn ingest_chunk(&self, chunk: &[u8], notify_wakeup: bool) {
        if chunk.is_empty() {
            return;
        }
        let osc_events = self.osc_scanner.lock().advance(chunk);
        let control_events = self.control_scanner.lock().advance(chunk);

        let mut has_sync_events = false;
        for ev in &control_events {
            match ev.kind {
                ControlEventKind::PromptIdle(idle) => {
                    self.at_idle_prompt.store(idle, Ordering::Release);
                }
                ControlEventKind::SyncBegin | ControlEventKind::SyncEnd => {
                    has_sync_events = true;
                }
            }
        }

        let (should_bump, sync_ended) = {
            let mut proc = self.processor.lock();
            let mut term_guard = self.term.lock();

            if !has_sync_events {
                self.feed_term_slice(&mut proc, &mut term_guard, chunk);
                let frozen = self.sync_frozen.lock().is_some();
                (!frozen, false)
            } else {
                let mut is_frozen = self.sync_frozen.lock().is_some();
                let mut fed_up_to = 0usize;
                let mut ended_sync = false;

                for (idx, ev) in control_events.iter().enumerate() {
                    match ev.kind {
                        ControlEventKind::SyncBegin => {
                            if !is_frozen {
                                let has_later_end = control_events[idx + 1..]
                                    .iter()
                                    .any(|next| next.kind == ControlEventKind::SyncEnd);
                                if has_later_end {
                                    // Balanced BSU..ESU within the same chunk: skip transient snapshot.
                                    is_frozen = true;
                                } else {
                                    if ev.end_offset > fed_up_to {
                                        self.feed_term_slice(
                                            &mut proc,
                                            &mut term_guard,
                                            &chunk[fed_up_to..ev.end_offset],
                                        );
                                        fed_up_to = ev.end_offset;
                                    }
                                    let snap = build_snapshot_from_term(
                                        &term_guard,
                                        self.history_pushed_total.load(Ordering::Relaxed),
                                        &[],
                                        None,
                                        self.locked_cursor_shape(),
                                    );
                                    *self.sync_frozen.lock() = Some((snap, Instant::now()));
                                    is_frozen = true;
                                }
                            }
                        }
                        ControlEventKind::SyncEnd => {
                            if ev.end_offset > fed_up_to {
                                self.feed_term_slice(
                                    &mut proc,
                                    &mut term_guard,
                                    &chunk[fed_up_to..ev.end_offset],
                                );
                                fed_up_to = ev.end_offset;
                            }
                            *self.sync_frozen.lock() = None;
                            is_frozen = false;
                            ended_sync = true;
                        }
                        ControlEventKind::PromptIdle(_) => {}
                    }
                }

                if fed_up_to < chunk.len() {
                    self.feed_term_slice(&mut proc, &mut term_guard, &chunk[fed_up_to..]);
                }

                (!is_frozen || ended_sync, ended_sync)
            }
        };

        if should_bump {
            self.grid_revision.fetch_add(1, Ordering::Release);
        }

        let has_osc_events = !osc_events.is_empty();
        if has_osc_events {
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

        if sync_ended {
            self.trigger_wakeup();
        } else if notify_wakeup && (should_bump || has_osc_events) {
            self.trigger_wakeup();
        }
    }

    /// Feeds `slice` into `Term`, updating `history_pushed_total` exactly and spilling overflow
    /// lines into `ScrollbackArchive` in [`PAGE_LINES`] pages before Alacritty's ring buffer
    /// can drop them.
    fn feed_term_slice(
        &self,
        proc: &mut Processor<PassthroughSyncTimeout>,
        term: &mut Term<TermEventProxy>,
        slice: &[u8],
    ) {
        if slice.is_empty() {
            return;
        }
        let live_cap = self.live_scrollback_cap.load(Ordering::Relaxed);
        let max_limit = alacritty_history_limit(live_cap);
        let mut offset = 0usize;

        while offset < slice.len() {
            let remaining = &slice[offset..];
            let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
            let cur_hist = term.grid().history_size();
            let headroom = max_limit.saturating_sub(cur_hist);

            let chunk_end = if alt_screen || live_cap == 0 || remaining.len() < headroom {
                remaining.len()
            } else {
                let cols = term.columns().max(1);
                let safe_lines = (headroom / 2).max(1);
                let max_bytes = remaining.len().min(safe_lines.saturating_mul(cols));
                let mut nl_seen = 0usize;
                let mut split_at = max_bytes;
                for nl_pos in memchr::memchr_iter(b'\n', &remaining[..max_bytes]) {
                    nl_seen += 1;
                    if nl_seen >= safe_lines {
                        split_at = nl_pos + 1;
                        break;
                    }
                }
                split_at.max(1)
            };

            proc.advance(term, &remaining[..chunk_end]);
            offset += chunk_end;

            self.sync_primary_history_and_spill(term, live_cap);
        }
    }

    fn sync_primary_history_and_spill(&self, term: &mut Term<TermEventProxy>, live_cap: usize) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let cur_hist = term.grid().history_size();
        {
            let mut tracked = self.tracked_primary_history.lock();
            if cur_hist > *tracked {
                let delta = cur_hist - *tracked;
                self.history_pushed_total
                    .fetch_add(delta as u64, Ordering::Relaxed);
            }
            *tracked = cur_hist;
        }

        if live_cap == 0 {
            return;
        }
        let display_offset = term.grid().display_offset();
        let safe_keep = if display_offset == 0 {
            live_cap
        } else {
            live_cap.max(display_offset.saturating_add(PAGE_LINES))
        };
        if cur_hist >= safe_keep.saturating_add(PAGE_LINES) {
            let excess = cur_hist - safe_keep;
            let spill_count = (excess / PAGE_LINES) * PAGE_LINES;
            if spill_count > 0 {
                self.spill_oldest_live_lines_locked(term, spill_count, live_cap, false);
            }
        }
    }

    fn spill_oldest_live_lines_locked(
        &self,
        term: &mut Term<TermEventProxy>,
        count: usize,
        live_cap: usize,
        seal_partial: bool,
    ) -> usize {
        if count == 0 || term.mode().contains(TermMode::ALT_SCREEN) {
            return 0;
        }
        let cur_hist = term.grid().history_size();
        let display_offset = term.grid().display_offset();
        let max_safe = cur_hist.saturating_sub(display_offset);
        let to_spill = count.min(max_safe);
        if to_spill == 0 {
            return 0;
        }

        let cols = term.columns();
        let mut rows = Vec::with_capacity(to_spill);
        {
            let grid = term.grid();
            let start_line = -(cur_hist as i32);
            for offset in 0..to_spill {
                let row = &grid[Line(start_line + offset as i32)];
                rows.push(ArchivedRow::from_alacritty_row(row, cols));
            }
        }

        {
            let mut archive = self.scrollback_archive.lock();
            archive.push_rows(rows);
            if seal_partial {
                archive.seal_hot_pages();
            }
        }

        let target_hist = cur_hist - to_spill;
        term.grid_mut().update_history(target_hist);
        term.grid_mut()
            .update_history(alacritty_history_limit(live_cap));
        *self.tracked_primary_history.lock() = term.grid().history_size();
        to_spill
    }
}

fn build_snapshot_from_term(
    term: &Term<TermEventProxy>,
    history_pushed_total: u64,
    search_matches: &[SearchMatch],
    active_match: Option<usize>,
    locked_cursor_shape: Option<CursorShape>,
) -> TerminalSnapshot {
    let content = term.renderable_content();
    let cols = term.columns();
    let rows = term.screen_lines();
    let display_offset = content.display_offset;
    let history_size = term.grid().history_size();
    let mode = content.mode;
    let selection_range = content.selection;
    let is_alt_screen = mode.contains(TermMode::ALT_SCREEN);

    let cursor_point = content.cursor.point;
    let cursor_row_i32 = cursor_point.line.0 + display_offset as i32;
    let cursor_shape = if content.cursor.shape == CursorShape::Hidden {
        CursorShape::Hidden
    } else if let Some(locked) = locked_cursor_shape {
        locked
    } else {
        content.cursor.shape
    };
    let cursor_visible = cursor_shape != CursorShape::Hidden
        && cursor_row_i32 >= 0
        && (cursor_row_i32 as usize) < rows;

    let cursor = RenderCursor {
        row: cursor_row_i32.clamp(0, rows.saturating_sub(1) as i32) as usize,
        col: cursor_point.column.0.min(cols.saturating_sub(1)),
        shape: cursor_shape,
        visible: cursor_visible,
    };

    let mut grid = Vec::with_capacity(rows);
    for r in 0..rows {
        let abs_line = if is_alt_screen {
            -(r as i64) - 1
        } else {
            (history_pushed_total as i64) + (r as i64) - (display_offset as i64)
        };
        grid.push(RenderRow {
            abs_line,
            stamp: 0,
            cells: vec![
                RenderCell {
                    c: ' ',
                    zerowidth: None,
                    fg: Color::Named(NamedColor::Foreground),
                    bg: Color::Named(NamedColor::Background),
                    underline_color: None,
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
            range.contains_cell(&indexed, cursor_point, cursor_shape)
        });
        grid[screen_row as usize].cells[col] = RenderCell {
            c: indexed.cell.c,
            zerowidth: indexed.cell.zerowidth().map(|z| z.to_vec()),
            fg: indexed.cell.fg,
            bg: indexed.cell.bg,
            underline_color: indexed.cell.underline_color(),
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

    for row in &mut grid {
        row.stamp = compute_row_stamp(&row.cells);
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

#[inline]
fn byte_offset_to_col(
    col_offsets: &[(usize, usize)],
    byte_pos: usize,
    default_col: usize,
) -> usize {
    let idx = col_offsets.partition_point(|(off, _)| *off < byte_pos);
    col_offsets.get(idx).map_or(default_col, |(_, col)| *col)
}

pub struct TerminalEngine {
    pipeline: OutputPipeline,
    pty_master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    child: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>,
    live_title: Arc<Mutex<Option<String>>>,
    query_palette: Arc<Mutex<TerminalQueryPalette>>,
    cursor_programs_lock: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    last_input_ms: Arc<AtomicU64>,
    reader_cancelled: Arc<AtomicBool>,
    #[cfg(unix)]
    poller_token: Option<crate::pty_poller::PollerToken>,
}

impl TerminalEngine {
    pub fn new_headless(cols: usize, rows: usize, scrollback_lines: usize) -> Self {
        Self::new_headless_with_wakeup(cols, rows, scrollback_lines, Arc::new(|| {}))
    }

    fn new_headless_with_wakeup(
        cols: usize,
        rows: usize,
        scrollback_lines: usize,
        wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> = Arc::new(Mutex::new(None));
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let live_title = Arc::new(Mutex::new(None));
        let live_cwd = Arc::new(Mutex::new(PathBuf::from("/")));
        let query_palette = Arc::new(Mutex::new(TerminalQueryPalette::default()));
        let cursor_programs_lock = Arc::new(AtomicBool::new(false));

        let proxy = TermEventProxy {
            events: Arc::clone(&events),
            pty_writer: Arc::clone(&pty_writer),
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            live_title: Arc::clone(&live_title),
            query_palette: Arc::clone(&query_palette),
        };
        let config = TermConfig {
            scrolling_history: alacritty_history_limit(scrollback_lines),
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        let default_shape = config.default_cursor_style.shape;
        let dims = TermDimensions {
            cols: cols.max(2),
            rows: rows.max(1),
        };
        let pipeline = OutputPipeline {
            term: Arc::new(FairMutex::new(Term::new(config, &dims, proxy))),
            processor: Arc::new(Mutex::new(Processor::new())),
            osc_scanner: Arc::new(Mutex::new(OscScanner::new())),
            control_scanner: Arc::new(Mutex::new(ControlSeqScanner::new())),
            events,
            live_cwd,
            wakeup_cb,
            wakeup_pending,
            grid_revision: Arc::new(AtomicU64::new(1)),
            sync_frozen: Arc::new(Mutex::new(None)),
            at_idle_prompt: Arc::new(AtomicBool::new(false)),
            history_pushed_total: Arc::new(AtomicU64::new(0)),
            tracked_primary_history: Arc::new(Mutex::new(0)),
            live_scrollback_cap: Arc::new(AtomicUsize::new(scrollback_lines)),
            scrollback_archive: Arc::new(Mutex::new(ScrollbackArchive::new())),
            default_cursor_shape: Arc::new(Mutex::new(default_shape)),
            cursor_programs_lock: Arc::clone(&cursor_programs_lock),
        };
        Self {
            pipeline,
            pty_master: Arc::new(Mutex::new(None)),
            pty_writer,
            child: Arc::new(Mutex::new(None)),
            live_title,
            query_palette,
            cursor_programs_lock,
            exited: Arc::new(AtomicBool::new(false)),
            last_input_ms: Arc::new(AtomicU64::new(0)),
            reader_cancelled: Arc::new(AtomicBool::new(false)),
            #[cfg(unix)]
            poller_token: None,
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
        if let Some(zsh_script) = crate::prompt_render::native_prompt_zsh_script_path() {
            cmd.env("TERM_EMU_PROMPT_ZSH_SCRIPT", zsh_script);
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

        #[cfg(unix)]
        let unix_reader_fd: Option<Arc<std::os::fd::OwnedFd>> = pair
            .master
            .as_raw_fd()
            .and_then(|raw_fd| crate::pty_poller::dup_cloexec(raw_fd).ok())
            .map(Arc::new);

        let raw_writer = pair
            .master
            .take_writer()
            .context("failed to take PTY writer")?;
        #[cfg(unix)]
        let writer: Box<dyn Write + Send> = if let Some(ref fd) = unix_reader_fd {
            Box::new(crate::pty_poller::NonBlockingSafeWriter::new(
                raw_writer,
                Arc::clone(fd),
            ))
        } else {
            raw_writer
        };
        #[cfg(not(unix))]
        let writer: Box<dyn Write + Send> = raw_writer;

        let events = Arc::new(Mutex::new(Vec::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> =
            Arc::new(Mutex::new(Some(writer)));
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let live_title = Arc::new(Mutex::new(None));
        let live_cwd = Arc::new(Mutex::new(spawn_dir));
        let exited = Arc::new(AtomicBool::new(false));
        let last_input_ms = Arc::new(AtomicU64::new(0));
        let grid_revision = Arc::new(AtomicU64::new(1));
        let reader_cancelled = Arc::new(AtomicBool::new(false));
        let query_palette = Arc::new(Mutex::new(TerminalQueryPalette::default()));
        let cursor_programs_lock = Arc::new(AtomicBool::new(false));
        let default_shape = to_cursor_shape(cfg.cursor_shape);

        let proxy = TermEventProxy {
            events: Arc::clone(&events),
            pty_writer: Arc::clone(&pty_writer),
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            live_title: Arc::clone(&live_title),
            query_palette: Arc::clone(&query_palette),
        };
        let term_config = TermConfig {
            scrolling_history: alacritty_history_limit(cfg.scrollback_lines),
            default_cursor_style: CursorStyle {
                shape: default_shape,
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
        let pipeline = OutputPipeline {
            term: Arc::new(FairMutex::new(Term::new(term_config, &dims, proxy))),
            processor: Arc::new(Mutex::new(Processor::new())),
            osc_scanner: Arc::new(Mutex::new(OscScanner::new())),
            control_scanner: Arc::new(Mutex::new(ControlSeqScanner::new())),
            events: Arc::clone(&events),
            live_cwd,
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            grid_revision,
            sync_frozen: Arc::new(Mutex::new(None)),
            at_idle_prompt: Arc::new(AtomicBool::new(false)),
            history_pushed_total: Arc::new(AtomicU64::new(0)),
            tracked_primary_history: Arc::new(Mutex::new(0)),
            live_scrollback_cap: Arc::new(AtomicUsize::new(cfg.scrollback_lines)),
            scrollback_archive: Arc::new(Mutex::new(ScrollbackArchive::new())),
            default_cursor_shape: Arc::new(Mutex::new(default_shape)),
            cursor_programs_lock: Arc::clone(&cursor_programs_lock),
        };
        let child_arc: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>> =
            Arc::new(Mutex::new(Some(child)));

        let on_chunk_pipeline = pipeline.clone();
        let on_eof_child = Arc::clone(&child_arc);
        let on_eof_exited = Arc::clone(&exited);
        let on_eof_events = Arc::clone(&events);
        let on_eof_wakeup_pending = Arc::clone(&wakeup_pending);
        let on_eof_wakeup_cb = Arc::clone(&wakeup_cb);

        #[cfg(unix)]
        let mut poller_token = None;

        #[cfg(unix)]
        let started_unix_poller = if let Some(fd) = unix_reader_fd {
            let poller = crate::pty_poller::IdlePtyPoller::global();
            let token = poller.alloc_token();
            let chunk_pipeline = on_chunk_pipeline.clone();
            let eof_child = Arc::clone(&on_eof_child);
            let eof_exited = Arc::clone(&on_eof_exited);
            let eof_events = Arc::clone(&on_eof_events);
            let eof_wp = Arc::clone(&on_eof_wakeup_pending);
            let eof_wcb = Arc::clone(&on_eof_wakeup_cb);

            match crate::pty_poller::spawn_managed_pty_reader(
                fd,
                poller.clone(),
                token,
                Arc::clone(&reader_cancelled),
                crate::pty_poller::PTY_READER_IDLE,
                crate::pty_poller::PTY_BATCH_BUDGET,
                move |chunk| chunk_pipeline.ingest_chunk(chunk, true),
                move || {
                    let exit_code = eof_child
                        .lock()
                        .as_mut()
                        .and_then(|c| c.wait().ok())
                        .map(|status| status.exit_code() as i32);
                    eof_exited.store(true, Ordering::Release);
                    eof_events
                        .lock()
                        .push(TerminalNotification::Exited(exit_code));
                    eof_wp.store(false, Ordering::Release);
                    (eof_wcb)();
                },
            ) {
                Ok(_handle) => {
                    poller_token = Some(token);
                    true
                }
                Err(_) => false,
            }
        } else {
            false
        };

        #[cfg(not(unix))]
        let started_unix_poller = false;

        if !started_unix_poller {
            let mut reader = pair
                .master
                .try_clone_reader()
                .context("failed to clone PTY reader")?;
            let cancelled = Arc::clone(&reader_cancelled);
            thread::Builder::new()
                .name("pane-pty-reader".to_string())
                .spawn(move || {
                    let mut buf = vec![0u8; crate::pty_poller::PTY_BATCH_BYTES];
                    loop {
                        if cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => on_chunk_pipeline.ingest_chunk(&buf[..n], true),
                            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        }
                    }

                    if !cancelled.load(Ordering::Acquire) {
                        let exit_code = on_eof_child
                            .lock()
                            .as_mut()
                            .and_then(|c| c.wait().ok())
                            .map(|status| status.exit_code() as i32);
                        on_eof_exited.store(true, Ordering::Release);
                        on_eof_events
                            .lock()
                            .push(TerminalNotification::Exited(exit_code));
                        on_eof_wakeup_pending.store(false, Ordering::Release);
                        (on_eof_wakeup_cb)();
                    }
                })
                .context("failed to spawn PTY reader thread")?;
        }

        Ok(Self {
            pipeline,
            pty_master: Arc::new(Mutex::new(Some(pair.master))),
            pty_writer,
            child: child_arc,
            live_title,
            query_palette,
            cursor_programs_lock,
            exited,
            last_input_ms,
            reader_cancelled,
            #[cfg(unix)]
            poller_token,
        })
    }

    /// Updates the RGB palette used to answer OSC 4 / 10 / 11 / 12 color queries.
    pub fn set_query_palette(&self, palette: TerminalQueryPalette) {
        *self.query_palette.lock() = palette;
    }

    /// When locked, ignores program `DECSCUSR` cursor-shape overrides and renders the user's
    /// configured default cursor shape (while still respecting cursor visibility).
    pub fn set_cursor_programs_lock(&self, locked: bool) {
        let prev = self.cursor_programs_lock.swap(locked, Ordering::AcqRel);
        if prev != locked {
            self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
            self.pipeline.trigger_wakeup();
        }
    }

    pub fn grid_revision(&self) -> u64 {
        self.pipeline.grid_revision.load(Ordering::Acquire)
    }

    pub fn advance_bytes(&self, bytes: &[u8]) {
        self.pipeline.ingest_chunk(bytes, false);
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
        self.resize_with_pty_notify(cols, rows, cell_width, cell_height, true);
    }

    pub fn resize_with_pty_notify(
        &self,
        cols: u16,
        rows: u16,
        cell_width: u16,
        cell_height: u16,
        notify_pty: bool,
    ) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let dims = TermDimensions {
            cols: cols as usize,
            rows: rows as usize,
        };
        {
            let mut term = self.pipeline.term.lock();
            if term.columns() == dims.cols && term.screen_lines() == dims.rows {
                return;
            }
            term.resize(dims);
            if !term.mode().contains(TermMode::ALT_SCREEN) {
                let new_hist = term.grid().history_size();
                let mut tracked = self.pipeline.tracked_primary_history.lock();
                if new_hist > *tracked {
                    self.pipeline
                        .history_pushed_total
                        .fetch_add((new_hist - *tracked) as u64, Ordering::Relaxed);
                }
                *tracked = new_hist;
            }
        }
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
        if notify_pty {
            self.flush_pty_resize(cols, rows, cell_width, cell_height);
        }
    }

    pub fn flush_pty_resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if let Some(master) = self.pty_master.lock().as_ref() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: cols.saturating_mul(cell_width),
                pixel_height: rows.saturating_mul(cell_height),
            });
        }
    }

    /// Returns whether the shell is currently sitting at an idle prompt (tracked via OSC 133).
    pub fn is_at_idle_prompt(&self) -> bool {
        self.pipeline.at_idle_prompt.load(Ordering::Acquire)
    }

    /// Returns `(total_archived_lines, compressed_bytes)` for this terminal's compressed archive.
    pub fn archived_scrollback_stats(&self) -> (usize, usize) {
        let archive = self.pipeline.scrollback_archive.lock();
        (archive.total_lines(), archive.compressed_bytes())
    }

    /// Spills up to `max_lines` oldest live scrollback lines into the compressed archive and seals
    /// any pending hot rows. Returns the number of lines archived.
    pub fn archive_scrollback_lines(&self, max_lines: usize) -> usize {
        let live_cap = self.pipeline.live_scrollback_cap.load(Ordering::Relaxed);
        let mut term = self.pipeline.term.lock();
        self.pipeline
            .spill_oldest_live_lines_locked(&mut term, max_lines, live_cap, true)
    }

    pub fn mode(&self) -> TermMode {
        *self.pipeline.term.lock().mode()
    }

    pub fn display_offset(&self) -> usize {
        self.pipeline.term.lock().grid().display_offset()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.pipeline.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn is_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn title(&self) -> Option<String> {
        self.live_title.lock().clone()
    }

    pub fn cwd(&self) -> PathBuf {
        self.pipeline.live_cwd.lock().clone()
    }

    pub fn drain_notifications(&self) -> Vec<TerminalNotification> {
        self.pipeline.wakeup_pending.store(false, Ordering::Release);
        std::mem::take(&mut *self.pipeline.events.lock())
    }

    pub fn scroll_display(&self, delta: i32) {
        if delta == 0 {
            return;
        }
        self.pipeline.term.lock().scroll_display(Scroll::Delta(delta));
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
        (self.pipeline.wakeup_cb)();
    }

    pub fn scroll_to_bottom(&self) {
        self.pipeline.term.lock().scroll_display(Scroll::Bottom);
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
        (self.pipeline.wakeup_cb)();
    }

    pub fn scroll_to_offset(&self, target_offset: usize) {
        let mut term = self.pipeline.term.lock();
        let history = term.grid().history_size();
        let clamped = target_offset.min(history) as i32;
        let cur = term.grid().display_offset() as i32;
        let delta = clamped - cur;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
            self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
        }
        drop(term);
        (self.pipeline.wakeup_cb)();
    }

    pub fn scroll_to_line(&self, line: i32) {
        let mut term = self.pipeline.term.lock();
        let rows = term.screen_lines() as i32;
        let history = term.grid().history_size() as i32;
        let target_offset = (-line + rows / 2).clamp(0, history);
        let cur = term.grid().display_offset() as i32;
        let delta = target_offset - cur;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
            self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
        }
    }

    pub fn start_selection(&self, kind: SelectionType, point: Point, side: Side) {
        let mut term = self.pipeline.term.lock();
        selection::start_selection(&mut term, kind, point, side);
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn update_selection(&self, point: Point, side: Side) {
        let mut term = self.pipeline.term.lock();
        selection::update_selection(&mut term, point, side);
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn clear_selection(&self) {
        self.pipeline.term.lock().selection = None;
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn selected_text(&self) -> Option<String> {
        self.pipeline.term.lock().selection_to_string()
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
        let cancel = AtomicBool::new(false);
        self.search_with_options_cancellable(query, options, &cancel)
    }

    pub fn search_with_options_cancellable(
        &self,
        query: &str,
        options: SearchOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<SearchMatch>, String> {
        if query.is_empty() || cancel.load(Ordering::Relaxed) {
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
        let needle = if !options.regex && !options.case_sensitive {
            query.to_lowercase()
        } else {
            query.to_string()
        };

        // 1. Search compressed scrollback archive first (without holding `term` lock).
        let (mut matches, archive_total) = {
            let archive = self.pipeline.scrollback_archive.lock();
            let total = archive.total_lines();
            if total > 0 {
                let archived_hits = archive.search_cancellable_with_limit(
                    query,
                    options,
                    cancel,
                    MAX_SEARCH_MATCHES,
                )?;
                (archived_hits, total)
            } else {
                (Vec::new(), 0)
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }

        // 2. Search live terminal grid, reusing single `text` and `col_offsets` buffers
        //    and polling `cancel` every 64 lines.
        let term = self.pipeline.term.lock();
        let grid = term.grid();
        let history = grid.history_size() as i32;
        let screen_lines = grid.screen_lines() as i32;
        let cols = grid.columns();

        if archive_total > 0 {
            let archive_base = -history - (archive_total as i32);
            for m in &mut matches {
                m.line += archive_base;
            }
        }
        if matches.len() >= MAX_SEARCH_MATCHES {
            return Ok(matches);
        }

        let lowercase_inline = compiled_regex.is_none() && !options.case_sensitive;
        let mut text = String::with_capacity(cols);
        let mut col_offsets: Vec<(usize, usize)> = Vec::with_capacity(cols + 1);
        let mut scanned_lines = 0usize;

        for line_idx in (-history)..screen_lines {
            if (scanned_lines & 63) == 0 && cancel.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            scanned_lines += 1;

            let row = &grid[Line(line_idx)];
            text.clear();
            col_offsets.clear();
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                col_offsets.push((text.len(), col));
                if lowercase_inline {
                    for lc in cell.c.to_lowercase() {
                        text.push(lc);
                    }
                } else {
                    text.push(cell.c);
                }
            }
            col_offsets.push((text.len(), cols));

            if let Some(re) = &compiled_regex {
                for m in re.find_iter(&text) {
                    if m.start() == m.end() {
                        continue;
                    }
                    let start_col = byte_offset_to_col(&col_offsets, m.start(), 0);
                    let end_col = byte_offset_to_col(&col_offsets, m.end(), cols);
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col: end_col.max(start_col + 1),
                    });
                    if matches.len() >= MAX_SEARCH_MATCHES {
                        return Ok(matches);
                    }
                }
            } else {
                let mut start = 0usize;
                while let Some(pos) = text[start..].find(&needle) {
                    let byte_start = start + pos;
                    let byte_end = byte_start + needle.len();
                    let start_col = byte_offset_to_col(&col_offsets, byte_start, 0);
                    let end_col = byte_offset_to_col(&col_offsets, byte_end, cols);
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col: end_col.max(start_col + 1),
                    });
                    start = byte_end;
                    if matches.len() >= MAX_SEARCH_MATCHES {
                        return Ok(matches);
                    }
                }
            }
        }
        Ok(matches)
    }

    pub fn line_text_at_viewport_row(&self, viewport_row: usize) -> Option<String> {
        let term = self.pipeline.term.lock();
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

    /// Reads up to `max_lines` of terminal text (viewport only, or including scrollback history)
    /// in chronological top-to-bottom order, trimming trailing whitespace on each line.
    pub fn read_text_lines(&self, max_lines: usize, include_scrollback: bool) -> Vec<String> {
        let term = self.pipeline.term.lock();
        let grid = term.grid();
        let rows = term.screen_lines();
        let cols = term.columns();
        let history = if include_scrollback {
            grid.history_size()
        } else {
            0
        };
        let total = history + rows;
        let cap = max_lines.clamp(1, 2000).min(total);
        let start_line = (rows as i32) - (cap as i32);
        let mut lines = Vec::with_capacity(cap);
        for line_idx in start_line..(rows as i32) {
            let row = &grid[Line(line_idx)];
            let mut buf = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                buf.push(cell.c);
            }
            lines.push(buf.trim_end().to_string());
        }
        lines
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
        let default_shape = to_cursor_shape(shape);
        *self.pipeline.default_cursor_shape.lock() = default_shape;
        self.pipeline
            .live_scrollback_cap
            .store(scrollback_lines, Ordering::Relaxed);
        let mut term = self.pipeline.term.lock();
        let config = TermConfig {
            scrolling_history: alacritty_history_limit(scrollback_lines),
            default_cursor_style: CursorStyle {
                shape: default_shape,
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
        if !term.mode().contains(TermMode::ALT_SCREEN) {
            *self.pipeline.tracked_primary_history.lock() = term.grid().history_size();
        }
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
    }

    pub fn snapshot(
        &self,
        search_matches: &[SearchMatch],
        active_match: Option<usize>,
    ) -> TerminalSnapshot {
        let (snap, sync_timed_out) = {
            let term = self.pipeline.term.lock();
            let display_offset = term.grid().display_offset();
            let mut timed_out = false;

            {
                let mut frozen_guard = self.pipeline.sync_frozen.lock();
                if let Some((frozen, started)) = frozen_guard.as_ref() {
                    if started.elapsed() >= SYNC_TIMEOUT {
                        *frozen_guard = None;
                        timed_out = true;
                    } else if display_offset == 0 {
                        return frozen.clone();
                    }
                }
            }

            let snap = build_snapshot_from_term(
                &term,
                self.pipeline.history_pushed_total.load(Ordering::Relaxed),
                search_matches,
                active_match,
                self.pipeline.locked_cursor_shape(),
            );
            (snap, timed_out)
        };

        if sync_timed_out {
            self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
            self.pipeline.trigger_wakeup();
        }
        snap
    }

    pub fn kill(&self) {
        self.reader_cancelled.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(token) = self.poller_token {
            crate::pty_poller::IdlePtyPoller::global().unregister(token);
        }
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
        }
    }

    pub fn update_cursor_style(&self, shape: CursorStyleSetting, blink: bool, scrollback: usize) {
        let default_shape = to_cursor_shape(shape);
        *self.pipeline.default_cursor_shape.lock() = default_shape;
        self.pipeline
            .live_scrollback_cap
            .store(scrollback, Ordering::Relaxed);
        let mut term = self.pipeline.term.lock();
        let cfg = TermConfig {
            scrolling_history: alacritty_history_limit(scrollback),
            default_cursor_style: CursorStyle {
                shape: default_shape,
                blinking: blink,
            },
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        };
        term.set_options(cfg);
        if !term.mode().contains(TermMode::ALT_SCREEN) {
            *self.pipeline.tracked_primary_history.lock() = term.grid().history_size();
        }
        self.pipeline.grid_revision.fetch_add(1, Ordering::Release);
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
    let _ = crate::prompt_render::write_zero_fork_zsh_prompt_script(prompt);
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
typeset -g _TERM_EMU_ORIG_PROMPT="${PROMPT:-%n@%m %1~ %# }"
typeset -g _TERM_EMU_ORIG_RPROMPT="${RPROMPT:-}"
if [[ -n "${TERM_EMU_PROMPT_ZSH_SCRIPT:-}" && -r "${TERM_EMU_PROMPT_ZSH_SCRIPT}" ]]; then
  # Zero-fork pure-zsh native prompt renderer (replaces per-prompt binary forks).
  builtin source "${TERM_EMU_PROMPT_ZSH_SCRIPT}"
else
  zmodload zsh/datetime 2>/dev/null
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
    if (( _TERM_EMU_HAD_CMD )); then
      builtin printf '\033]133;D;%d\007' "$_ec"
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
      local _g="${TERM_EMU_PROMPT_GLYPH:-❯}"
      if (( _ec == 0 )); then
        PROMPT=$'%{\033]133;A\007%}%F{141}'"${_g}"$'%f %{\033]133;B\007%}'
      else
        PROMPT=$'%{\033]133;A\007%}%F{203}'"${_g}"$'%f %{\033]133;B\007%}'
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
fi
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

    fn row_text(row: &RenderRow) -> String {
        row.cells
            .iter()
            .filter(|c| !c.flags.contains(Flags::WIDE_CHAR_SPACER))
            .map(|c| c.c)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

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

    #[test]
    fn dec_2026_bsu_esu_freezes_and_releases_snapshot() {
        let wakeups = Arc::new(AtomicUsize::new(0));
        let wakeups_cb = Arc::clone(&wakeups);
        let engine = TerminalEngine::new_headless_with_wakeup(
            40,
            6,
            100,
            Arc::new(move || {
                wakeups_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        engine.advance_bytes(b"frame-0\r\n");
        assert_eq!(row_text(&engine.snapshot(&[], None).grid[0]), "frame-0");

        // Begin Synchronized Update (CSI ?2026h) and write partial frame while frozen.
        let rev_before = engine.grid_revision();
        engine.advance_bytes(b"\x1b[?2026h\x1b[Hpartial-1");
        assert_eq!(
            row_text(&engine.snapshot(&[], None).grid[0]),
            "frame-0",
            "snapshot must stay frozen at display_offset == 0 during BSU"
        );
        // Alacritty still receives bytes underneath (preventing DA/DSR deadlocks).
        assert_eq!(
            engine.line_text_at_viewport_row(0).unwrap().trim_end(),
            "partial-1"
        );

        // Split ESU across chunks (`\x1b[?20` + `26l`).
        engine.advance_bytes(b"\x1b[H\x1b[Kframe-1\x1b[?20");
        assert_eq!(row_text(&engine.snapshot(&[], None).grid[0]), "frame-0");
        engine.advance_bytes(b"26l");
        assert_eq!(row_text(&engine.snapshot(&[], None).grid[0]), "frame-1");
        assert!(engine.grid_revision() > rev_before);
        assert!(wakeups.load(Ordering::SeqCst) >= 1);

        // DCS =1s / =2s form also freezes and releases, and display_offset > 0 bypasses freeze.
        engine.advance_bytes(b"\r\nline-a\r\nline-b\r\nline-c\r\nline-d\r\nline-e\r\nline-f");
        engine.advance_bytes(b"\x1bP=1s\x1b\\\x1b[H\x1b[Kdcs-partial");
        assert_ne!(row_text(&engine.snapshot(&[], None).grid[0]), "dcs-partial");
        // Scrolling into history (display_offset > 0) must return live history, not frozen bottom.
        engine.scroll_display(1);
        assert_eq!(engine.snapshot(&[], None).display_offset, 1);
        engine.scroll_to_bottom();
        engine.advance_bytes(b"\x1b[H\x1b[Kdcs-final\x1bP=2s\x1b\\");
        assert_eq!(row_text(&engine.snapshot(&[], None).grid[0]), "dcs-final");
    }

    #[test]
    fn dec_2026_freeze_expires_after_sync_timeout() {
        let wakeups = Arc::new(AtomicUsize::new(0));
        let wakeups_cb = Arc::clone(&wakeups);
        let engine = TerminalEngine::new_headless_with_wakeup(
            40,
            6,
            100,
            Arc::new(move || {
                wakeups_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        engine.advance_bytes(b"before-freeze");
        engine.advance_bytes(b"\x1b[?2026h\x1b[Hafter-freeze ");
        assert_eq!(
            row_text(&engine.snapshot(&[], None).grid[0]),
            "before-freeze"
        );

        let rev_while_frozen = engine.grid_revision();
        let wakeups_before = wakeups.load(Ordering::SeqCst);

        // Backdate the freeze timestamp past SYNC_TIMEOUT (2s) to verify forced thaw.
        {
            let mut guard = engine.pipeline.sync_frozen.lock();
            if let Some((_, started)) = guard.as_mut() {
                *started = Instant::now() - SYNC_TIMEOUT - Duration::from_millis(25);
            }
        }

        let thawed = engine.snapshot(&[], None);
        assert_eq!(row_text(&thawed.grid[0]), "after-freeze");
        assert!(engine.pipeline.sync_frozen.lock().is_none());
        assert!(engine.grid_revision() > rev_while_frozen);
        assert!(wakeups.load(Ordering::SeqCst) > wakeups_before);
    }

    #[test]
    fn render_row_abs_line_and_stamp_stay_invariant_across_scroll() {
        let engine = TerminalEngine::new_headless(40, 5, 200);
        engine.advance_bytes(b"line-0\r\nline-1\r\nline-2\r\nline-3\r\nline-4");

        let snap0 = engine.snapshot(&[], None);
        let line0_id = (snap0.grid[0].abs_line, snap0.grid[0].stamp);
        let line1_id = (snap0.grid[1].abs_line, snap0.grid[1].stamp);
        let line2_id = (snap0.grid[2].abs_line, snap0.grid[2].stamp);
        assert_ne!(line0_id.1, 0);
        assert_ne!(line0_id.1, line1_id.1);

        // Scroll 3 new lines in, pushing line-0..line-2 into scrollback history.
        engine.advance_bytes(b"\r\nline-5\r\nline-6\r\nline-7");
        let snap1 = engine.snapshot(&[], None);
        // line-3 moved from viewport row 3 -> row 0; its abs_line and stamp stay invariant.
        assert_eq!(row_text(&snap1.grid[0]), "line-3");
        assert_eq!(snap1.grid[0].abs_line, snap0.grid[3].abs_line);
        assert_eq!(snap1.grid[0].stamp, snap0.grid[3].stamp);

        // Scroll viewport up by 3 lines to view line-0..line-2 again.
        engine.scroll_display(3);
        let snap2 = engine.snapshot(&[], None);
        assert_eq!(row_text(&snap2.grid[0]), "line-0");
        assert_eq!(row_text(&snap2.grid[1]), "line-1");
        assert_eq!(row_text(&snap2.grid[2]), "line-2");
        assert_eq!((snap2.grid[0].abs_line, snap2.grid[0].stamp), line0_id);
        assert_eq!((snap2.grid[1].abs_line, snap2.grid[1].stamp), line1_id);
        assert_eq!((snap2.grid[2].abs_line, snap2.grid[2].stamp), line2_id);

        // Applying a search highlight must mutate the row's stamp.
        let hits = engine.search("line-0");
        let snap_highlighted = engine.snapshot(&hits, Some(0));
        assert_eq!(snap_highlighted.grid[0].abs_line, line0_id.0);
        assert_ne!(snap_highlighted.grid[0].stamp, line0_id.1);

        // Roundtripping through alt screen preserves primary screen abs_line numbering.
        engine.scroll_to_bottom();
        engine.advance_bytes(b"\x1b[?1049halt-screen-line\x1b[?1049l");
        let snap_after_alt = engine.snapshot(&[], None);
        assert_eq!(row_text(&snap_after_alt.grid[0]), "line-3");
        assert_eq!(snap_after_alt.grid[0].abs_line, snap0.grid[3].abs_line);
        assert_eq!(snap_after_alt.grid[0].stamp, snap0.grid[3].stamp);
    }

    #[test]
    fn osc_133_prompt_state_transitions() {
        let engine = TerminalEngine::new_headless(80, 24, 100);
        assert!(!engine.is_at_idle_prompt());

        // OSC 133;A (BEL) -> idle prompt
        engine.advance_bytes(b"\x1b]133;A\x07$ ");
        assert!(engine.is_at_idle_prompt());

        // OSC 133;B (ST, split across chunks) -> still idle prompt
        engine.advance_bytes(b"\x1b]133;");
        engine.advance_bytes(b"B;k=i\x1b\\");
        assert!(engine.is_at_idle_prompt());

        // OSC 133;C (command executing) -> not idle
        engine.advance_bytes(b"\x1b]133;C\x07running cargo test...\r\n");
        assert!(!engine.is_at_idle_prompt());

        // OSC 133;D;0 (command finished, before next prompt) -> still not idle
        engine.advance_bytes(b"\x1b]133;D;0\x07");
        assert!(!engine.is_at_idle_prompt());

        // Next prompt OSC 133;A -> idle again
        engine.advance_bytes(b"\x1b]133;A;aid=99\x1b\\> \x1b]133;B\x07");
        assert!(engine.is_at_idle_prompt());
    }

    #[test]
    fn cancellable_search_respects_cancel_and_searches_archive() {
        // Small live cap (32) so writing 220 lines spills >= 128 lines into ScrollbackArchive.
        let engine = TerminalEngine::new_headless(64, 8, 32);
        let mut payload = String::new();
        for i in 0..220 {
            if i == 10 || i == 205 {
                payload.push_str(&format!("row-{i:03} SPECIAL_MATCH_TAG\r\n"));
            } else {
                payload.push_str(&format!("row-{i:03} regular output line\r\n"));
            }
        }
        engine.advance_bytes(payload.as_bytes());

        let (archived_lines, compressed_bytes) = engine.archived_scrollback_stats();
        assert!(
            archived_lines >= PAGE_LINES,
            "expected >= {PAGE_LINES} lines spilled to archive, got {archived_lines}"
        );
        assert!(compressed_bytes > 0);

        let cancel = AtomicBool::new(false);
        let hits = engine
            .search_with_options_cancellable(
                "special_match_tag",
                SearchOptions::default(),
                &cancel,
            )
            .unwrap();
        assert_eq!(
            hits.len(),
            2,
            "expected match in both compressed archive (row 10) and live grid (row 205), got {hits:?}"
        );
        assert!(hits[0].line < hits[1].line);

        // Cancelled search must bail out early with empty results.
        let cancelled = AtomicBool::new(true);
        let aborted = engine
            .search_with_options_cancellable(
                "special_match_tag",
                SearchOptions::default(),
                &cancelled,
            )
            .unwrap();
        assert!(aborted.is_empty());

        // Explicit archive_scrollback_lines spills remaining live history cleanly.
        let before_archived = engine.archived_scrollback_stats().0;
        let spilled = engine.archive_scrollback_lines(16);
        assert!(spilled > 0);
        assert_eq!(
            engine.archived_scrollback_stats().0,
            before_archived + spilled
        );
    }

    #[test]
    fn dec_2026_dsr_query_responds_immediately_while_frozen() {
        struct CaptureWriter(Arc<Mutex<Vec<u8>>>);
        impl Write for CaptureWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let engine = TerminalEngine::new_headless(40, 6, 100);
        let captured = Arc::new(Mutex::new(Vec::new()));
        *engine.pty_writer.lock() = Some(Box::new(CaptureWriter(Arc::clone(&captured))));

        engine.advance_bytes(b"hello\x1b[?2026h\x1b[6n");
        // Snapshot is frozen, yet DSR (`CSI 6 n`) must have written its response immediately.
        assert!(engine.pipeline.sync_frozen.lock().is_some());
        let reply = String::from_utf8(captured.lock().clone()).unwrap();
        assert!(
            reply.starts_with("\x1b[") && reply.ends_with('R'),
            "expected immediate DSR cursor reply during BSU, got {reply:?}"
        );
    }

    #[test]
    fn resolve_query_palette_rgb_covers_ansi_256_and_named_colors() {
        let mut palette = TerminalQueryPalette::default();
        palette.fg = (0x11, 0x22, 0x33);
        palette.bg = (0x44, 0x55, 0x66);
        palette.cursor = (0x77, 0x88, 0x99);
        for i in 0..16 {
            palette.ansi[i] = (i as u8 * 10, i as u8 * 11, i as u8 * 12);
        }

        // ANSI 0..=15
        for i in 0..16 {
            let rgb = resolve_query_palette_rgb(&palette, i);
            assert_eq!((rgb.r, rgb.g, rgb.b), palette.ansi[i]);
        }

        // 256-color 6x6x6 cube (16..=231)
        assert_eq!(
            resolve_query_palette_rgb(&palette, 16),
            Rgb { r: 0x00, g: 0x00, b: 0x00 }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, 196), // r=5, g=0, b=0
            Rgb { r: 0xFF, g: 0x00, b: 0x00 }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, 21), // r=0, g=0, b=5
            Rgb { r: 0x00, g: 0x00, b: 0xFF }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, 231), // r=5, g=5, b=5
            Rgb { r: 0xFF, g: 0xFF, b: 0xFF }
        );

        // Grayscale ramp (232..=255)
        assert_eq!(
            resolve_query_palette_rgb(&palette, 232),
            Rgb { r: 8, g: 8, b: 8 }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, 255),
            Rgb { r: 238, g: 238, b: 238 }
        );

        // Named Foreground, Background, Cursor
        assert_eq!(
            resolve_query_palette_rgb(&palette, NamedColor::Foreground as usize),
            Rgb { r: 0x11, g: 0x22, b: 0x33 }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, NamedColor::Background as usize),
            Rgb { r: 0x44, g: 0x55, b: 0x66 }
        );
        assert_eq!(
            resolve_query_palette_rgb(&palette, NamedColor::Cursor as usize),
            Rgb { r: 0x77, g: 0x88, b: 0x99 }
        );
    }

    #[test]
    fn osc_color_queries_reply_with_live_palette() {
        struct CaptureWriter(Arc<Mutex<Vec<u8>>>);
        impl Write for CaptureWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let engine = TerminalEngine::new_headless(40, 6, 100);
        let captured = Arc::new(Mutex::new(Vec::new()));
        *engine.pty_writer.lock() = Some(Box::new(CaptureWriter(Arc::clone(&captured))));

        let mut palette = TerminalQueryPalette::default();
        palette.fg = (0xAB, 0xCD, 0xEF);
        palette.bg = (0x10, 0x20, 0x30);
        palette.cursor = (0xFE, 0xDC, 0xBA);
        palette.ansi[1] = (0xCC, 0x33, 0x11);
        engine.set_query_palette(palette);

        // Query OSC 10 (fg), OSC 11 (bg), OSC 12 (cursor), OSC 4;1 (ANSI red)
        engine.advance_bytes(b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;1;?\x07");
        let reply = String::from_utf8(captured.lock().clone()).unwrap();
        assert!(reply.contains("\x1b]10;rgb:abab/cdcd/efef\x07"), "got {reply:?}");
        assert!(reply.contains("\x1b]11;rgb:1010/2020/3030\x07"), "got {reply:?}");
        assert!(reply.contains("\x1b]12;rgb:fefe/dcdc/baba\x07"), "got {reply:?}");
        assert!(reply.contains("\x1b]4;1;rgb:cccc/3333/1111\x07"), "got {reply:?}");
    }

    #[test]
    fn sgr_58_underline_color_populates_render_cell_and_row_stamp() {
        let engine = TerminalEngine::new_headless(40, 4, 100);
        engine.advance_bytes(b"\x1b[4:3;58:2::255:100:50mA\x1b[0m");
        let snap1 = engine.snapshot(&[], None);
        assert_eq!(snap1.grid[0].cells[0].c, 'A');
        assert_eq!(
            snap1.grid[0].cells[0].underline_color,
            Some(Color::Spec(Rgb {
                r: 255,
                g: 100,
                b: 50
            }))
        );
        let stamp1 = snap1.grid[0].stamp;

        // Changing underline color on the same character must change the row stamp.
        engine.advance_bytes(b"\x1b[H\x1b[4:3;58:5:196mA\x1b[0m");
        let snap2 = engine.snapshot(&[], None);
        assert_eq!(
            snap2.grid[0].cells[0].underline_color,
            Some(Color::Indexed(196))
        );
        assert_ne!(snap2.grid[0].stamp, stamp1);
    }

    #[test]
    fn cursor_programs_lock_ignores_decscusr_but_preserves_visibility() {
        let engine = TerminalEngine::new_headless(40, 4, 100);
        // Default shape is Block. Send DECSCUSR 5 (blinking beam).
        engine.advance_bytes(b"\x1b[5 q");
        assert_eq!(engine.snapshot(&[], None).cursor.shape, CursorShape::Beam);

        // Lock cursor shape -> reverts to configured default (Block).
        engine.set_cursor_programs_lock(true);
        let locked_snap = engine.snapshot(&[], None);
        assert_eq!(locked_snap.cursor.shape, CursorShape::Block);
        assert!(locked_snap.cursor.visible);

        // Hiding cursor via DECTCEM must still hide it even when locked.
        engine.advance_bytes(b"\x1b[?25l");
        let hidden_snap = engine.snapshot(&[], None);
        assert_eq!(hidden_snap.cursor.shape, CursorShape::Hidden);
        assert!(!hidden_snap.cursor.visible);

        // Showing cursor again restores locked default shape.
        engine.advance_bytes(b"\x1b[?25h");
        assert_eq!(engine.snapshot(&[], None).cursor.shape, CursorShape::Block);

        // Updating user cursor style updates the locked shape.
        engine.update_cursor_style(CursorStyleSetting::Underline, false, 100);
        assert_eq!(
            engine.snapshot(&[], None).cursor.shape,
            CursorShape::Underline
        );

        // Unlocking resumes DECSCUSR Beam override.
        engine.set_cursor_programs_lock(false);
        assert_eq!(engine.snapshot(&[], None).cursor.shape, CursorShape::Beam);
    }
}
