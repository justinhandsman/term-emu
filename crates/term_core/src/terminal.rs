use crate::activity::now_unix_ms;
use crate::osc::{OscEvent, OscScanner, percent_decode};
use crate::persistence::{
    AppSettings, CursorStyleSetting, DEFAULT_SEMANTIC_ESCAPE_CHARS, TerminalPromptSettings,
};
use crate::prompt_render::{
    native_prompt_config_path, sanitize_prompt_glyph, should_use_native_prompt,
};
use crate::selection;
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
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;

const MAX_COMMAND_BLOCKS: usize = 200;
const MAX_BLOCK_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_OSC133_PAYLOAD_BYTES: usize = 4096;
const MAX_COMPLETION_DIR_ENTRIES: usize = 64;
const MAX_COMPLETION_DIR_SCAN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRuntimeOptions {
    pub scrollback_lines: usize,
    pub default_cursor_shape: CursorShape,
    pub default_cursor_blinking: bool,
    pub semantic_escape_chars: String,
}

impl Default for TerminalRuntimeOptions {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            default_cursor_shape: CursorShape::Block,
            default_cursor_blinking: false,
            semantic_escape_chars: DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string(),
        }
    }
}

impl TerminalRuntimeOptions {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let default_cursor_shape = match settings.cursor_shape {
            CursorStyleSetting::Block => CursorShape::Block,
            CursorStyleSetting::Beam => CursorShape::Beam,
            CursorStyleSetting::Underline => CursorShape::Underline,
        };
        Self {
            scrollback_lines: settings.scrollback_lines,
            default_cursor_shape,
            default_cursor_blinking: settings.cursor_blink,
            semantic_escape_chars: settings.semantic_escape_chars.clone(),
        }
    }

    fn into_term_config(self) -> TermConfig {
        TermConfig {
            scrolling_history: self.scrollback_lines,
            default_cursor_style: CursorStyle {
                shape: self.default_cursor_shape,
                blinking: self.default_cursor_blinking,
            },
            semantic_escape_chars: self.semantic_escape_chars,
            osc52: Osc52::OnlyCopy,
            ..TermConfig::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalSpawnConfig {
    pub cwd: PathBuf,
    pub shell: Option<String>,
    pub command: Option<Vec<String>>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback_lines: usize,
    pub runtime: Option<TerminalRuntimeOptions>,
}

impl Default for TerminalSpawnConfig {
    fn default() -> Self {
        Self {
            cwd: dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
            shell: None,
            command: None,
            cols: 80,
            rows: 24,
            scrollback_lines: 10_000,
            runtime: None,
        }
    }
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
    },
    ClipboardStore(String),
    Exited(Option<i32>),
    OutputActivity,
    CommandFinished,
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
    pub col: usize,
    pub row: usize,
    pub shape: CursorShape,
    pub visible: bool,
    pub blinking: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub display_offset: usize,
    pub history_size: usize,
    pub mode: TermMode,
    pub cursor: RenderCursor,
    pub rows_data: Vec<RenderRow>,
    pub has_selection: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalBlockSnapshot {
    pub id: u64,
    pub command: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
    pub is_running: bool,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalBlockSummary {
    pub is_running: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalCompletionKind {
    History,
    Path,
    Builtin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCompletion {
    pub label: String,
    pub insert_text: String,
    pub kind: TerminalCompletionKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy)]
struct GridAnchor {
    line: i32,
    col: usize,
    history_size: usize,
}

#[derive(Debug, Clone)]
struct TrackedCommandBlock {
    id: u64,
    command: String,
    output: String,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    is_running: bool,
    started_at_ms: u64,
    output_start: Option<GridAnchor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Osc133ScanState {
    Ground,
    Escape,
    OscPayload,
    OscEscape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Osc133Marker {
    PromptStart,
    CommandStart,
    CommandExecuted { cmdline: Option<String> },
    CommandFinished { exit_code: Option<i32> },
}

#[derive(Debug)]
struct Osc133BlockTracker {
    state: Osc133ScanState,
    buf: Vec<u8>,
    next_block_id: u64,
    input_start: Option<GridAnchor>,
    blocks: Vec<TrackedCommandBlock>,
    saw_osc133: bool,
    finished_in_chunk: bool,
}

impl Osc133BlockTracker {
    fn new() -> Self {
        Self {
            state: Osc133ScanState::Ground,
            buf: Vec::with_capacity(128),
            next_block_id: 1,
            input_start: None,
            blocks: Vec::new(),
            saw_osc133: false,
            finished_in_chunk: false,
        }
    }

    fn has_running_block(&self) -> bool {
        self.blocks.last().is_some_and(|b| b.is_running)
    }

    fn process_bytes(
        &mut self,
        proc: &mut Processor,
        term: &mut Term<TermEventProxy>,
        bytes: &[u8],
    ) {
        self.finished_in_chunk = false;
        let mut seg_start = 0usize;
        for (idx, &b) in bytes.iter().enumerate() {
            let mut completed_marker: Option<Osc133Marker> = None;
            match self.state {
                Osc133ScanState::Ground => {
                    if b == 0x1b {
                        self.state = Osc133ScanState::Escape;
                    }
                }
                Osc133ScanState::Escape => match b {
                    b']' => {
                        self.buf.clear();
                        self.state = Osc133ScanState::OscPayload;
                    }
                    0x1b => {}
                    _ => self.state = Osc133ScanState::Ground,
                },
                Osc133ScanState::OscPayload => match b {
                    0x07 => {
                        completed_marker = parse_osc133_marker(&self.buf);
                        self.buf.clear();
                        self.state = Osc133ScanState::Ground;
                    }
                    0x1b => {
                        self.state = Osc133ScanState::OscEscape;
                    }
                    _ => {
                        if self.buf.len() < MAX_OSC133_PAYLOAD_BYTES {
                            self.buf.push(b);
                        }
                    }
                },
                Osc133ScanState::OscEscape => match b {
                    b'\\' => {
                        completed_marker = parse_osc133_marker(&self.buf);
                        self.buf.clear();
                        self.state = Osc133ScanState::Ground;
                    }
                    b']' => {
                        self.buf.clear();
                        self.state = Osc133ScanState::OscPayload;
                    }
                    0x1b => {
                        self.buf.clear();
                        self.state = Osc133ScanState::Escape;
                    }
                    _ => {
                        self.buf.clear();
                        self.state = Osc133ScanState::Ground;
                    }
                },
            }

            if let Some(marker) = completed_marker {
                if seg_start <= idx {
                    proc.advance(term, &bytes[seg_start..=idx]);
                }
                self.handle_marker(term, marker);
                seg_start = idx + 1;
            }
        }

        if seg_start < bytes.len() {
            proc.advance(term, &bytes[seg_start..]);
        }
    }

    fn current_anchor(term: &Term<TermEventProxy>) -> GridAnchor {
        let grid = term.grid();
        GridAnchor {
            line: grid.cursor.point.line.0,
            col: grid.cursor.point.column.0,
            history_size: grid.history_size(),
        }
    }

    fn handle_marker(&mut self, term: &Term<TermEventProxy>, marker: Osc133Marker) {
        self.saw_osc133 = true;
        let anchor = Self::current_anchor(term);
        match marker {
            Osc133Marker::PromptStart => {
                // Finalize any still-running block if the shell skipped 133;D.
                self.finalize_running_block(term, anchor, None);
                self.input_start = None;
                self.finished_in_chunk = true;
            }
            Osc133Marker::CommandStart => {
                self.input_start = Some(anchor);
            }
            Osc133Marker::CommandExecuted { cmdline } => {
                self.finalize_running_block(term, anchor, None);
                let command = cmdline
                    .filter(|c| !c.trim().is_empty())
                    .or_else(|| {
                        self.input_start.map(|start| {
                            extract_grid_range(term, start, anchor.line, anchor.col)
                                .trim()
                                .to_string()
                        })
                    })
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| fallback_command_from_grid(term, anchor));
                self.input_start = None;

                let id = self.next_block_id;
                self.next_block_id = self.next_block_id.saturating_add(1);
                self.blocks.push(TrackedCommandBlock {
                    id,
                    command,
                    output: String::new(),
                    exit_code: None,
                    duration_ms: None,
                    is_running: true,
                    started_at_ms: now_unix_ms(),
                    output_start: Some(anchor),
                });
                if self.blocks.len() > MAX_COMMAND_BLOCKS {
                    let excess = self.blocks.len() - MAX_COMMAND_BLOCKS;
                    self.blocks.drain(0..excess);
                }
            }
            Osc133Marker::CommandFinished { exit_code } => {
                self.finalize_running_block(term, anchor, exit_code);
                self.finished_in_chunk = true;
            }
        }
    }

    fn finalize_running_block(
        &mut self,
        term: &Term<TermEventProxy>,
        end_anchor: GridAnchor,
        exit_code: Option<i32>,
    ) {
        let Some(block) = self.blocks.last_mut() else {
            return;
        };
        if !block.is_running {
            return;
        }
        if !term.mode().contains(TermMode::ALT_SCREEN)
            && let Some(start) = block.output_start
        {
            let captured = extract_grid_range(term, start, end_anchor.line, end_anchor.col);
            block.output = clean_block_output(&captured);
        }
        block.exit_code = exit_code;
        block.duration_ms = Some(now_unix_ms().saturating_sub(block.started_at_ms));
        block.is_running = false;
        block.output_start = None;
    }

    fn summary(&self) -> (usize, Option<TerminalBlockSummary>) {
        let count = self.blocks.len();
        let last = self.blocks.last().map(|block| TerminalBlockSummary {
            is_running: block.is_running,
            exit_code: block.exit_code,
            duration_ms: block.duration_ms,
        });
        (count, last)
    }

    fn recent_commands(&self, limit: usize) -> Vec<String> {
        if limit == 0 || self.blocks.is_empty() {
            return Vec::new();
        }
        let start_idx = self.blocks.len().saturating_sub(limit);
        self.blocks[start_idx..]
            .iter()
            .map(|block| block.command.clone())
            .collect()
    }

    fn snapshots(&self, term: &Term<TermEventProxy>, limit: usize) -> Vec<TerminalBlockSnapshot> {
        if limit == 0 || self.blocks.is_empty() {
            return Vec::new();
        }
        let start_idx = self.blocks.len().saturating_sub(limit);
        let in_alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
        let live_anchor = Self::current_anchor(term);
        self.blocks[start_idx..]
            .iter()
            .map(|block| {
                let output = if block.is_running && !in_alt_screen {
                    block
                        .output_start
                        .map(|start| {
                            clean_block_output(&extract_grid_range(
                                term,
                                start,
                                live_anchor.line,
                                live_anchor.col,
                            ))
                        })
                        .unwrap_or_else(|| block.output.clone())
                } else {
                    block.output.clone()
                };
                TerminalBlockSnapshot {
                    id: block.id,
                    command: block.command.clone(),
                    output,
                    exit_code: block.exit_code,
                    duration_ms: block.duration_ms,
                    is_running: block.is_running,
                    started_at_ms: block.started_at_ms,
                }
            })
            .collect()
    }
}

fn parse_osc133_marker(buf: &[u8]) -> Option<Osc133Marker> {
    let text = std::str::from_utf8(buf).ok()?;
    let rest = text.strip_prefix("133;")?;
    let mut parts = rest.split(';');
    let kind = parts.next()?;
    match kind {
        "A" => Some(Osc133Marker::PromptStart),
        "B" => Some(Osc133Marker::CommandStart),
        "C" => {
            let mut cmdline = None;
            for param in parts {
                if let Some(val) = param
                    .strip_prefix("cmdline=")
                    .or_else(|| param.strip_prefix("cmd="))
                {
                    let decoded = percent_decode(val);
                    let trimmed = decoded.trim();
                    if !trimmed.is_empty() {
                        cmdline = Some(trimmed.to_string());
                    }
                }
            }
            Some(Osc133Marker::CommandExecuted { cmdline })
        }
        "D" => {
            let exit_code = parts.next().and_then(|raw| raw.trim().parse::<i32>().ok());
            Some(Osc133Marker::CommandFinished { exit_code })
        }
        _ => None,
    }
}

fn extract_grid_range(
    term: &Term<TermEventProxy>,
    start: GridAnchor,
    end_line: i32,
    end_col: usize,
) -> String {
    let grid = term.grid();
    let cols = grid.columns();
    if cols == 0 {
        return String::new();
    }
    let scroll_shift = grid.history_size().saturating_sub(start.history_size) as i32;
    let topmost = term.topmost_line().0;
    let bottommost = term.bottommost_line().0;
    let start_line = (start.line.saturating_sub(scroll_shift)).clamp(topmost, bottommost);
    let end_line = end_line.clamp(topmost, bottommost);
    if start_line > end_line || (start_line == end_line && start.col >= end_col) {
        return String::new();
    }

    let mut out = String::new();
    let mut prev_wrapped = false;

    for line_idx in start_line..=end_line {
        let col_from = if line_idx == start_line {
            start.col.min(cols)
        } else {
            0
        };
        let col_to = if line_idx == end_line {
            end_col.min(cols)
        } else {
            cols
        };
        if line_idx == end_line && col_to == 0 && start_line < end_line {
            break;
        }
        if line_idx > start_line && !prev_wrapped {
            out.push('\n');
        }

        let row = &grid[Line(line_idx)];
        let mut line_str = String::with_capacity(col_to.saturating_sub(col_from));
        for col in col_from..col_to {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            line_str.push(cell.c);
        }

        let wrapped = col_to == cols
            && cols > 0
            && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        if wrapped {
            out.push_str(&line_str);
        } else {
            out.push_str(line_str.trim_end_matches(' '));
        }
        prev_wrapped = wrapped;

        if out.len() >= MAX_BLOCK_OUTPUT_BYTES {
            break;
        }
    }

    truncate_utf8_bytes(out, MAX_BLOCK_OUTPUT_BYTES)
}

fn fallback_command_from_grid(term: &Term<TermEventProxy>, anchor: GridAnchor) -> String {
    let grid = term.grid();
    let cols = grid.columns();
    if cols == 0 {
        return String::new();
    }
    let topmost = term.topmost_line().0;
    let bottommost = term.bottommost_line().0;
    let candidate_line = if anchor.col == 0 {
        anchor.line.saturating_sub(1)
    } else {
        anchor.line
    };
    if candidate_line < topmost || candidate_line > bottommost {
        return String::new();
    }
    let row = &grid[Line(candidate_line)];
    let mut text = String::with_capacity(cols);
    for col in 0..cols {
        let cell = &row[Column(col)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        text.push(cell.c);
    }
    let trimmed = text.trim();
    for prompt_marker in ["❯ ", "$ ", "% ", "# "] {
        if let Some((_, after)) = trimmed.rsplit_once(prompt_marker) {
            let cmd = after.trim();
            if !cmd.is_empty() {
                return cmd.to_string();
            }
        }
    }
    trimmed.to_string()
}

fn clean_block_output(raw: &str) -> String {
    let stripped_leading = raw.strip_prefix('\n').unwrap_or(raw);
    let trimmed_end = stripped_leading.trim_end_matches('\n');
    truncate_utf8_bytes(trimmed_end.to_string(), MAX_BLOCK_OUTPUT_BYTES)
}

fn truncate_utf8_bytes(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut cut = max_bytes;
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    s
}

#[derive(Debug, Clone, Copy)]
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
            Event::ClipboardStore(_, text) => {
                self.events
                    .lock()
                    .push(TerminalNotification::ClipboardStore(text));
                self.trigger_wakeup();
            }
            Event::PtyWrite(response) => {
                if let Some(writer) = self.pty_writer.lock().as_mut() {
                    let _ = writer.write_all(response.as_bytes());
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

pub struct TerminalEngine {
    term: Arc<FairMutex<Term<TermEventProxy>>>,
    processor: Arc<Mutex<Processor>>,
    osc_scanner: Arc<Mutex<OscScanner>>,
    block_tracker: Arc<Mutex<Osc133BlockTracker>>,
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

/// Counts visible non-whitespace characters in a raw PTY chunk after skipping ANSI CSI/OSC/DCS
/// escape sequences and control characters.
fn count_visible_non_ws_bytes(chunk: &[u8]) -> usize {
    #[derive(Clone, Copy)]
    enum State {
        Ground,
        Esc,
        Csi,
        Osc,
        OscEsc,
        Dcs,
        DcsEsc,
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
                b'P' | b'_' | b'^' => state = State::Dcs,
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
            State::OscEsc => {
                state = if b == b'\\' { State::Ground } else { State::Osc };
            }
            State::Dcs => match b {
                0x1b => state = State::DcsEsc,
                _ => {}
            },
            State::DcsEsc => {
                state = if b == b'\\' { State::Ground } else { State::Dcs };
            }
        }
    }
    visible
}

/// Decides whether a PTY output chunk indicates real background/command execution rather than
/// echoed keystrokes, idle shell prompt updates, or interactive TUI status/cursor repaints.
fn should_report_output_activity(
    chunk: &[u8],
    mode: TermMode,
    saw_osc133: bool,
    has_running_block: bool,
    ms_since_input: u64,
) -> bool {
    // Ignore immediate echoes/redraws caused by user keyboard or mouse input.
    if ms_since_input < 450 {
        return false;
    }
    // If shell integration (OSC 133) is active and no command is currently running,
    // any bytes arriving are idle prompt redraws (e.g., clock tick or completions).
    if saw_osc133 && !has_running_block {
        return false;
    }
    let visible = count_visible_non_ws_bytes(chunk);
    if visible == 0 {
        return false;
    }
    // Interactive TUIs (OMP, Claude Code, Vim, Htop, Tmux) frequently repaint cursors,
    // status bars, and focus/mouse chrome while sitting idle at a prompt.
    let interactive_tui = mode.intersects(
        TermMode::ALT_SCREEN
            | TermMode::MOUSE_MODE
            | TermMode::FOCUS_IN_OUT
            | TermMode::KITTY_KEYBOARD_PROTOCOL,
    );
    if interactive_tui {
        // Only treat an interactive TUI as actively "running" on substantial streaming bursts
        // that aren't immediately following user input.
        return ms_since_input >= 650 && visible >= 128;
    }
    true
}

impl TerminalEngine {
    /// Creates an in-memory headless terminal (no PTY) for fast unit testing of VTE,
    /// selection, scrollback, and search behavior.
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
        let term = Arc::new(FairMutex::new(Term::new(config, &dims, proxy)));

        Self {
            term,
            processor: Arc::new(Mutex::new(Processor::new())),
            osc_scanner: Arc::new(Mutex::new(OscScanner::new())),
            block_tracker: Arc::new(Mutex::new(Osc133BlockTracker::new())),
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

    /// Spawns a live PTY child shell/command and starts a background reader thread
    /// that parses VTE/OSC output and invokes `wakeup_cb` (coalesced).
    pub fn spawn(
        spawn_cfg: TerminalSpawnConfig,
        wakeup_cb: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let cols = spawn_cfg.cols.max(2);
        let rows = spawn_cfg.rows.max(1);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to open PTY pair")?;

        let mut cmd = build_command(&spawn_cfg);
        let spawn_dir = if spawn_cfg.cwd.is_dir() {
            spawn_cfg.cwd.clone()
        } else {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
        };
        cmd.cwd(&spawn_dir);

        let child = pair
            .slave
            .spawn_command(cmd)
            .context("failed to spawn PTY child process")?;
        // Drop slave handle in parent so EOF is observed cleanly when child exits.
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

        let proxy = TermEventProxy {
            events: Arc::clone(&events),
            pty_writer: Arc::clone(&pty_writer),
            wakeup_cb: Arc::clone(&wakeup_cb),
            wakeup_pending: Arc::clone(&wakeup_pending),
            live_title: Arc::clone(&live_title),
        };

        let term_config = match spawn_cfg.runtime.clone() {
            Some(runtime) => runtime.into_term_config(),
            None => TermConfig {
                scrolling_history: spawn_cfg.scrollback_lines,
                osc52: Osc52::OnlyCopy,
                ..TermConfig::default()
            },
        };
        let dims = TermDimensions {
            cols: cols as usize,
            rows: rows as usize,
        };
        let term = Arc::new(FairMutex::new(Term::new(term_config, &dims, proxy)));
        let processor = Arc::new(Mutex::new(Processor::new()));
        let osc_scanner = Arc::new(Mutex::new(OscScanner::new()));
        let block_tracker = Arc::new(Mutex::new(Osc133BlockTracker::new()));
        let last_input_ms = Arc::new(AtomicU64::new(0));
        let child_arc: Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>> =
            Arc::new(Mutex::new(Some(child)));

        // Background PTY reader thread
        {
            let term = Arc::clone(&term);
            let processor = Arc::clone(&processor);
            let osc_scanner = Arc::clone(&osc_scanner);
            let block_tracker = Arc::clone(&block_tracker);
            let events = Arc::clone(&events);
            let live_cwd = Arc::clone(&live_cwd);
            let wakeup_cb = Arc::clone(&wakeup_cb);
            let wakeup_pending = Arc::clone(&wakeup_pending);
            let child_arc = Arc::clone(&child_arc);
            let exited = Arc::clone(&exited);
            let last_input_ms = Arc::clone(&last_input_ms);

            thread::Builder::new()
                .name("term-pty-reader".to_string())
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        match reader.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                let chunk = &buf[..n];
                                let osc_events = osc_scanner.lock().advance(chunk);
                                let (term_mode, saw_osc133, has_running_block, finished_in_chunk) = {
                                    let mut proc = processor.lock();
                                    let mut term_guard = term.lock();
                                    let mut tracker = block_tracker.lock();
                                    tracker.process_bytes(&mut proc, &mut term_guard, chunk);
                                    (
                                        *term_guard.mode(),
                                        tracker.saw_osc133,
                                        tracker.has_running_block(),
                                        tracker.finished_in_chunk,
                                    )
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
                                    if finished_in_chunk && !has_running_block {
                                        ev.push(TerminalNotification::CommandFinished);
                                    } else if should_report_output_activity(
                                        chunk,
                                        term_mode,
                                        saw_osc133,
                                        has_running_block,
                                        ms_since_input,
                                    ) {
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
                                            OscEvent::Bell => {
                                                // Standalone BEL is also surfaced by alacritty_terminal,
                                                // so we let Event::Bell emit it without double-counting.
                                            }
                                        }
                                    }
                                }
                                if !wakeup_pending.swap(true, Ordering::AcqRel) {
                                    (wakeup_cb)();
                                }
                            }
                            Err(err) => {
                                if err.kind() == std::io::ErrorKind::Interrupted {
                                    continue;
                                }
                                tracing::debug!("PTY reader ended: {}", err);
                                break;
                            }
                        }
                    }

                    let exit_code = child_arc
                        .lock()
                        .as_mut()
                        .and_then(|c| c.wait().ok())
                        .map(|status| status.exit_code() as i32);

                    exited.store(true, Ordering::Release);
                    events
                        .lock()
                        .push(TerminalNotification::Exited(exit_code));
                    wakeup_pending.store(false, Ordering::Release);
                    (wakeup_cb)();
                })
                .context("failed to spawn PTY reader thread")?;
        }

        Ok(Self {
            term,
            processor,
            osc_scanner,
            block_tracker,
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

    /// Directly feeds raw bytes into the VTE processor and OSC scanner (primarily for tests).
    pub fn advance_bytes(&self, bytes: &[u8]) {
        let osc_events = self.osc_scanner.lock().advance(bytes);
        {
            let mut proc = self.processor.lock();
            let mut term_guard = self.term.lock();
            let mut tracker = self.block_tracker.lock();
            tracker.process_bytes(&mut proc, &mut term_guard, bytes);
        }
        let mut ev = self.events.lock();
        for oe in osc_events {
            match oe {
                OscEvent::CwdChanged(path) => {
                    *self.live_cwd.lock() = path.clone();
                    ev.push(TerminalNotification::CwdChanged(path));
                }
                OscEvent::Notification { title, body } => {
                    ev.push(TerminalNotification::Notification { title, body });
                }
                OscEvent::Bell => {}
            }
        }
    }

    /// Writes user input bytes to the PTY child process.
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

    /// Resizes both the `alacritty_terminal::Term` grid and the kernel PTY (`TIOCSWINSZ`).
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

    pub fn set_focus(&self, focused: bool) {
        let send_seq = {
            let mut term = self.term.lock();
            term.is_focused = focused;
            term.mode().contains(TermMode::FOCUS_IN_OUT)
        };
        if send_seq {
            self.write_bytes(if focused { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    pub fn scroll_display(&self, delta_lines: i32) {
        if delta_lines == 0 {
            return;
        }
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Delta(delta_lines));
    }

    pub fn scroll_to_bottom(&self) {
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
    }

    pub fn scroll_to_line(&self, line: i32) {
        let mut term = self.term.lock();
        let rows = term.screen_lines() as i32;
        let history = term.grid().history_size() as i32;
        // Center `line` in viewport if possible.
        let desired_top = line - rows / 2;
        let target_offset = (-desired_top).clamp(0, history) as usize;
        let current = term.grid().display_offset();
        let delta = target_offset as i32 - current as i32;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
        }
    }

    pub fn clear_scrollback(&self) {
        let mut term = self.term.lock();
        term.grid_mut().clear_history();
        term.scroll_display(Scroll::Bottom);
    }

    pub fn start_selection(&self, ty: SelectionType, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::start_selection(&mut term, ty, point, side);
    }

    pub fn update_selection(&self, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::update_selection(&mut term, point, side);
    }

    pub fn extend_selection(&self, point: Point, side: Side) {
        let mut term = self.term.lock();
        selection::extend_selection(&mut term, point, side);
    }

    pub fn select_all(&self) {
        let mut term = self.term.lock();
        selection::select_all(&mut term);
    }

    pub fn clear_selection(&self) {
        let mut term = self.term.lock();
        selection::clear_selection(&mut term);
    }

    pub fn selection_text(&self) -> Option<String> {
        let term = self.term.lock();
        selection::extract_selection(&term)
    }

    pub fn selection_text_formatted(&self, trim_trailing_whitespace: bool) -> Option<String> {
        let text = self.selection_text()?;
        if !trim_trailing_whitespace {
            return Some(text);
        }
        let trimmed = text
            .split('\n')
            .map(|line| line.trim_end_matches([' ', '\t']))
            .collect::<Vec<_>>()
            .join("\n");
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    /// Live-updates scrollback history, default cursor style/blink, and semantic word delimiters
    /// on a running terminal without restarting the PTY child process.
    pub fn apply_options(&self, options: TerminalRuntimeOptions) {
        let cfg = options.into_term_config();
        {
            let mut term = self.term.lock();
            term.set_options(cfg);
        }
        self.notify_wakeup();
    }

    pub fn display_offset(&self) -> usize {
        self.term.lock().grid().display_offset()
    }

    pub fn history_size(&self) -> usize {
        self.term.lock().grid().history_size()
    }

    /// Lightweight query for the cursor's `(col, row)` in viewport coordinates, avoiding a full snapshot.
    pub fn cursor_viewport_pos(&self) -> (usize, usize) {
        let term = self.term.lock();
        let point = term.grid().cursor.point;
        let offset = term.grid().display_offset() as i32;
        let col = point.column.0.min(term.columns().saturating_sub(1));
        let row = (point.line.0 + offset).clamp(0, term.screen_lines().saturating_sub(1) as i32) as usize;
        (col, row)
    }

    /// Directly sets the scrollback `display_offset` (0 = bottom/live, `history_size` = top).
    pub fn set_display_offset(&self, target_offset: usize) {
        let mut term = self.term.lock();
        let history = term.grid().history_size();
        let clamped = target_offset.min(history);
        let current = term.grid().display_offset();
        let delta = clamped as i32 - current as i32;
        if delta != 0 {
            term.scroll_display(Scroll::Delta(delta));
        }
    }

    pub fn drain_events(&self) -> Vec<TerminalNotification> {
        self.wakeup_pending.store(false, Ordering::Release);
        let mut ev = self.events.lock();
        std::mem::take(&mut *ev)
    }

    /// Searches both scrollback history and visible screen for `query`.
    pub fn find_matches(&self, query: &str, case_sensitive: bool) -> Vec<SearchMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle = if case_sensitive {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        let needle_chars: Vec<char> = needle.chars().collect();
        if needle_chars.is_empty() {
            return Vec::new();
        }

        let term = self.term.lock();
        let grid = term.grid();
        let topmost = term.topmost_line().0;
        let bottommost = term.bottommost_line().0;
        let cols = term.columns();
        let mut matches = Vec::new();

        for line_idx in topmost..=bottommost {
            let row = &grid[Line(line_idx)];
            let mut chars: Vec<(usize, char)> = Vec::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let ch = if case_sensitive {
                    cell.c
                } else {
                    cell.c.to_lowercase().next().unwrap_or(cell.c)
                };
                chars.push((col, ch));
            }

            if chars.len() < needle_chars.len() {
                continue;
            }
            let mut i = 0;
            while i + needle_chars.len() <= chars.len() {
                let mut ok = true;
                for j in 0..needle_chars.len() {
                    if chars[i + j].1 != needle_chars[j] {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    let start_col = chars[i].0;
                    let end_col = chars[i + needle_chars.len() - 1].0;
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col,
                    });
                    i += needle_chars.len();
                } else {
                    i += 1;
                }
            }
        }

        matches
    }

    /// Searches both scrollback history and visible screen using a custom line matcher.
    ///
    /// For each non-empty trimmed line from `topmost_line` (oldest scrollback) through
    /// `bottommost_line` (bottom of viewport), calls `matcher(line_text)` which returns
    /// half-open UTF-8 byte ranges `(start_byte, end_byte)` in `line_text`. Each range is
    /// mapped back to grid columns (skipping `WIDE_CHAR_SPACER` cells) in the same `Line(i32)`
    /// coordinate space used by `scroll_to_line` and `snapshot`.
    pub fn search_with<F>(&self, mut matcher: F) -> Vec<SearchMatch>
    where
        F: FnMut(&str) -> Vec<(usize, usize)>,
    {
        let term = self.term.lock();
        let grid = term.grid();
        let topmost = term.topmost_line().0;
        let bottommost = term.bottommost_line().0;
        let cols = term.columns();
        let mut matches = Vec::new();
        let mut line_text = String::with_capacity(cols);
        let mut byte_to_col: Vec<(usize, usize)> = Vec::with_capacity(cols);

        for line_idx in topmost..=bottommost {
            let row = &grid[Line(line_idx)];
            line_text.clear();
            byte_to_col.clear();

            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                byte_to_col.push((line_text.len(), col));
                line_text.push(cell.c);
            }

            let trimmed = line_text.trim_end();
            if trimmed.is_empty() {
                continue;
            }

            for (start_byte, end_byte) in matcher(trimmed) {
                if start_byte >= end_byte {
                    continue;
                }
                let Some(start_pos) = byte_to_col
                    .binary_search_by_key(&start_byte, |&(b, _)| b)
                    .ok()
                    .or_else(|| byte_to_col.iter().position(|&(b, _)| b >= start_byte))
                else {
                    continue;
                };
                let end_pos = byte_to_col
                    .iter()
                    .rposition(|&(b, _)| b < end_byte)
                    .unwrap_or(start_pos);
                let start_col = byte_to_col[start_pos].1;
                let end_col = byte_to_col[end_pos].1.max(start_col);
                matches.push(SearchMatch {
                    line: line_idx,
                    start_col,
                    end_col,
                });
            }
        }

        matches
    }

    /// Captures a lock-free renderable snapshot of the currently visible viewport.
    pub fn snapshot(
        &self,
        search_matches: Option<(&[SearchMatch], usize)>,
    ) -> TerminalSnapshot {
        let term = self.term.lock();
        let content = term.renderable_content();
        let cols = term.columns();
        let rows = term.screen_lines();
        let display_offset = content.display_offset;
        let history_size = term.grid().history_size();
        let mode = content.mode;
        let selection_range = content.selection;
        let cursor = content.cursor;

        let cursor_viewport_row = cursor.point.line.0 + display_offset as i32;
        let cursor_visible = mode.contains(TermMode::SHOW_CURSOR)
            && cursor.shape != CursorShape::Hidden
            && cursor_viewport_row >= 0
            && (cursor_viewport_row as usize) < rows;

        let render_cursor = RenderCursor {
            col: cursor.point.column.0.min(cols.saturating_sub(1)),
            row: cursor_viewport_row.max(0) as usize,
            shape: cursor.shape,
            visible: cursor_visible,
            blinking: term.cursor_style().blinking,
        };

        let mut rows_data: Vec<RenderRow> = (0..rows)
            .map(|_| RenderRow {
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
            })
            .collect();

        for indexed in content.display_iter {
            let viewport_row = indexed.point.line.0 + display_offset as i32;
            if viewport_row < 0 || (viewport_row as usize) >= rows {
                continue;
            }
            let r = viewport_row as usize;
            let c = indexed.point.column.0;
            if c >= cols {
                continue;
            }
            let cell = indexed.cell;
            let selected = selection_range
                .as_ref()
                .is_some_and(|range| range.contains_cell(&indexed, cursor.point, cursor.shape));

            rows_data[r].cells[c] = RenderCell {
                c: cell.c,
                zerowidth: cell.zerowidth().map(|slice| slice.to_vec()),
                fg: cell.fg,
                bg: cell.bg,
                flags: cell.flags,
                selected,
                search_match: false,
                search_active: false,
            };
        }

        if let Some((matches, active_idx)) = search_matches {
            for (idx, m) in matches.iter().enumerate() {
                let viewport_row = m.line + display_offset as i32;
                if viewport_row < 0 || (viewport_row as usize) >= rows {
                    continue;
                }
                let r = viewport_row as usize;
                let is_active = idx == active_idx;
                let end_col = m.end_col.min(cols.saturating_sub(1));
                for cell in rows_data[r]
                    .cells
                    .iter_mut()
                    .take(end_col + 1)
                    .skip(m.start_col)
                {
                    cell.search_match = true;
                    if is_active {
                        cell.search_active = true;
                    }
                }
            }
        }

        let has_selection = selection_range.is_some();

        TerminalSnapshot {
            cols,
            rows,
            display_offset,
            history_size,
            mode,
            cursor: render_cursor,
            rows_data,
            has_selection,
        }
    }

    /// Returns the visible text on the current cursor row, trimmed of trailing spaces.
    pub fn cursor_line_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let cursor_line = grid.cursor.point.line;
        let cols = grid.columns();
        let mut out = String::with_capacity(cols);
        for col in 0..cols {
            let cell = &grid[cursor_line][Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(cell.c);
        }
        out.trim_end().to_string()
    }

    /// Returns the visible text on the current cursor row strictly up to the cursor column.
    /// Avoids false suffixes from plugins like `zsh-autosuggestions` rendered after the cursor.
    pub fn cursor_line_before_cursor(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let cursor_line = grid.cursor.point.line;
        let end_col = grid.cursor.point.column.0.min(grid.columns());
        let mut out = String::with_capacity(end_col);
        for col in 0..end_col {
            let cell = &grid[cursor_line][Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(cell.c);
        }
        out.trim_end().to_string()
    }

    /// Returns the visible text on `viewport_row` (`0` = top visible row), skipping wide-char
    /// spacers, or `None` if `viewport_row` is outside the viewport.
    pub fn viewport_line_text(&self, viewport_row: usize) -> Option<String> {
        self.viewport_line_and_char_col(viewport_row, 0)
            .map(|(text, _)| text)
    }

    /// Returns `(visible_line_text, char_col)` for `viewport_row` and terminal grid cell column
    /// `grid_col`, accurately accounting for 2-column wide characters (`WIDE_CHAR_SPACER`) so
    /// character-indexed link detection stays aligned after emoji or CJK glyphs.
    pub fn viewport_line_and_char_col(
        &self,
        viewport_row: usize,
        grid_col: usize,
    ) -> Option<(String, usize)> {
        let term = self.term.lock();
        if viewport_row >= term.screen_lines() {
            return None;
        }
        let line_idx = viewport_row as i32 - term.grid().display_offset() as i32;
        if line_idx < term.topmost_line().0 || line_idx > term.bottommost_line().0 {
            return None;
        }
        let grid = term.grid();
        let row = &grid[Line(line_idx)];
        let cols = grid.columns();
        let mut out = String::with_capacity(cols);
        let mut mapped_char_col: Option<usize> = None;
        let mut char_idx: usize = 0;

        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                // Clicking the trailing half of a wide glyph maps to that glyph's char index.
                if col == grid_col {
                    mapped_char_col = Some(char_idx.saturating_sub(1));
                }
                continue;
            }
            if col == grid_col {
                mapped_char_col = Some(char_idx);
            }
            out.push(cell.c);
            char_idx += 1;
        }
        let final_col = mapped_char_col.unwrap_or(char_idx);
        Some((out.trim_end().to_string(), final_col))
    }

    pub fn kill(&self) {
        // Close writer first to signal EOF/SIGHUP cleanly, then kill child if still alive.
        *self.pty_writer.lock() = None;
        if let Some(child) = self.child.lock().as_mut() {
            let _ = child.kill();
        }
        *self.pty_master.lock() = None;
    }

    /// Returns up to `limit` most recent OSC 133 structured command blocks (in chronological order),
    /// including captured output, exit code, and execution duration.
    pub fn recent_command_blocks(&self, limit: usize) -> Vec<TerminalBlockSnapshot> {
        let term = self.term.lock();
        let tracker = self.block_tracker.lock();
        tracker.snapshots(&term, limit)
    }

    /// Returns the total tracked command block count and a lightweight summary of the latest
    /// block without locking the terminal grid or cloning command outputs.
    pub fn command_blocks_summary(&self) -> (usize, Option<TerminalBlockSummary>) {
        let tracker = self.block_tracker.lock();
        tracker.summary()
    }

    /// Returns up to `limit` most recent tracked command strings (in chronological order)
    /// without locking the terminal grid or cloning command outputs.
    pub fn recent_command_strings(&self, limit: usize) -> Vec<String> {
        let tracker = self.block_tracker.lock();
        tracker.recent_commands(limit)
    }

    /// Forces a wakeup notification (useful after local UI mutations like selection or scroll).
    pub fn notify_wakeup(&self) {
        if !self.wakeup_pending.swap(true, Ordering::AcqRel) {
            (self.wakeup_cb)();
        }
    }
}

impl Drop for TerminalEngine {
    fn drop(&mut self) {
        self.kill();
    }
}

fn build_command(cfg: &TerminalSpawnConfig) -> CommandBuilder {
    let mut cmd = if let Some(command) = &cfg.command {
        let mut iter = command.iter();
        let prog = iter.next().cloned().unwrap_or_else(default_shell);
        let mut cb = CommandBuilder::new(prog);
        for arg in iter {
            cb.arg(arg);
        }
        cb
    } else {
        let shell = cfg.shell.clone().unwrap_or_else(default_shell);
        let mut cb = CommandBuilder::new(&shell);
        // Spawn as login shell on macOS/Unix so user's PATH and prompt config load cleanly.
        if shell.ends_with("zsh") || shell.ends_with("bash") || shell.ends_with("fish") {
            cb.arg("-l");
        }
        cb
    };

    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "term-emu");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("TERM_EMU_AGENT_RUNTIME", "pi");
    cmd.env("TERM_EMU_NATIVE_PROMPT", "1");

    // Inject lightweight, non-invasive shell integration for interactive shells so the
    // shell emits OSC 7 / OSC 133 markers and switches to a crisp native prompt glyph
    // (instead of macOS's verbose `user@host dir %`) when Native Prompt is enabled.
    if cfg.command.is_none() {
        let shell = cfg.shell.clone().unwrap_or_else(default_shell);
        if let Ok(exe) = std::env::current_exe() {
            cmd.env("TERM_EMU_BIN", exe);
        }
        if let Some(cfg_path) = native_prompt_config_path() {
            cmd.env("TERM_EMU_PROMPT_CONFIG", cfg_path);
        }
        if let Some(env_path) = native_prompt_env_path() {
            cmd.env("TERM_EMU_PROMPT_ENV_FILE", env_path);
        }
        if shell.ends_with("zsh")
            && let Ok(shim_dir) = ensure_zsh_integration_dir()
        {
            if let Ok(orig_zdotdir) = std::env::var("ZDOTDIR")
                && !orig_zdotdir.is_empty()
                && Path::new(&orig_zdotdir) != shim_dir.as_path()
            {
                cmd.env("TERM_EMU_ORIG_ZDOTDIR", orig_zdotdir);
            }
            cmd.env("ZDOTDIR", shim_dir);
        } else if shell.ends_with("bash") {
            cmd.env("PS1", "\\[\\e[35m\\]❯\\[\\e[0m\\] ");
        }
    }
    if std::env::var_os("PI_CODING_AGENT_DIR").is_none()
        && let Some(home) = dirs::home_dir()
    {
        let pi_agent_dir = home.join(".pi").join("agent");
        if pi_agent_dir.is_dir() {
            cmd.env("PI_CODING_AGENT_DIR", pi_agent_dir);
        }
    }
    if std::env::var("LANG").is_err() {
        cmd.env("LANG", "en_US.UTF-8");
    }
    cmd
}

fn default_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".to_string())
}

/// Path to the live shell-readable native prompt environment file synced from `AppSettings::prompt`.
pub fn native_prompt_env_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("term-emu").join("native-prompt.env"))
}

/// Formats shell-safe environment variables controlling the zsh/bash native prompt integration.
pub fn format_native_prompt_env(prompt: &TerminalPromptSettings) -> String {
    format_native_prompt_env_with_home(prompt, dirs::home_dir().as_deref())
}

fn format_native_prompt_env_with_home(
    prompt: &TerminalPromptSettings,
    home_dir: Option<&Path>,
) -> String {
    let active = should_use_native_prompt(prompt, home_dir);
    let glyph = sanitize_prompt_glyph(&prompt.custom_prompt_glyph);
    format!(
        "TERM_EMU_NATIVE_PROMPT={}\nTERM_EMU_PROMPT_GLYPH='{}'\nTERM_EMU_PROMPT_BLANK_LINE={}\n",
        if active { 1 } else { 0 },
        glyph,
        if prompt.blank_line { 1 } else { 0 },
    )
}

/// Atomically writes `native-prompt.env` so open shells pick up Native Prompt changes immediately.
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

/// Filters `output` lines case-insensitively while preserving original casing and line order.
/// Returns the full `output` unchanged when `query` is empty or whitespace-only.
pub fn filter_block_output(output: &str, query: &str) -> String {
    if query.trim().is_empty() {
        return output.to_string();
    }
    let needle = query.to_lowercase();
    output
        .lines()
        .filter(|line| line.to_lowercase().contains(&needle))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Formats a command block cleanly as `$ <command>\n<output>` for "Copy Block".
pub fn format_block_for_copy(block: &TerminalBlockSnapshot) -> String {
    let cmd = block.command.trim();
    let out = block.output.trim_end_matches('\n');
    match (cmd.is_empty(), out.is_empty()) {
        (false, false) => format!("$ {cmd}\n{out}"),
        (false, true) => format!("$ {cmd}"),
        (true, false) => out.to_string(),
        (true, true) => String::new(),
    }
}

/// Formats a command block duration in milliseconds into compact human-readable form
/// (`12ms`, `1.4s`, `2m 15s`, `1h 5m`).
pub fn format_block_duration(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        return format!("{duration_ms}ms");
    }
    if duration_ms < 59_950 {
        return format!("{:.1}s", duration_ms as f64 / 1000.0);
    }
    let total_secs = if duration_ms < 60_000 {
        60
    } else {
        duration_ms / 1000
    };
    if total_secs < 3_600 {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        return format!("{mins}m {secs}s");
    }
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if secs == 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{hours}h {mins}m {secs}s")
    }
}

const COMMON_DEV_COMMANDS: &[(&str, &str)] = &[
    ("git", "Version control"),
    ("cargo", "Rust package manager"),
    ("npm", "Node package manager"),
    ("pnpm", "Fast Node package manager"),
    ("omp", "Coding agent CLI"),
    ("gh", "GitHub CLI"),
    ("sqlite3", "SQLite database CLI"),
    ("curl", "HTTP transfer tool"),
    ("docker", "Container CLI"),
    ("rg", "Ripgrep search"),
    ("make", "Build automation"),
    ("just", "Command runner"),
    ("tmux", "Terminal multiplexer"),
];

/// Suggests IDE-style terminal composer completions combining recent command history,
/// bounded filesystem path completions inside `cwd`, and common developer commands.
pub fn suggest_terminal_completions(
    input: &str,
    cwd: &Path,
    history: &[String],
    max_results: usize,
) -> Vec<TerminalCompletion> {
    if max_results == 0 {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let trimmed_start = input.trim_start();

    if trimmed_start.is_empty() {
        let max_history = if history.is_empty() {
            0
        } else {
            (max_results / 2).max(1).min(max_results)
        };
        let mut hist_added = 0usize;
        for entry in history.iter().rev() {
            if hist_added >= max_history || results.len() >= max_results {
                break;
            }
            let cmd = entry.trim();
            if cmd.is_empty() {
                continue;
            }
            if seen.insert(cmd.to_string()) {
                results.push(TerminalCompletion {
                    label: cmd.to_string(),
                    insert_text: cmd.to_string(),
                    kind: TerminalCompletionKind::History,
                    detail: "History".to_string(),
                });
                hist_added += 1;
            }
        }
        for &(cmd, detail) in COMMON_DEV_COMMANDS {
            if results.len() >= max_results {
                break;
            }
            if seen.insert(cmd.to_string()) {
                results.push(TerminalCompletion {
                    label: cmd.to_string(),
                    insert_text: cmd.to_string(),
                    kind: TerminalCompletionKind::Builtin,
                    detail: detail.to_string(),
                });
            }
        }
        return results;
    }

    let query_lower = trimmed_start.to_lowercase();
    let has_whitespace = trimmed_start.chars().any(char::is_whitespace);

    let mut history_prefix = Vec::new();
    let mut history_fuzzy = Vec::new();
    let mut seen_hist: HashSet<String> = HashSet::new();
    for entry in history.iter().rev() {
        let cmd = entry.trim();
        if cmd.is_empty() || cmd == input.trim() {
            continue;
        }
        if !seen_hist.insert(cmd.to_string()) {
            continue;
        }
        let cmd_lower = cmd.to_lowercase();
        if cmd_lower.starts_with(&query_lower) {
            history_prefix.push(TerminalCompletion {
                label: cmd.to_string(),
                insert_text: cmd.to_string(),
                kind: TerminalCompletionKind::History,
                detail: "History".to_string(),
            });
        } else if cmd_lower.contains(&query_lower) || is_subsequence(&query_lower, &cmd_lower) {
            history_fuzzy.push(TerminalCompletion {
                label: cmd.to_string(),
                insert_text: cmd.to_string(),
                kind: TerminalCompletionKind::History,
                detail: "History".to_string(),
            });
        }
    }

    let mut builtin_matches = Vec::new();
    if !has_whitespace {
        for &(cmd, detail) in COMMON_DEV_COMMANDS {
            if cmd.starts_with(&query_lower) {
                builtin_matches.push(TerminalCompletion {
                    label: cmd.to_string(),
                    insert_text: cmd.to_string(),
                    kind: TerminalCompletionKind::Builtin,
                    detail: detail.to_string(),
                });
            }
        }
    }

    let path_matches = complete_last_token_paths(input, cwd);

    let push_batch = |batch: Vec<TerminalCompletion>,
                      results: &mut Vec<TerminalCompletion>,
                      seen: &mut HashSet<String>| {
        for item in batch {
            if results.len() >= max_results {
                break;
            }
            if seen.insert(item.insert_text.clone()) {
                results.push(item);
            }
        }
    };

    if has_whitespace {
        push_batch(path_matches, &mut results, &mut seen);
        push_batch(history_prefix, &mut results, &mut seen);
        push_batch(history_fuzzy, &mut results, &mut seen);
    } else {
        push_batch(history_prefix, &mut results, &mut seen);
        push_batch(builtin_matches, &mut results, &mut seen);
        push_batch(path_matches, &mut results, &mut seen);
        push_batch(history_fuzzy, &mut results, &mut seen);
    }

    results
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut needle_chars = needle.chars();
    let Some(mut target) = needle_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            match needle_chars.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

fn complete_last_token_paths(input: &str, cwd: &Path) -> Vec<TerminalCompletion> {
    let (prefix_before_token, token) = match input.rfind(char::is_whitespace) {
        Some(ws_idx) => {
            let ws_len = input[ws_idx..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            let split = ws_idx + ws_len;
            (&input[..split], &input[split..])
        }
        None => ("", input),
    };

    let (dir_prefix, name_prefix) = match token.rfind('/') {
        Some(slash_idx) => (&token[..=slash_idx], &token[slash_idx + 1..]),
        None => ("", token),
    };

    let search_dir = if dir_prefix.is_empty() {
        cwd.to_path_buf()
    } else if dir_prefix.starts_with('/') {
        PathBuf::from(dir_prefix)
    } else if let Some(rest) = dir_prefix.strip_prefix("~/") {
        let Some(home) = dirs::home_dir() else {
            return Vec::new();
        };
        home.join(rest)
    } else {
        cwd.join(dir_prefix)
    };

    let Ok(read_dir) = std::fs::read_dir(&search_dir) else {
        return Vec::new();
    };

    let show_hidden = name_prefix.starts_with('.');
    let name_prefix_lower = name_prefix.to_lowercase();
    let mut entries: Vec<(bool, String, TerminalCompletion)> = Vec::new();

    for entry in read_dir.take(MAX_COMPLETION_DIR_SCAN).flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if !show_hidden && name_str.starts_with('.') {
            continue;
        }
        if !name_prefix_lower.is_empty() && !name_str.to_lowercase().starts_with(&name_prefix_lower)
        {
            continue;
        }
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        let slash = if is_dir { "/" } else { "" };
        let completed_token = format!("{dir_prefix}{name_str}{slash}");
        let insert_text = format!("{prefix_before_token}{completed_token}");
        entries.push((
            !is_dir,
            completed_token.to_lowercase(),
            TerminalCompletion {
                label: completed_token,
                insert_text,
                kind: TerminalCompletionKind::Path,
                detail: if is_dir {
                    "Directory".to_string()
                } else {
                    "File".to_string()
                },
            },
        ));
        if entries.len() >= MAX_COMPLETION_DIR_ENTRIES {
            break;
        }
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    entries.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_with_scans_scrollback_history_and_visible_viewport() {
        let engine = TerminalEngine::new_headless(80, 4, 100);
        // Write 8 lines into a 4-row terminal so the earliest lines scroll into negative history.
        let payload = [
            "LINE_00: old_target alpha",
            "LINE_01: filler",
            "LINE_02: 🚀 old_target beta",
            "LINE_03: filler",
            "LINE_04: filler",
            "LINE_05: visible_target gamma",
            "LINE_06: filler",
            "LINE_07: visible_target delta",
        ]
        .join("\r\n");
        engine.advance_bytes(payload.as_bytes());
        assert!(engine.history_size() >= 4);

        let matches = engine.search_with(|line| {
            let mut hits = Vec::new();
            let mut offset = 0;
            while let Some(rel) = line[offset..].find("target") {
                let start = offset + rel;
                let end = start + "target".len();
                hits.push((start, end));
                offset = end;
            }
            hits
        });

        assert_eq!(matches.len(), 4);
        // First two matches live in scrollback history above viewport (line < 0).
        assert!(matches[0].line < 0);
        assert!(matches[1].line < 0);
        assert_eq!(matches[0].start_col, 13);
        assert_eq!(matches[0].end_col, 18);
        // Line 2 has a 2-column emoji '🚀' before "old_target" -> shifted by +1 grid column.
        assert_eq!(matches[1].start_col, 16);
        assert_eq!(matches[1].end_col, 21);
        // Last two matches live in the visible viewport (line >= 0).
        assert!(matches[2].line >= 0);
        assert!(matches[3].line >= 0);
        assert_eq!(matches[2].start_col, 17);
        assert_eq!(matches[2].end_col, 22);
    }

    #[test]
    fn is_alt_screen_tracks_primary_and_alternate_buffers() {
        let engine = TerminalEngine::new_headless(80, 24, 100);
        assert!(!engine.is_alt_screen());
        engine.advance_bytes(b"\x1b[?1049h");
        assert!(engine.is_alt_screen());
        engine.advance_bytes(b"\x1b[?1049l");
        assert!(!engine.is_alt_screen());
    }

    #[test]
    fn format_native_prompt_env_sanitizes_glyph_and_respects_p10k_and_enabled() {
        use crate::persistence::PromptPreset;

        let dir = tempfile::tempdir().unwrap();
        let mut p = TerminalPromptSettings::default();
        let default_env = format_native_prompt_env_with_home(&p, Some(dir.path()));
        assert!(default_env.contains("TERM_EMU_NATIVE_PROMPT=1"));
        assert!(default_env.contains("TERM_EMU_PROMPT_GLYPH='❯'"));
        assert!(default_env.contains("TERM_EMU_PROMPT_BLANK_LINE=1"));

        p.custom_prompt_glyph = "»'\\`\n".to_string();
        p.blank_line = false;
        let custom_env = format_native_prompt_env_with_home(&p, Some(dir.path()));
        assert!(custom_env.contains("TERM_EMU_PROMPT_GLYPH='»'"));
        assert!(custom_env.contains("TERM_EMU_PROMPT_BLANK_LINE=0"));

        // P10kConfig WITHOUT ~/.p10k.zsh still activates native prompt
        p.preset = PromptPreset::P10kConfig;
        assert!(
            format_native_prompt_env_with_home(&p, Some(dir.path()))
                .contains("TERM_EMU_NATIVE_PROMPT=1")
        );

        // P10kConfig WITH ~/.p10k.zsh defers to user's p10k prompt
        std::fs::write(dir.path().join(".p10k.zsh"), "# p10k\n").unwrap();
        assert!(
            format_native_prompt_env_with_home(&p, Some(dir.path()))
                .contains("TERM_EMU_NATIVE_PROMPT=0")
        );

        p.preset = PromptPreset::Tern;
        p.enabled = false;
        assert!(
            format_native_prompt_env_with_home(&p, Some(dir.path()))
                .contains("TERM_EMU_NATIVE_PROMPT=0")
        );
    }

    #[test]
    fn osc133_tracks_recent_command_blocks_output_exit_code_and_duration() {
        let engine = TerminalEngine::new_headless(80, 6, 100);
        // First command: succeeds with multi-line output
        engine.advance_bytes(
            b"\x1b]133;A\x07$ \x1b]133;B\x07echo hello\r\n\x1b]133;C\x07hello\r\nworld\r\n\x1b]133;D;0\x07",
        );
        // Second command split across chunk boundaries and failing with exit code 2
        engine.advance_bytes(b"\x1b]133;A\x07$ \x1b]133;B\x07cargo test\r\n\x1b]133;");
        engine.advance_bytes(b"C\x07FAIL: test_one\r\n\x1b]133;");
        engine.advance_bytes(b"D;2\x07");

        let blocks = engine.recent_command_blocks(10);
        assert_eq!(blocks.len(), 2);

        assert_eq!(blocks[0].id, 1);
        assert_eq!(blocks[0].command, "echo hello");
        assert_eq!(blocks[0].output, "hello\nworld");
        assert_eq!(blocks[0].exit_code, Some(0));
        assert!(!blocks[0].is_running);
        assert!(blocks[0].duration_ms.is_some());

        assert_eq!(blocks[1].id, 2);
        assert_eq!(blocks[1].command, "cargo test");
        assert_eq!(blocks[1].output, "FAIL: test_one");
        assert_eq!(blocks[1].exit_code, Some(2));
        assert!(!blocks[1].is_running);

        // Limit returns the most recent N blocks in chronological order
        let latest = engine.recent_command_blocks(1);
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].id, 2);

        // Running command exposes streaming output before 133;D arrives
        engine.advance_bytes(b"\x1b]133;A\x07$ \x1b]133;B\x07tail -f log\r\n\x1b]133;C\x07line 1\r\n");
        let with_running = engine.recent_command_blocks(10);
        assert_eq!(with_running.len(), 3);
        assert!(with_running[2].is_running);
        assert_eq!(with_running[2].command, "tail -f log");
        assert_eq!(with_running[2].output, "line 1");
        assert_eq!(with_running[2].exit_code, None);
    }

    #[test]
    fn block_output_filter_copy_and_duration_formatting() {
        let output = "INFO starting build\nERROR failed at line 12\nwarning: unused\nerror: aborting";
        assert_eq!(filter_block_output(output, ""), output);
        assert_eq!(filter_block_output(output, "   "), output);
        assert_eq!(
            filter_block_output(output, "ERROR"),
            "ERROR failed at line 12\nerror: aborting"
        );

        let block = TerminalBlockSnapshot {
            id: 1,
            command: "cargo check".to_string(),
            output: "Finished dev".to_string(),
            exit_code: Some(0),
            duration_ms: Some(1400),
            is_running: false,
            started_at_ms: 1000,
        };
        assert_eq!(format_block_for_copy(&block), "$ cargo check\nFinished dev");

        let empty_out_block = TerminalBlockSnapshot {
            output: String::new(),
            ..block.clone()
        };
        assert_eq!(format_block_for_copy(&empty_out_block), "$ cargo check");

        assert_eq!(format_block_duration(12), "12ms");
        assert_eq!(format_block_duration(1_400), "1.4s");
        assert_eq!(format_block_duration(135_000), "2m 15s");
        assert_eq!(format_block_duration(3_660_000), "1h 1m");
    }

    #[test]
    fn suggest_terminal_completions_handles_history_paths_and_builtins() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("src")).expect("mkdir src");
        std::fs::write(dir.path().join("src").join("main.rs"), "fn main() {}\n")
            .expect("write main.rs");
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\n").expect("write Cargo.toml");

        let history = vec![
            "git status".to_string(),
            "cargo test --workspace".to_string(),
            "git diff --stat".to_string(),
        ];

        // Empty input yields recent history + common dev builtins
        let empty = suggest_terminal_completions("", dir.path(), &history, 12);
        assert!(empty.iter().any(|c| c.kind == TerminalCompletionKind::History && c.label == "git diff --stat"));
        assert!(empty.iter().any(|c| c.kind == TerminalCompletionKind::Builtin && c.label == "git"));
        assert!(empty.iter().any(|c| c.kind == TerminalCompletionKind::Builtin && c.label == "cargo"));
        assert!(empty.iter().any(|c| c.kind == TerminalCompletionKind::Builtin && c.label == "omp"));

        // Prefix match combines history and builtins
        let car = suggest_terminal_completions("car", dir.path(), &history, 8);
        assert!(car.iter().any(|c| c.kind == TerminalCompletionKind::History && c.insert_text == "cargo test --workspace"));
        assert!(car.iter().any(|c| c.kind == TerminalCompletionKind::Builtin && c.insert_text == "cargo"));

        // Fuzzy subsequence match finds history
        let fuzzy = suggest_terminal_completions("gts", dir.path(), &history, 8);
        assert!(fuzzy.iter().any(|c| c.kind == TerminalCompletionKind::History && c.label == "git status"));

        // Path completion for last whitespace token inside cwd
        let path_sub = suggest_terminal_completions("cat src/m", dir.path(), &history, 8);
        assert!(path_sub.iter().any(|c| {
            c.kind == TerminalCompletionKind::Path
                && c.label == "src/main.rs"
                && c.insert_text == "cat src/main.rs"
        }));

        // Trailing space lists directory entries with directories sorted first
        let dir_list = suggest_terminal_completions("ls ", dir.path(), &history, 8);
        assert!(dir_list.iter().any(|c| c.kind == TerminalCompletionKind::Path && c.label == "src/"));
        assert!(dir_list.iter().any(|c| c.kind == TerminalCompletionKind::Path && c.label == "Cargo.toml"));

        // Missing cwd never panics
        let missing = dir.path().join("does-not-exist");
        let safe = suggest_terminal_completions("doc", &missing, &history, 5);
        assert!(safe.iter().any(|c| c.kind == TerminalCompletionKind::Builtin && c.label == "docker"));
    }

    #[test]
    fn command_blocks_summary_recent_strings_alt_screen_guard_and_osc_escape() {
        let engine = TerminalEngine::new_headless(80, 6, 100);
        assert_eq!(engine.command_blocks_summary(), (0, None));
        assert!(engine.recent_command_strings(10).is_empty());

        // Unterminated OSC followed by ESC ESC ]133;A recovers cleanly via OscEscape -> Escape
        engine.advance_bytes(
            b"\x1b]999;unterminated\x1b\x1b]133;A\x07$ \x1b]133;B\x07vim notes.md\r\n\x1b]133;C\x07",
        );
        // Enter alt-screen and draw TUI noise while the command is still running
        engine.advance_bytes(b"\x1b[?1049hTUI ALT SCREEN GARBAGE");
        assert!(engine.is_alt_screen());

        let (count, summary) = engine.command_blocks_summary();
        assert_eq!(count, 1);
        assert_eq!(
            summary,
            Some(TerminalBlockSummary {
                is_running: true,
                exit_code: None,
                duration_ms: None,
            })
        );
        assert_eq!(engine.recent_command_strings(5), vec!["vim notes.md".to_string()]);

        // Snapshots during alt-screen must NOT capture alt-screen buffer text into block output
        let snap = engine.recent_command_blocks(5);
        assert_eq!(snap.len(), 1);
        assert!(
            !snap[0].output.contains("TUI ALT SCREEN GARBAGE"),
            "alt-screen text leaked into block output: {:?}",
            snap[0].output
        );

        // Exit alt-screen and finish command cleanly
        engine.advance_bytes(b"\x1b[?1049l\x1b]133;D;0\x07");
        let (count_after, summary_after) = engine.command_blocks_summary();
        assert_eq!(count_after, 1);
        let summary_after = summary_after.expect("summary present");
        assert!(!summary_after.is_running);
        assert_eq!(summary_after.exit_code, Some(0));
        assert!(summary_after.duration_ms.is_some());
    }

    #[test]
    fn path_completion_scans_past_non_matching_and_hidden_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        for i in 0..80 {
            std::fs::write(dir.path().join(format!(".hidden_{i:03}")), b"").expect("hidden");
            std::fs::write(dir.path().join(format!("other_{i:03}.txt")), b"").expect("other");
        }
        std::fs::write(dir.path().join("ztarget_file.rs"), b"").expect("target");

        let hits = suggest_terminal_completions("cat ztar", dir.path(), &[], 8);
        assert!(
            hits.iter().any(|c| {
                c.kind == TerminalCompletionKind::Path
                    && c.label == "ztarget_file.rs"
                    && c.insert_text == "cat ztarget_file.rs"
            }),
            "expected ztarget_file.rs to be found beyond 64 non-matching entries, got: {hits:?}"
        );
    }
}
