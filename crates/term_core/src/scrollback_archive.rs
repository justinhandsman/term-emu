//! Compressed paged scrollback archive with bounded LRU decoded-page cache
//! and zero-eviction cancellable search.
//!
//! Archived scrollback rows are accumulated into fixed [`PAGE_LINES`]-row pages,
//! compactly binary-encoded (plain UTF-8 fast path + style-run RLE + lossless
//! ANSI/truecolor/flags/zerowidth metadata), and compressed via `flate2`
//! (`DeflateEncoder` with [`flate2::Compression::fast`]).
//!
//! Random reads/scrolling keep at most [`OPEN_PAGES`] decoded pages in RAM via an
//! LRU cache, while [`ScrollbackArchive::search_cancellable`] scans one compressed
//! page at a time without polluting or evicting the LRU cache.

use crate::terminal::{SearchMatch, SearchOptions};
use alacritty_terminal::grid::Row;
use alacritty_terminal::index::Column;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use regex::RegexBuilder;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Number of terminal lines stored per compressed page.
pub const PAGE_LINES: usize = 128;
/// Maximum number of decoded pages retained in the read LRU cache.
pub const OPEN_PAGES: usize = 16;
/// Default upper bound on archived scrollback lines before oldest cold pages evict.
pub const DEFAULT_MAX_ARCHIVED_LINES: usize = 200_000;
/// Estimated in-memory footprint per uncompressed terminal cell (matches `alacritty_terminal::Cell`).
const RAW_BYTES_PER_CELL: usize = 24;
/// Maximum search matches returned by a single search pass.
const DEFAULT_MAX_SEARCH_MATCHES: usize = 2000;

/// Single archived terminal cell preserving character, combining marks, colors, and flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedCell {
    pub c: char,
    pub zerowidth: Option<Vec<char>>,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
}

impl Default for ArchivedCell {
    #[inline]
    fn default() -> Self {
        Self {
            c: ' ',
            zerowidth: None,
            fg: Color::Named(NamedColor::Foreground),
            bg: Color::Named(NamedColor::Background),
            flags: Flags::empty(),
        }
    }
}

impl ArchivedCell {
    #[inline]
    pub fn is_default_blank(&self) -> bool {
        self.c == ' '
            && self.fg == Color::Named(NamedColor::Foreground)
            && self.bg == Color::Named(NamedColor::Background)
            && self.flags.is_empty()
            && self.zerowidth.as_ref().is_none_or(Vec::is_empty)
    }

    #[inline]
    pub fn is_plain_style(&self) -> bool {
        self.fg == Color::Named(NamedColor::Foreground)
            && self.bg == Color::Named(NamedColor::Background)
            && self.flags.is_empty()
            && self.zerowidth.as_ref().is_none_or(Vec::is_empty)
    }
}

/// Archived representation of one terminal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedRow {
    pub cols: usize,
    pub cells: Vec<ArchivedCell>,
    pub wrapped: bool,
}

impl ArchivedRow {
    /// Captures a row from an `alacritty_terminal` grid.
    pub fn from_alacritty_row(row: &Row<Cell>, cols: usize) -> Self {
        let mut cells = Vec::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            let zerowidth = cell
                .zerowidth()
                .filter(|zw| !zw.is_empty())
                .map(|zw| zw.to_vec());
            cells.push(ArchivedCell {
                c: cell.c,
                zerowidth,
                fg: cell.fg,
                bg: cell.bg,
                flags: cell.flags,
            });
        }
        let wrapped = cols > 0 && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        Self {
            cols,
            cells,
            wrapped,
        }
    }

    /// Creates a plain-styled row of width `cols` padded with trailing spaces.
    pub fn from_plain_str(text: &str, cols: usize) -> Self {
        let mut cells = Vec::with_capacity(cols);
        for ch in text.chars().take(cols) {
            cells.push(ArchivedCell {
                c: ch,
                ..ArchivedCell::default()
            });
        }
        while cells.len() < cols {
            cells.push(ArchivedCell::default());
        }
        Self {
            cols: cols.max(cells.len()),
            cells,
            wrapped: false,
        }
    }

    /// Extracts visible characters (skipping `WIDE_CHAR_SPACER` cells) without trailing spaces.
    pub fn plain_text(&self) -> String {
        let mut out = String::with_capacity(self.cells.len());
        for cell in &self.cells {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(cell.c);
        }
        while out.ends_with(' ') {
            out.pop();
        }
        out
    }

    fn raw_estimate_bytes(&self) -> usize {
        let base = self.cols.max(self.cells.len()) * RAW_BYTES_PER_CELL;
        let extra: usize = self
            .cells
            .iter()
            .filter_map(|c| c.zerowidth.as_ref())
            .map(|zw| zw.len() * std::mem::size_of::<char>())
            .sum();
        base + extra
    }
}

struct ColdPage {
    page_id: u64,
    start_offset: u64,
    line_count: usize,
    raw_estimate_bytes: usize,
    uncompressed_bytes: usize,
    compressed: Vec<u8>,
}

struct OpenPage {
    page_id: u64,
    rows: Vec<ArchivedRow>,
}

/// Compressed, paged, bounded scrollback archive.
pub struct ScrollbackArchive {
    cold_pages: VecDeque<ColdPage>,
    hot_page: Vec<ArchivedRow>,
    hot_raw_estimate_bytes: usize,
    open_cache: VecDeque<OpenPage>,
    max_archived_lines: usize,
    max_open_pages: usize,
    total_cold_lines: usize,
    total_compressed_bytes: usize,
    total_cold_raw_estimate_bytes: usize,
    next_page_id: u64,
    next_line_offset: u64,
    evicted_lines: u64,
}

impl Default for ScrollbackArchive {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollbackArchive {
    /// Creates an archive bounded to [`DEFAULT_MAX_ARCHIVED_LINES`] lines and [`OPEN_PAGES`]
    /// decoded cache slots.
    pub fn new() -> Self {
        Self::with_max_lines(DEFAULT_MAX_ARCHIVED_LINES)
    }

    /// Creates an archive with a custom `max_archived_lines` capacity.
    pub fn with_max_lines(max_archived_lines: usize) -> Self {
        Self {
            cold_pages: VecDeque::new(),
            hot_page: Vec::with_capacity(PAGE_LINES),
            hot_raw_estimate_bytes: 0,
            open_cache: VecDeque::with_capacity(OPEN_PAGES),
            max_archived_lines,
            max_open_pages: OPEN_PAGES,
            total_cold_lines: 0,
            total_compressed_bytes: 0,
            total_cold_raw_estimate_bytes: 0,
            next_page_id: 1,
            next_line_offset: 0,
            evicted_lines: 0,
        }
    }

    /// Appends a single row to the hot tail page, compressing into a cold page every
    /// [`PAGE_LINES`] lines and evicting oldest cold pages when over capacity.
    pub fn push_row(&mut self, row: ArchivedRow) {
        if self.max_archived_lines == 0 {
            return;
        }
        self.hot_raw_estimate_bytes += row.raw_estimate_bytes();
        self.hot_page.push(row);
        self.next_line_offset += 1;
        if self.hot_page.len() >= PAGE_LINES {
            self.seal_hot_pages();
        } else {
            self.enforce_capacity();
        }
    }

    /// Appends a batch of rows in chronological order.
    pub fn push_rows(&mut self, rows: impl IntoIterator<Item = ArchivedRow>) {
        if self.max_archived_lines == 0 {
            return;
        }
        for row in rows {
            self.hot_raw_estimate_bytes += row.raw_estimate_bytes();
            self.hot_page.push(row);
            self.next_line_offset += 1;
            if self.hot_page.len() >= PAGE_LINES {
                self.seal_hot_pages();
            }
        }
        self.enforce_capacity();
    }

    /// Compresses any buffered hot rows into a cold page immediately.
    pub fn seal_hot_pages(&mut self) {
        if self.hot_page.is_empty() {
            return;
        }
        let line_count = self.hot_page.len();
        let start_offset = self.next_line_offset - line_count as u64;
        let raw_estimate_bytes = self.hot_raw_estimate_bytes;
        let encoded = encode_page(&self.hot_page);
        let uncompressed_bytes = encoded.len();
        let compressed = compress_deflate_fast(&encoded);

        let page_id = self.next_page_id;
        self.next_page_id += 1;

        self.total_cold_lines += line_count;
        self.total_compressed_bytes += compressed.len();
        self.total_cold_raw_estimate_bytes += raw_estimate_bytes;

        self.cold_pages.push_back(ColdPage {
            page_id,
            start_offset,
            line_count,
            raw_estimate_bytes,
            uncompressed_bytes,
            compressed,
        });

        self.hot_page.clear();
        self.hot_raw_estimate_bytes = 0;
        self.enforce_capacity();
    }

    fn enforce_capacity(&mut self) {
        while self.total_lines() > self.max_archived_lines {
            if let Some(evicted) = self.cold_pages.pop_front() {
                self.total_cold_lines = self.total_cold_lines.saturating_sub(evicted.line_count);
                self.total_compressed_bytes = self
                    .total_compressed_bytes
                    .saturating_sub(evicted.compressed.len());
                self.total_cold_raw_estimate_bytes = self
                    .total_cold_raw_estimate_bytes
                    .saturating_sub(evicted.raw_estimate_bytes);
                self.evicted_lines += evicted.line_count as u64;
                if let Some(pos) = self
                    .open_cache
                    .iter()
                    .position(|p| p.page_id == evicted.page_id)
                {
                    self.open_cache.remove(pos);
                }
            } else if !self.hot_page.is_empty() {
                let excess = self.hot_page.len().saturating_sub(self.max_archived_lines);
                if excess == 0 {
                    break;
                }
                for removed in self.hot_page.drain(..excess) {
                    self.hot_raw_estimate_bytes = self
                        .hot_raw_estimate_bytes
                        .saturating_sub(removed.raw_estimate_bytes());
                    self.evicted_lines += 1;
                }
            } else {
                break;
            }
        }
    }

    /// Total number of archived lines (compressed cold pages + unsealed hot tail).
    #[inline]
    pub fn total_lines(&self) -> usize {
        self.total_cold_lines + self.hot_page.len()
    }

    /// Total compressed payload bytes across all sealed cold pages.
    #[inline]
    pub fn compressed_bytes(&self) -> usize {
        self.total_compressed_bytes
    }

    /// Estimated uncompressed cell memory footprint in bytes (`~24 B/cell`).
    #[inline]
    pub fn raw_estimate_bytes(&self) -> usize {
        self.total_cold_raw_estimate_bytes + self.hot_raw_estimate_bytes
    }

    /// Number of compressed cold pages currently stored.
    #[inline]
    pub fn cold_page_count(&self) -> usize {
        self.cold_pages.len()
    }

    /// Number of decoded pages currently resident in the LRU cache (`<= OPEN_PAGES`).
    #[inline]
    pub fn open_cache_len(&self) -> usize {
        self.open_cache.len()
    }

    /// Total number of oldest lines evicted to respect `max_archived_lines`.
    #[inline]
    pub fn evicted_lines(&self) -> u64 {
        self.evicted_lines
    }

    /// Configured maximum archived line capacity.
    #[inline]
    pub fn max_archived_lines(&self) -> usize {
        self.max_archived_lines
    }

    /// Clears all archived scrollback pages and decoded cache entries.
    pub fn clear(&mut self) {
        self.cold_pages.clear();
        self.hot_page.clear();
        self.hot_raw_estimate_bytes = 0;
        self.open_cache.clear();
        self.total_cold_lines = 0;
        self.total_compressed_bytes = 0;
        self.total_cold_raw_estimate_bytes = 0;
    }

    /// Retrieves line `abs_idx` in `0..self.total_lines()` (0 = oldest retained archived line),
    /// promoting its page into the bounded [`OPEN_PAGES`] LRU cache on a cold miss.
    pub fn get_line(&mut self, abs_idx: usize) -> Option<ArchivedRow> {
        let total = self.total_lines();
        if abs_idx >= total {
            return None;
        }
        if abs_idx >= self.total_cold_lines {
            return self.hot_page.get(abs_idx - self.total_cold_lines).cloned();
        }

        let first_offset = self.cold_pages.front()?.start_offset;
        let target_offset = first_offset + abs_idx as u64;
        let page_idx = self
            .cold_pages
            .partition_point(|p| p.start_offset + p.line_count as u64 <= target_offset);
        let page = self.cold_pages.get(page_idx)?;
        let in_page = (target_offset - page.start_offset) as usize;
        let page_id = page.page_id;

        if let Some(cache_pos) = self.open_cache.iter().position(|p| p.page_id == page_id) {
            let entry = self.open_cache.remove(cache_pos)?;
            let row = entry.rows.get(in_page).cloned();
            self.open_cache.push_back(entry);
            return row;
        }

        let decoded_raw = decompress_deflate(&page.compressed, page.uncompressed_bytes).ok()?;
        let rows = decode_page(&decoded_raw).ok()?;
        let row = rows.get(in_page).cloned();

        if self.max_open_pages > 0 {
            if self.open_cache.len() >= self.max_open_pages {
                self.open_cache.pop_front();
            }
            self.open_cache.push_back(OpenPage { page_id, rows });
        }
        row
    }

    /// Searches all archived pages (oldest -> newest) without mutating or evicting the
    /// [`OPEN_PAGES`] LRU cache. Decompresses at most one cold page at a time and polls
    /// `cancel` before each page, returning `Ok(Vec::new())` early when cancelled.
    pub fn search_cancellable(
        &self,
        query: &str,
        options: SearchOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<SearchMatch>, String> {
        self.search_cancellable_with_limit(query, options, cancel, DEFAULT_MAX_SEARCH_MATCHES)
    }

    /// Same as [`Self::search_cancellable`] with an explicit upper bound on returned matches.
    pub fn search_cancellable_with_limit(
        &self,
        query: &str,
        options: SearchOptions,
        cancel: &AtomicBool,
        max_matches: usize,
    ) -> Result<Vec<SearchMatch>, String> {
        if query.is_empty() || max_matches == 0 || self.total_lines() == 0 {
            return Ok(Vec::new());
        }
        if cancel.load(Ordering::Relaxed) {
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

        let mut matches = Vec::new();
        let mut text = String::with_capacity(256);
        let mut col_offsets: Vec<(usize, usize)> = Vec::with_capacity(256);
        let mut raw_scratch = Vec::new();
        let mut line_base = 0usize;

        // 1. Scan compressed cold pages one at a time without touching `open_cache`.
        for page in &self.cold_pages {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }

            if let Some(cached) = self.open_cache.iter().find(|p| p.page_id == page.page_id) {
                scan_rows_slice(
                    &cached.rows,
                    line_base,
                    compiled_regex.as_ref(),
                    &needle,
                    options,
                    &mut text,
                    &mut col_offsets,
                    &mut matches,
                    max_matches,
                );
            } else {
                raw_scratch.clear();
                if decompress_deflate_into(
                    &page.compressed,
                    page.uncompressed_bytes,
                    &mut raw_scratch,
                )
                .is_ok()
                    && let Ok(rows) = decode_page(&raw_scratch)
                {
                    scan_rows_slice(
                        &rows,
                        line_base,
                        compiled_regex.as_ref(),
                        &needle,
                        options,
                        &mut text,
                        &mut col_offsets,
                        &mut matches,
                        max_matches,
                    );
                }
            }

            line_base += page.line_count;
            if matches.len() >= max_matches {
                return Ok(matches);
            }
        }

        // 2. Scan unsealed hot tail page.
        if !self.hot_page.is_empty() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Vec::new());
            }
            scan_rows_slice(
                &self.hot_page,
                line_base,
                compiled_regex.as_ref(),
                &needle,
                options,
                &mut text,
                &mut col_offsets,
                &mut matches,
                max_matches,
            );
        }

        Ok(matches)
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_rows_slice(
    rows: &[ArchivedRow],
    line_base: usize,
    compiled_regex: Option<&regex::Regex>,
    needle: &str,
    options: SearchOptions,
    text: &mut String,
    col_offsets: &mut Vec<(usize, usize)>,
    matches: &mut Vec<SearchMatch>,
    max_matches: usize,
) {
    let lowercase_inline = compiled_regex.is_none() && !options.case_sensitive;
    for (idx, row) in rows.iter().enumerate() {
        let cols = row.cols.max(row.cells.len());
        text.clear();
        col_offsets.clear();
        for (col, cell) in row.cells.iter().enumerate() {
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

        let line_idx = (line_base + idx) as i32;
        if let Some(re) = compiled_regex {
            for m in re.find_iter(text.as_str()) {
                if m.start() == m.end() {
                    continue;
                }
                let start_col = byte_offset_to_col(col_offsets, m.start(), 0);
                let end_col = byte_offset_to_col(col_offsets, m.end(), cols);
                matches.push(SearchMatch {
                    line: line_idx,
                    start_col,
                    end_col: end_col.max(start_col + 1),
                });
                if matches.len() >= max_matches {
                    return;
                }
            }
        } else {
            let mut start = 0usize;
            while let Some(pos) = text[start..].find(needle) {
                let byte_start = start + pos;
                let byte_end = byte_start + needle.len();
                let start_col = byte_offset_to_col(col_offsets, byte_start, 0);
                let end_col = byte_offset_to_col(col_offsets, byte_end, cols);
                matches.push(SearchMatch {
                    line: line_idx,
                    start_col,
                    end_col: end_col.max(start_col + 1),
                });
                start = byte_end;
                if matches.len() >= max_matches {
                    return;
                }
            }
        }
    }
}

#[inline]
fn byte_offset_to_col(col_offsets: &[(usize, usize)], byte_pos: usize, default_col: usize) -> usize {
    let idx = col_offsets.partition_point(|(off, _)| *off < byte_pos);
    col_offsets.get(idx).map_or(default_col, |(_, col)| *col)
}

// ---------------------------------------------------------------------------
// Compact binary page codec + flate2 Deflate(fast)
// ---------------------------------------------------------------------------

const ROW_FLAG_STYLED: u8 = 0b0000_0001;
const ROW_FLAG_WRAPPED: u8 = 0b0000_0010;

const COLOR_TAG_DEFAULT_FG: u8 = 0;
const COLOR_TAG_DEFAULT_BG: u8 = 1;
const COLOR_TAG_NAMED: u8 = 2;
const COLOR_TAG_INDEXED: u8 = 3;
const COLOR_TAG_SPEC_RGB: u8 = 4;

fn compress_deflate_fast(raw: &[u8]) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(Vec::with_capacity(raw.len() / 4), Compression::fast());
    encoder.write_all(raw).expect("in-memory deflate write");
    encoder.finish().expect("in-memory deflate finish")
}

fn decompress_deflate(compressed: &[u8], expected_len: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected_len);
    decompress_deflate_into(compressed, expected_len, &mut out)?;
    Ok(out)
}

fn decompress_deflate_into(
    compressed: &[u8],
    expected_len: usize,
    out: &mut Vec<u8>,
) -> std::io::Result<()> {
    out.clear();
    if out.capacity() < expected_len {
        out.reserve(expected_len - out.capacity());
    }
    let mut decoder = DeflateDecoder::new(compressed);
    decoder.read_to_end(out)?;
    Ok(())
}

#[inline]
fn write_varint(out: &mut Vec<u8>, mut val: usize) {
    while val >= 0x80 {
        out.push(((val as u8) & 0x7f) | 0x80);
        val >>= 7;
    }
    out.push(val as u8);
}

#[inline]
fn read_varint(data: &[u8], pos: &mut usize) -> Result<usize, ()> {
    let mut val = 0usize;
    let mut shift = 0u32;
    loop {
        let b = *data.get(*pos).ok_or(())?;
        *pos += 1;
        val |= ((b & 0x7f) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= usize::BITS {
            return Err(());
        }
    }
}

#[inline]
fn write_color(out: &mut Vec<u8>, color: Color) {
    match color {
        Color::Named(NamedColor::Foreground) => out.push(COLOR_TAG_DEFAULT_FG),
        Color::Named(NamedColor::Background) => out.push(COLOR_TAG_DEFAULT_BG),
        Color::Named(named) => {
            out.push(COLOR_TAG_NAMED);
            let code = named_color_to_u16(named);
            out.extend_from_slice(&code.to_le_bytes());
        }
        Color::Indexed(idx) => {
            out.push(COLOR_TAG_INDEXED);
            out.push(idx);
        }
        Color::Spec(rgb) => {
            out.push(COLOR_TAG_SPEC_RGB);
            out.push(rgb.r);
            out.push(rgb.g);
            out.push(rgb.b);
        }
    }
}

#[inline]
fn read_color(data: &[u8], pos: &mut usize) -> Result<Color, ()> {
    let tag = *data.get(*pos).ok_or(())?;
    *pos += 1;
    match tag {
        COLOR_TAG_DEFAULT_FG => Ok(Color::Named(NamedColor::Foreground)),
        COLOR_TAG_DEFAULT_BG => Ok(Color::Named(NamedColor::Background)),
        COLOR_TAG_NAMED => {
            let bytes = data.get(*pos..*pos + 2).ok_or(())?;
            *pos += 2;
            let code = u16::from_le_bytes([bytes[0], bytes[1]]);
            Ok(Color::Named(u16_to_named_color(code).ok_or(())?))
        }
        COLOR_TAG_INDEXED => {
            let idx = *data.get(*pos).ok_or(())?;
            *pos += 1;
            Ok(Color::Indexed(idx))
        }
        COLOR_TAG_SPEC_RGB => {
            let rgb = data.get(*pos..*pos + 3).ok_or(())?;
            *pos += 3;
            Ok(Color::Spec(Rgb {
                r: rgb[0],
                g: rgb[1],
                b: rgb[2],
            }))
        }
        _ => Err(()),
    }
}

fn named_color_to_u16(color: NamedColor) -> u16 {
    match color {
        NamedColor::Black => 0,
        NamedColor::Red => 1,
        NamedColor::Green => 2,
        NamedColor::Yellow => 3,
        NamedColor::Blue => 4,
        NamedColor::Magenta => 5,
        NamedColor::Cyan => 6,
        NamedColor::White => 7,
        NamedColor::BrightBlack => 8,
        NamedColor::BrightRed => 9,
        NamedColor::BrightGreen => 10,
        NamedColor::BrightYellow => 11,
        NamedColor::BrightBlue => 12,
        NamedColor::BrightMagenta => 13,
        NamedColor::BrightCyan => 14,
        NamedColor::BrightWhite => 15,
        NamedColor::Foreground => 256,
        NamedColor::Background => 257,
        NamedColor::Cursor => 258,
        NamedColor::DimBlack => 259,
        NamedColor::DimRed => 260,
        NamedColor::DimGreen => 261,
        NamedColor::DimYellow => 262,
        NamedColor::DimBlue => 263,
        NamedColor::DimMagenta => 264,
        NamedColor::DimCyan => 265,
        NamedColor::DimWhite => 266,
        NamedColor::BrightForeground => 267,
        NamedColor::DimForeground => 268,
    }
}

fn u16_to_named_color(code: u16) -> Option<NamedColor> {
    Some(match code {
        0 => NamedColor::Black,
        1 => NamedColor::Red,
        2 => NamedColor::Green,
        3 => NamedColor::Yellow,
        4 => NamedColor::Blue,
        5 => NamedColor::Magenta,
        6 => NamedColor::Cyan,
        7 => NamedColor::White,
        8 => NamedColor::BrightBlack,
        9 => NamedColor::BrightRed,
        10 => NamedColor::BrightGreen,
        11 => NamedColor::BrightYellow,
        12 => NamedColor::BrightBlue,
        13 => NamedColor::BrightMagenta,
        14 => NamedColor::BrightCyan,
        15 => NamedColor::BrightWhite,
        256 => NamedColor::Foreground,
        257 => NamedColor::Background,
        258 => NamedColor::Cursor,
        259 => NamedColor::DimBlack,
        260 => NamedColor::DimRed,
        261 => NamedColor::DimGreen,
        262 => NamedColor::DimYellow,
        263 => NamedColor::DimBlue,
        264 => NamedColor::DimMagenta,
        265 => NamedColor::DimCyan,
        266 => NamedColor::DimWhite,
        267 => NamedColor::BrightForeground,
        268 => NamedColor::DimForeground,
        _ => return None,
    })
}

fn encode_page(rows: &[ArchivedRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() * 64);
    let mut utf8_scratch = String::with_capacity(256);
    write_varint(&mut out, rows.len());

    for row in rows {
        let cell_count = row.cells.len();
        let trimmed_len = row
            .cells
            .iter()
            .rposition(|c| !c.is_default_blank())
            .map_or(0, |idx| idx + 1);
        let is_plain = row.cells[..trimmed_len]
            .iter()
            .all(ArchivedCell::is_plain_style);

        let mut header = 0u8;
        if !is_plain {
            header |= ROW_FLAG_STYLED;
        }
        if row.wrapped {
            header |= ROW_FLAG_WRAPPED;
        }
        out.push(header);
        write_varint(&mut out, row.cols);
        write_varint(&mut out, cell_count);

        if is_plain {
            utf8_scratch.clear();
            for cell in &row.cells[..trimmed_len] {
                utf8_scratch.push(cell.c);
            }
            write_varint(&mut out, utf8_scratch.len());
            out.extend_from_slice(utf8_scratch.as_bytes());
        } else {
            write_varint(&mut out, trimmed_len);
            let mut i = 0usize;
            while i < trimmed_len {
                let first = &row.cells[i];
                let mut j = i + 1;
                while j < trimmed_len
                    && row.cells[j].fg == first.fg
                    && row.cells[j].bg == first.bg
                    && row.cells[j].flags == first.flags
                {
                    j += 1;
                }
                let run = &row.cells[i..j];
                out.extend_from_slice(&first.flags.bits().to_le_bytes());
                write_color(&mut out, first.fg);
                write_color(&mut out, first.bg);
                write_varint(&mut out, run.len());

                utf8_scratch.clear();
                let mut zw_count = 0usize;
                for cell in run {
                    utf8_scratch.push(cell.c);
                    if cell.zerowidth.as_ref().is_some_and(|zw| !zw.is_empty()) {
                        zw_count += 1;
                    }
                }
                write_varint(&mut out, utf8_scratch.len());
                out.extend_from_slice(utf8_scratch.as_bytes());
                write_varint(&mut out, zw_count);
                if zw_count > 0 {
                    for (offset, cell) in run.iter().enumerate() {
                        if let Some(zw) = &cell.zerowidth
                            && !zw.is_empty()
                        {
                            write_varint(&mut out, offset);
                            utf8_scratch.clear();
                            for &zc in zw {
                                utf8_scratch.push(zc);
                            }
                            write_varint(&mut out, utf8_scratch.len());
                            out.extend_from_slice(utf8_scratch.as_bytes());
                        }
                    }
                }
                i = j;
            }
        }
    }

    out
}

fn decode_page(data: &[u8]) -> Result<Vec<ArchivedRow>, ()> {
    let mut pos = 0usize;
    let row_count = read_varint(data, &mut pos)?;
    let mut rows = Vec::with_capacity(row_count);

    for _ in 0..row_count {
        let header = *data.get(pos).ok_or(())?;
        pos += 1;
        let is_styled = (header & ROW_FLAG_STYLED) != 0;
        let wrapped = (header & ROW_FLAG_WRAPPED) != 0;
        let cols = read_varint(data, &mut pos)?;
        let cell_count = read_varint(data, &mut pos)?;
        let mut cells = Vec::with_capacity(cell_count);

        if !is_styled {
            let utf8_len = read_varint(data, &mut pos)?;
            let slice = data.get(pos..pos + utf8_len).ok_or(())?;
            pos += utf8_len;
            let text = std::str::from_utf8(slice).map_err(|_| ())?;
            for ch in text.chars() {
                cells.push(ArchivedCell {
                    c: ch,
                    ..ArchivedCell::default()
                });
            }
        } else {
            let trimmed_len = read_varint(data, &mut pos)?;
            while cells.len() < trimmed_len {
                let flag_bytes = data.get(pos..pos + 2).ok_or(())?;
                pos += 2;
                let flags = Flags::from_bits_truncate(u16::from_le_bytes([
                    flag_bytes[0],
                    flag_bytes[1],
                ]));
                let fg = read_color(data, &mut pos)?;
                let bg = read_color(data, &mut pos)?;
                let run_len = read_varint(data, &mut pos)?;
                let utf8_len = read_varint(data, &mut pos)?;
                let slice = data.get(pos..pos + utf8_len).ok_or(())?;
                pos += utf8_len;
                let text = std::str::from_utf8(slice).map_err(|_| ())?;

                let run_start = cells.len();
                for ch in text.chars() {
                    cells.push(ArchivedCell {
                        c: ch,
                        zerowidth: None,
                        fg,
                        bg,
                        flags,
                    });
                }
                if cells.len() - run_start != run_len {
                    return Err(());
                }

                let zw_count = read_varint(data, &mut pos)?;
                for _ in 0..zw_count {
                    let offset = read_varint(data, &mut pos)?;
                    let zw_len = read_varint(data, &mut pos)?;
                    let zw_slice = data.get(pos..pos + zw_len).ok_or(())?;
                    pos += zw_len;
                    let zw_text = std::str::from_utf8(zw_slice).map_err(|_| ())?;
                    let target = cells.get_mut(run_start + offset).ok_or(())?;
                    target.zerowidth = Some(zw_text.chars().collect());
                }
            }
        }

        while cells.len() < cell_count {
            cells.push(ArchivedCell::default());
        }

        rows.push(ArchivedRow {
            cols,
            cells,
            wrapped,
        });
    }

    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_styled_log_row(line_num: usize, cols: usize) -> ArchivedRow {
        let level = match line_num % 4 {
            0 => ("INFO ", Color::Named(NamedColor::Green)),
            1 => ("DEBUG", Color::Indexed(245)),
            2 => ("WARN ", Color::Spec(Rgb { r: 235, g: 185, b: 65 })),
            _ => ("ERROR", Color::Named(NamedColor::BrightRed)),
        };
        let ts = format!("2026-12-29T20:{:02}:{:02}.{:03}Z ", (line_num / 60) % 60, line_num % 60, (line_num * 37) % 1000);
        let msg = format!(
            "worker={} req_id=0x{:06x} compiling crate term_core::module_{} elapsed={}ms",
            line_num % 8,
            line_num * 2654435 % 0x1_000_000,
            line_num % 19,
            (line_num * 13) % 450
        );

        let mut cells = Vec::with_capacity(cols);
        for ch in ts.chars() {
            cells.push(ArchivedCell {
                c: ch,
                fg: Color::Indexed(242),
                ..ArchivedCell::default()
            });
        }
        for ch in level.0.chars() {
            cells.push(ArchivedCell {
                c: ch,
                fg: level.1,
                flags: Flags::BOLD,
                ..ArchivedCell::default()
            });
        }
        cells.push(ArchivedCell::default());
        for ch in msg.chars() {
            if cells.len() >= cols {
                break;
            }
            cells.push(ArchivedCell {
                c: ch,
                ..ArchivedCell::default()
            });
        }
        while cells.len() < cols {
            cells.push(ArchivedCell::default());
        }
        ArchivedRow {
            cols,
            cells,
            wrapped: false,
        }
    }

    #[test]
    fn compression_ratio_exceeds_5x_on_realistic_logs() {
        let mut archive = ScrollbackArchive::new();
        let total = PAGE_LINES * 8; // 1024 realistic styled log lines at 120 cols
        for i in 0..total {
            archive.push_row(make_styled_log_row(i, 120));
        }
        archive.seal_hot_pages();

        assert_eq!(archive.total_lines(), total);
        assert_eq!(archive.cold_page_count(), 8);
        let raw = archive.raw_estimate_bytes();
        let compressed = archive.compressed_bytes();
        assert!(compressed > 0);
        let ratio = raw as f64 / compressed as f64;
        assert!(
            ratio > 5.0,
            "expected >5x compression ratio vs raw cell estimate, got {ratio:.2}x (raw={raw}, compressed={compressed})"
        );
        // Verify average compressed storage is well below 2 bytes/cell.
        let bytes_per_cell = compressed as f64 / (total * 120) as f64;
        assert!(
            bytes_per_cell < 2.0,
            "expected <2 B/cell compressed, got {bytes_per_cell:.3} B/cell"
        );
    }

    #[test]
    fn roundtrip_fidelity_ascii_unicode_ansi_colors_flags() {
        let mut archive = ScrollbackArchive::new();

        let plain = ArchivedRow::from_plain_str("plain ascii line 12345", 80);

        // Styled row with Named, Indexed, Spec(Rgb), Flags, combining marks, and wide CJK cells.
        let mut rich_cells = vec![
            ArchivedCell {
                c: 'e',
                zerowidth: Some(vec!['\u{0301}']),
                fg: Color::Spec(Rgb { r: 12, g: 200, b: 255 }),
                bg: Color::Indexed(17),
                flags: Flags::BOLD | Flags::ITALIC | Flags::UNDERLINE,
            },
            ArchivedCell {
                c: '中',
                zerowidth: None,
                fg: Color::Named(NamedColor::BrightYellow),
                bg: Color::Named(NamedColor::Blue),
                flags: Flags::WIDE_CHAR,
            },
            ArchivedCell {
                c: ' ',
                zerowidth: None,
                fg: Color::Named(NamedColor::BrightYellow),
                bg: Color::Named(NamedColor::Blue),
                flags: Flags::WIDE_CHAR_SPACER,
            },
            ArchivedCell {
                c: '🚀',
                zerowidth: Some(vec!['\u{fe0f}']),
                fg: Color::Named(NamedColor::DimCyan),
                bg: Color::Named(NamedColor::Background),
                flags: Flags::WIDE_CHAR | Flags::STRIKEOUT,
            },
            ArchivedCell {
                c: ' ',
                zerowidth: None,
                fg: Color::Named(NamedColor::DimCyan),
                bg: Color::Named(NamedColor::Background),
                flags: Flags::WIDE_CHAR_SPACER,
            },
            ArchivedCell {
                c: 'Z',
                zerowidth: None,
                fg: Color::Named(NamedColor::Cursor),
                bg: Color::Spec(Rgb { r: 40, g: 10, b: 90 }),
                flags: Flags::INVERSE | Flags::WRAPLINE,
            },
        ];
        while rich_cells.len() < 80 {
            rich_cells.push(ArchivedCell::default());
        }
        let rich = ArchivedRow {
            cols: 80,
            cells: rich_cells,
            wrapped: true,
        };

        archive.push_row(plain.clone());
        archive.push_row(rich.clone());
        for i in 0..PAGE_LINES {
            archive.push_row(ArchivedRow::from_plain_str(&format!("filler-{i}"), 80));
        }
        archive.seal_hot_pages();

        assert_eq!(archive.get_line(0).unwrap(), plain);
        assert_eq!(archive.get_line(1).unwrap(), rich);
        assert_eq!(archive.get_line(2).unwrap().plain_text(), "filler-0");
        assert_eq!(
            archive.get_line(PAGE_LINES + 1).unwrap().plain_text(),
            format!("filler-{}", PAGE_LINES - 1)
        );
        assert!(archive.get_line(archive.total_lines()).is_none());
    }

    #[test]
    fn lru_open_cache_stays_bounded_at_open_pages() {
        let mut archive = ScrollbackArchive::new();
        let pages = OPEN_PAGES + 12;
        for p in 0..pages {
            for l in 0..PAGE_LINES {
                archive.push_row(ArchivedRow::from_plain_str(&format!("p{p}-l{l}"), 40));
            }
        }
        assert_eq!(archive.cold_page_count(), pages);
        assert_eq!(archive.open_cache_len(), 0);

        for p in 0..pages {
            let row = archive.get_line(p * PAGE_LINES + 5).unwrap();
            assert_eq!(row.plain_text(), format!("p{p}-l5"));
            assert!(archive.open_cache_len() <= OPEN_PAGES);
        }
        assert_eq!(archive.open_cache_len(), OPEN_PAGES);

        // Accessing an already-open page should keep size at OPEN_PAGES.
        let again = archive.get_line((pages - 1) * PAGE_LINES + 10).unwrap();
        assert_eq!(again.plain_text(), format!("p{}-l10", pages - 1));
        assert_eq!(archive.open_cache_len(), OPEN_PAGES);
    }

    #[test]
    fn evicts_oldest_cold_pages_when_exceeding_max_archived_lines() {
        let mut archive = ScrollbackArchive::with_max_lines(PAGE_LINES * 2);
        for i in 0..(PAGE_LINES * 4) {
            archive.push_row(ArchivedRow::from_plain_str(&format!("line-{i}"), 32));
        }

        assert_eq!(archive.total_lines(), PAGE_LINES * 2);
        assert_eq!(archive.evicted_lines(), (PAGE_LINES * 2) as u64);
        assert_eq!(
            archive.get_line(0).unwrap().plain_text(),
            format!("line-{}", PAGE_LINES * 2)
        );
        assert_eq!(
            archive.get_line(PAGE_LINES * 2 - 1).unwrap().plain_text(),
            format!("line-{}", PAGE_LINES * 4 - 1)
        );
    }

    #[test]
    fn cancellable_search_across_compressed_pages_preserves_lru_cache() {
        let mut archive = ScrollbackArchive::new();
        let pages = OPEN_PAGES + 8;
        for p in 0..pages {
            for l in 0..PAGE_LINES {
                let text = if l == 3 {
                    format!("page-{p:02} NEEDLE_TOKEN match here")
                } else {
                    format!("page-{p:02} normal line {l}")
                };
                archive.push_row(ArchivedRow::from_plain_str(&text, 64));
            }
        }
        // Also leave 5 unsealed rows in the hot tail, one containing a match.
        archive.push_row(ArchivedRow::from_plain_str("hot tail needle_token", 64));

        // Warm 3 pages in LRU cache before searching.
        assert!(archive.get_line(0).is_some());
        assert!(archive.get_line(PAGE_LINES * 2).is_some());
        assert!(archive.get_line(PAGE_LINES * 5).is_some());
        assert_eq!(archive.open_cache_len(), 3);

        // Case-insensitive search must find all cold pages + hot tail without polluting LRU.
        let cancel = AtomicBool::new(false);
        let hits = archive
            .search_cancellable("needle_token", SearchOptions::default(), &cancel)
            .unwrap();
        assert_eq!(hits.len(), pages + 1);
        assert_eq!(hits[0].line, 3);
        assert_eq!(hits[0].start_col, 8);
        assert_eq!(hits[0].end_col, 20);
        assert_eq!(hits.last().unwrap().line, (pages * PAGE_LINES) as i32);
        assert_eq!(
            archive.open_cache_len(),
            3,
            "search must not populate or evict the open_cache LRU"
        );

        // Case-sensitive regex search matches only uppercase pages (not lowercase hot tail).
        let regex_hits = archive
            .search_cancellable(
                r"NEEDLE_[A-Z]+",
                SearchOptions {
                    case_sensitive: true,
                    regex: true,
                },
                &cancel,
            )
            .unwrap();
        assert_eq!(regex_hits.len(), pages);

        // Cancelled search returns empty immediately.
        let cancelled = AtomicBool::new(true);
        let aborted = archive
            .search_cancellable("needle_token", SearchOptions::default(), &cancelled)
            .unwrap();
        assert!(aborted.is_empty());
    }
}
