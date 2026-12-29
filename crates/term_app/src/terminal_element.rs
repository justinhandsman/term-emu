use crate::frame_pace::{PerfTelemetry, thread_cpu_ns};
use crate::terminal_pane::TerminalPaneView;
use crate::terminal_sprites::{is_procedural_sprite, snap_to_device_pixel, sprite_quads};
use crate::theme::{ThemeTokens, legible_on, rgb_hex};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape};
use foldhash::fast::FixedState;
use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, CursorStyle, Edges, Element, ElementId,
    ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InputHandler, InspectorElementId, LayoutId, Pixels, Point, ShapedLine,
    SharedString, Size, StrikethroughStyle, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, fill, point, px, quad, relative, size,
};
use parking_lot::Mutex;
use std::collections::hash_map::DefaultHasher;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::Range;
use std::panic::Location;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use term_core::{
    RenderCursor, RenderRow, ScrollbarVisibility, SearchMatch, TerminalEngine, TerminalSnapshot,
};

static DEFER_PTY_RESIZE: AtomicBool = AtomicBool::new(false);

pub fn set_defer_pty_resize(defer: bool) {
    DEFER_PTY_RESIZE.store(defer, Ordering::Relaxed);
}

pub fn is_deferring_layout_resize() -> bool {
    DEFER_PTY_RESIZE.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy)]
pub struct PaneMetrics {
    pub content_origin: Point<Pixels>,
    pub content_size: Size<Pixels>,
    pub pane_origin: Point<Pixels>,
    pub pane_size: Size<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
    pub cols: usize,
    pub rows: usize,
    pub history_size: usize,
    pub display_offset: usize,
}

impl Default for PaneMetrics {
    fn default() -> Self {
        Self {
            content_origin: point(px(0.0), px(0.0)),
            content_size: size(px(0.0), px(0.0)),
            pane_origin: point(px(0.0), px(0.0)),
            pane_size: size(px(0.0), px(0.0)),
            cell_width: px(8.0),
            line_height: px(17.0),
            cols: 80,
            rows: 24,
            history_size: 0,
            display_offset: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalOverlayProps {
    pub is_focused: bool,
    pub cursor_blink_on: bool,
    pub search_matches: Arc<Vec<SearchMatch>>,
    pub search_rev: u64,
    pub active_match_idx: usize,
    pub marked_text: Option<SharedString>,
    pub hovered_link: Option<(usize, Range<usize>)>,
    pub scrollbar_visibility: ScrollbarVisibility,
    pub scrollbar_hovered: bool,
    pub dragging_scrollbar: bool,
    pub top_clearance_px: f32,
}

struct TerminalInputHandler {
    inner: ElementInputHandler<TerminalPaneView>,
}

impl InputHandler for TerminalInputHandler {
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.inner
            .selected_text_range(ignore_disabled_input, window, cx)
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.inner.marked_text_range(window, cx)
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.inner
            .text_for_range(range_utf16, adjusted_range, window, cx)
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner
            .replace_text_in_range(replacement_range, text, window, cx)
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.replace_and_mark_text_in_range(
            range_utf16,
            new_text,
            new_selected_range,
            window,
            cx,
        )
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.inner.unmark_text(window, cx)
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.inner.bounds_for_range(range_utf16, window, cx)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.inner.character_index_for_point(point, window, cx)
    }

    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

/// Invalidation key for `cached_rows`. Deliberately excludes pane `origin_x`/`origin_y` so
/// Y-only lifting & pane sliding reuse every shaped row without re-shaping.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowCacheLayoutKey {
    cols: usize,
    font_family: SharedString,
    font_size: u32,
    line_height_bits: u32,
    cell_width_bits: u32,
    scale_bits: u32,
    theme_sig: u64,
}

/// Fast-path key allowing us to skip `engine.snapshot(...)` entirely when nothing in the
/// terminal grid or cursor inversion state changed since the previous frame.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotFastKey {
    grid_revision: u64,
    search_rev: u64,
    cols: usize,
    rows: usize,
    solid_block_cursor_allowed: bool,
}

#[derive(Debug, Clone, Copy)]
struct SnapshotMeta {
    rows: usize,
    history_size: usize,
    display_offset: usize,
    cursor: RenderCursor,
}

/// Per-row cached rendering geometry stored in row-relative coordinates so scrolling and
/// pane repositioning only lift Y (and `content_origin.x`) at paint time.
pub(crate) struct CachedRow {
    pub(crate) abs_line: i64,
    pub(crate) stamp: u64,
    pub(crate) had_solid_block_cursor: bool,
    /// Relative `(x_offset, width, color)` from `content_origin.x`; Y computed at paint time.
    pub(crate) bg_quads: Vec<(f32, f32, Hsla)>,
    /// Relative `(dx, dy, w, h, color)` from `(content_origin.x, row_y)`; lifted at paint time.
    pub(crate) sprite_quads: Vec<(f32, f32, f32, f32, Hsla)>,
    /// Relative `(x_offset, ShapedLine)` from `content_origin.x`; Y lifted at paint time.
    pub(crate) text_segments: Vec<(f32, ShapedLine)>,
}

#[derive(Default)]
pub struct TerminalPrepaintCache {
    cell_width_key: Option<(SharedString, u32)>,
    cell_width: Pixels,
    layout_key: Option<RowCacheLayoutKey>,
    snapshot_key: Option<SnapshotFastKey>,
    snapshot_meta: Option<SnapshotMeta>,
    cached_rows: Vec<Option<Arc<CachedRow>>>,
    last_resize_dims: Option<(u16, u16, u16, u16)>,
    pub telemetry: PerfTelemetry,
}

impl TerminalPrepaintCache {
    #[allow(dead_code)]
    pub fn telemetry_snapshot(&self) -> PerfTelemetry {
        self.telemetry.clone()
    }
}

fn hash_hsla(h: &mut DefaultHasher, c: Hsla) {
    c.h.to_bits().hash(h);
    c.s.to_bits().hash(h);
    c.l.to_bits().hash(h);
    c.a.to_bits().hash(h);
}

fn terminal_theme_sig(theme: &ThemeTokens) -> u64 {
    let mut h = DefaultHasher::new();
    theme.is_dark.hash(&mut h);
    theme.bold_is_bright.hash(&mut h);
    hash_hsla(&mut h, theme.term_bg);
    hash_hsla(&mut h, theme.term_fg);
    hash_hsla(&mut h, theme.selection_bg);
    hash_hsla(&mut h, theme.search_match_bg);
    hash_hsla(&mut h, theme.search_active_bg);
    hash_hsla(&mut h, theme.cursor_color);
    for c in theme.ansi_palette {
        hash_hsla(&mut h, c);
    }
    h.finish()
}

#[inline]
fn hash_ansi_color(h: &mut impl Hasher, color: Color) {
    match color {
        Color::Named(named) => {
            0u8.hash(h);
            (named as u16).hash(h);
        }
        Color::Spec(rgb) => {
            1u8.hash(h);
            rgb.r.hash(h);
            rgb.g.hash(h);
            rgb.b.hash(h);
        }
        Color::Indexed(idx) => {
            2u8.hash(h);
            idx.hash(h);
        }
    }
}

/// Returns `row.stamp` directly in O(1) when supplied by `term_core`, or computes a fast
/// non-zero `foldhash` fallback when `row.stamp == 0`.
#[inline]
fn effective_row_stamp(row: &RenderRow) -> u64 {
    if row.stamp != 0 {
        return row.stamp;
    }
    let state = FixedState::with_seed(0x9E37_79B9_7F4A_7C15);
    let mut h = state.build_hasher();
    row.cells.len().hash(&mut h);
    for cell in &row.cells {
        cell.c.hash(&mut h);
        if let Some(zw) = &cell.zerowidth {
            zw.len().hash(&mut h);
            for &ch in zw {
                ch.hash(&mut h);
            }
        } else {
            0usize.hash(&mut h);
        }
        hash_ansi_color(&mut h, cell.fg);
        hash_ansi_color(&mut h, cell.bg);
        cell.flags.bits().hash(&mut h);
        let style_bits = (u8::from(cell.selected))
            | (u8::from(cell.search_match) << 1)
            | (u8::from(cell.search_active) << 2);
        style_bits.hash(&mut h);
    }
    h.finish() | 1
}

/// Rotates `cached_rows` in place when the viewport scrolled so unchanged `(abs_line, stamp)`
/// rows land directly at their new screen indices with zero allocations.
///
/// Returns the applied row shift `delta` (`old_idx = new_idx + delta`).
pub(crate) fn align_rows<T>(
    cached_rows: &mut Vec<Option<T>>,
    row_id: impl Fn(&T) -> (i64, u64),
    targets: &[(i64, u64)],
) -> isize {
    let old_len = cached_rows.len();
    let new_len = targets.len();
    if new_len == 0 {
        cached_rows.clear();
        return 0;
    }
    if old_len == 0 {
        cached_rows.resize_with(new_len, || None);
        return 0;
    }

    let common_len = old_len.min(new_len);
    let mut matches_at_0 = 0usize;
    for i in 0..common_len {
        if cached_rows[i]
            .as_ref()
            .is_some_and(|r| row_id(r) == targets[i])
        {
            matches_at_0 += 1;
        }
    }

    // Fast path: majority already aligned in place and row count unchanged.
    if old_len == new_len && matches_at_0 * 2 >= new_len {
        return 0;
    }

    // Vote over shift `delta = old_idx - new_idx` in range `-(new_len - 1)..=(old_len - 1)`.
    let offset = new_len as isize;
    let mut votes = vec![0usize; old_len + new_len];
    for (old_i, slot) in cached_rows.iter().enumerate() {
        let Some(row) = slot.as_ref() else {
            continue;
        };
        let id = row_id(row);
        if let Some(new_i) = targets.iter().position(|&t| t == id) {
            let delta = old_i as isize - new_i as isize;
            let bucket = (delta + offset) as usize;
            if bucket < votes.len() {
                votes[bucket] += 1;
            }
        }
    }

    let mut best_delta = 0isize;
    let mut best_votes = matches_at_0;
    for (bucket, &count) in votes.iter().enumerate() {
        if count > best_votes {
            best_votes = count;
            best_delta = bucket as isize - offset;
        }
    }

    if old_len == new_len {
        if best_delta > 0 {
            let k = (best_delta as usize).min(old_len);
            cached_rows.rotate_left(k);
            for slot in &mut cached_rows[old_len - k..] {
                *slot = None;
            }
        } else if best_delta < 0 {
            let k = ((-best_delta) as usize).min(old_len);
            cached_rows.rotate_right(k);
            for slot in &mut cached_rows[..k] {
                *slot = None;
            }
        }
    } else {
        let mut remapped: Vec<Option<T>> = (0..new_len).map(|_| None).collect();
        for (old_i, slot) in cached_rows.drain(..).enumerate() {
            let Some(item) = slot else {
                continue;
            };
            let new_i = old_i as isize - best_delta;
            if new_i >= 0 && (new_i as usize) < new_len {
                remapped[new_i as usize] = Some(item);
            }
        }
        *cached_rows = remapped;
    }

    best_delta
}

pub struct TerminalElement {
    id: ElementId,
    source_location: &'static Location<'static>,
    engine: Arc<TerminalEngine>,
    metrics: Arc<Mutex<PaneMetrics>>,
    prepaint_cache: Arc<Mutex<TerminalPrepaintCache>>,
    theme: ThemeTokens,
    focus_handle: FocusHandle,
    view: Entity<TerminalPaneView>,
    overlay: TerminalOverlayProps,
}

impl TerminalElement {
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: ElementId,
        engine: Arc<TerminalEngine>,
        metrics: Arc<Mutex<PaneMetrics>>,
        prepaint_cache: Arc<Mutex<TerminalPrepaintCache>>,
        theme: ThemeTokens,
        focus_handle: FocusHandle,
        view: Entity<TerminalPaneView>,
        overlay: TerminalOverlayProps,
    ) -> Self {
        Self {
            id,
            source_location: Location::caller(),
            engine,
            metrics,
            prepaint_cache,
            theme,
            focus_handle,
            view,
            overlay,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_cached_row(
        &self,
        row_idx: usize,
        row: &RenderRow,
        stamp: u64,
        solid_block_cursor_col: Option<usize>,
        cell_width: Pixels,
        line_height: Pixels,
        font_size: Pixels,
        font_variants: &[Font; 4],
        scale: f32,
        window: &mut Window,
    ) -> CachedRow {
        let cw_f32 = f32::from(cell_width);
        let lh_f32 = f32::from(line_height);

        let mut bg_quads: Vec<(f32, f32, Hsla)> = Vec::new();
        let mut sprite_quads_out: Vec<(f32, f32, f32, f32, Hsla)> = Vec::new();
        let mut text_segments: Vec<(f32, ShapedLine)> = Vec::new();

        // 1. Merge contiguous cell backgrounds snapped cleanly to device pixels.
        let mut run_bg: Option<(usize, usize, Hsla)> = None;
        for (col_idx, cell) in row.cells.iter().enumerate() {
            let effective_bg = if cell.search_active {
                Some(self.theme.search_active_bg)
            } else if cell.search_match {
                Some(self.theme.search_match_bg)
            } else if cell.selected {
                Some(self.theme.selection_bg)
            } else if cell.flags.contains(Flags::INVERSE) {
                self.theme.resolve_color(cell.fg, cell.flags, true)
            } else {
                self.theme.resolve_color(cell.bg, cell.flags, false)
            };

            if let Some(bg) = effective_bg {
                match &mut run_bg {
                    Some((_, end, color)) if *color == bg && *end == col_idx => {
                        *end = col_idx + 1;
                    }
                    Some((start, end, color)) => {
                        let x0 = snap_to_device_pixel(cw_f32 * (*start as f32), scale);
                        let x1 = snap_to_device_pixel(cw_f32 * (*end as f32), scale);
                        if x1 > x0 {
                            bg_quads.push((x0, x1 - x0, *color));
                        }
                        run_bg = Some((col_idx, col_idx + 1, bg));
                    }
                    None => run_bg = Some((col_idx, col_idx + 1, bg)),
                }
            } else if let Some((start, end, color)) = run_bg.take() {
                let x0 = snap_to_device_pixel(cw_f32 * (start as f32), scale);
                let x1 = snap_to_device_pixel(cw_f32 * (end as f32), scale);
                if x1 > x0 {
                    bg_quads.push((x0, x1 - x0, color));
                }
            }
        }
        if let Some((start, end, color)) = run_bg.take() {
            let x0 = snap_to_device_pixel(cw_f32 * (start as f32), scale);
            let x1 = snap_to_device_pixel(cw_f32 * (end as f32), scale);
            if x1 > x0 {
                bg_quads.push((x0, x1 - x0, color));
            }
        }

        // 2. Foreground pass: procedural sprites + pixel-snapped shaped text runs.
        let last_visible_col = row.cells.iter().rposition(|cell| {
            !cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                && (cell.c != ' '
                    || cell.zerowidth.is_some()
                    || cell.flags.intersects(
                        Flags::UNDERLINE
                            | Flags::DOUBLE_UNDERLINE
                            | Flags::UNDERCURL
                            | Flags::STRIKEOUT,
                    ))
        });

        if let Some(last_col) = last_visible_col {
            let mut seg_start: Option<usize> = None;
            let mut seg_text = String::with_capacity(last_col + 1);
            let mut seg_runs: Vec<TextRun> = Vec::with_capacity(8);

            let flush = |seg_start: &mut Option<usize>,
                         seg_text: &mut String,
                         seg_runs: &mut Vec<TextRun>,
                         out: &mut Vec<(f32, ShapedLine)>| {
                if let Some(start_col) = seg_start.take()
                    && !seg_text.is_empty()
                {
                    let shaped = window.text_system().shape_line(
                        SharedString::from(std::mem::take(seg_text)),
                        font_size,
                        seg_runs,
                        Some(cell_width),
                    );
                    let x_off = snap_to_device_pixel(cw_f32 * (start_col as f32), scale);
                    out.push((x_off, shaped));
                }
                seg_text.clear();
                seg_runs.clear();
            };

            for (col_idx, cell) in row.cells.iter().enumerate().take(last_col + 1) {
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let plain_space = cell.c == ' '
                    && cell.zerowidth.is_none()
                    && !cell.flags.intersects(
                        Flags::UNDERLINE
                            | Flags::DOUBLE_UNDERLINE
                            | Flags::UNDERCURL
                            | Flags::STRIKEOUT,
                    );
                if seg_start.is_none() && plain_space {
                    continue;
                }

                let fg = if solid_block_cursor_col == Some(col_idx) {
                    legible_on(
                        self.theme.cursor_color,
                        rgb_hex(0x0B0D10),
                        rgb_hex(0xF8FAFC),
                    )
                } else if cell.flags.contains(Flags::INVERSE) {
                    self.theme
                        .resolve_color(cell.bg, cell.flags, true)
                        .unwrap_or(self.theme.term_bg)
                } else {
                    self.theme
                        .resolve_color(cell.fg, cell.flags, true)
                        .unwrap_or(self.theme.term_fg)
                };

                // Procedural disjoint quad sprites for box-drawing, blocks, and sextants (#8).
                if is_procedural_sprite(cell.c)
                    && cell.zerowidth.is_none()
                    && !cell.flags.contains(Flags::WIDE_CHAR)
                {
                    flush(&mut seg_start, &mut seg_text, &mut seg_runs, &mut text_segments);
                    let quads = sprite_quads(
                        cell.c,
                        cw_f32 * (col_idx as f32),
                        0.0,
                        cw_f32,
                        lh_f32,
                        scale,
                        fg,
                    );
                    for (qbounds, qcolor) in quads {
                        sprite_quads_out.push((
                            f32::from(qbounds.origin.x),
                            f32::from(qbounds.origin.y),
                            f32::from(qbounds.size.width),
                            f32::from(qbounds.size.height),
                            qcolor,
                        ));
                    }
                    continue;
                }

                let variant_idx = usize::from(cell.flags.contains(Flags::BOLD))
                    | (usize::from(cell.flags.contains(Flags::ITALIC)) << 1);
                let run_font = &font_variants[variant_idx];

                let underline = cell
                    .flags
                    .intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE | Flags::UNDERCURL)
                    .then(|| UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(fg),
                        wavy: cell.flags.contains(Flags::UNDERCURL),
                    });
                let strikethrough = cell.flags.contains(Flags::STRIKEOUT).then(|| {
                    StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(fg),
                    }
                });

                if cell.flags.contains(Flags::WIDE_CHAR) || cell.zerowidth.is_some() {
                    flush(&mut seg_start, &mut seg_text, &mut seg_runs, &mut text_segments);
                    let mut grapheme = String::new();
                    grapheme.push(cell.c);
                    if let Some(zw) = &cell.zerowidth {
                        for &ch in zw {
                            grapheme.push(ch);
                        }
                    }
                    let run = TextRun {
                        len: grapheme.len(),
                        font: run_font.clone(),
                        color: fg,
                        background_color: None,
                        underline,
                        strikethrough,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(grapheme),
                        font_size,
                        &[run],
                        None,
                    );
                    let x_off = snap_to_device_pixel(cw_f32 * (col_idx as f32), scale);
                    text_segments.push((x_off, shaped));
                } else {
                    if seg_start.is_none() {
                        seg_start = Some(col_idx);
                    }
                    let mut buf = [0u8; 4];
                    let s = cell.c.encode_utf8(&mut buf);
                    seg_text.push_str(s);
                    let merged = if let Some(last) = seg_runs.last_mut()
                        && last.font == *run_font
                        && last.color == fg
                        && last.underline == underline
                        && last.strikethrough == strikethrough
                    {
                        last.len += s.len();
                        true
                    } else {
                        false
                    };
                    if !merged {
                        seg_runs.push(TextRun {
                            len: s.len(),
                            font: run_font.clone(),
                            color: fg,
                            background_color: None,
                            underline,
                            strikethrough,
                        });
                    }
                }
            }
            flush(&mut seg_start, &mut seg_text, &mut seg_runs, &mut text_segments);
        }

        let _ = row_idx;
        CachedRow {
            abs_line: row.abs_line,
            stamp,
            had_solid_block_cursor: solid_block_cursor_col.is_some(),
            bg_quads,
            sprite_quads: sprite_quads_out,
            text_segments,
        }
    }
}

pub struct TerminalPrepaint {
    hitbox: Hitbox,
    content_origin: Point<Pixels>,
    rows: Vec<Arc<CachedRow>>,
    cursor_quad: Option<(Bounds<Pixels>, Hsla, bool)>,
    link_underline_quad: Option<(Bounds<Pixels>, Hsla)>,
    scrollbar_thumb: Option<(Bounds<Pixels>, Hsla, Pixels)>,
    marked_text_line: Option<(Point<Pixels>, ShapedLine, Bounds<Pixels>)>,
    line_height: Pixels,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        Some(self.source_location)
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let cpu_start_ns = thread_cpu_ns();
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let scale = window.scale_factor().max(1.0);

        let font_size = self.theme.font_size;
        let line_height = px(snap_to_device_pixel(
            (f32::from(font_size) * self.theme.line_height_multiplier).round(),
            scale,
        ));
        let base_font = Font {
            family: self.theme.font_family.clone(),
            ..Font::default()
        };
        let font_variants = [
            base_font.clone(),
            Font {
                weight: FontWeight::SEMIBOLD,
                ..base_font.clone()
            },
            Font {
                style: FontStyle::Italic,
                ..base_font.clone()
            },
            Font {
                weight: FontWeight::SEMIBOLD,
                style: FontStyle::Italic,
                ..base_font
            },
        ];

        let cell_width = {
            let cw_key = (self.theme.font_family.clone(), f32::from(font_size).to_bits());
            let mut cache = self.prepaint_cache.lock();
            if cache.cell_width_key.as_ref() == Some(&cw_key) {
                cache.cell_width
            } else {
                let measure_run = TextRun {
                    len: 1,
                    font: font_variants[0].clone(),
                    color: self.theme.term_fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped_m = window
                    .text_system()
                    .shape_line("M".into(), font_size, &[measure_run], None);
                let cw = shaped_m.width.max(px(6.0));
                cache.cell_width_key = Some(cw_key);
                cache.cell_width = cw;
                cw
            }
        };

        let pad_x = self.theme.pane_padding;
        let pad_y = self.theme.pane_padding_y;
        let clear = px(self.overlay.top_clearance_px);
        let top_pad = if self.overlay.top_clearance_px > 0.0 && bounds.origin.y < clear {
            pad_y.max(clear - bounds.origin.y)
        } else {
            pad_y
        };
        // Pixel-snap content origin so every monospace column shares identical subpixel phase (#8).
        let content_origin = point(
            px(snap_to_device_pixel(f32::from(bounds.origin.x + pad_x), scale)),
            px(snap_to_device_pixel(f32::from(bounds.origin.y + top_pad), scale)),
        );
        let content_w = (bounds.size.width - pad_x * 2.0).max(cell_width * 2.0);
        let content_h = (bounds.size.height - top_pad - pad_y).max(line_height);
        let cols = ((f32::from(content_w) / f32::from(cell_width)).floor() as usize).max(2);
        let rows = ((f32::from(content_h) / f32::from(line_height)).floor() as usize).max(1);

        // Idle-prompt resize debounce (#2/#4): delay SIGWINCH at idle shell prompts while
        // keeping active TUIs and full-screen programs instantaneously resized.
        if !DEFER_PTY_RESIZE.load(Ordering::Relaxed) {
            let next_dims = (
                cols as u16,
                rows as u16,
                f32::from(cell_width).round() as u16,
                f32::from(line_height).round() as u16,
            );
            let dims_changed = {
                let mut cache = self.prepaint_cache.lock();
                if cache.last_resize_dims != Some(next_dims) {
                    cache.last_resize_dims = Some(next_dims);
                    true
                } else {
                    false
                }
            };
            if dims_changed {
                if self.engine.is_at_idle_prompt() {
                    self.engine.resize_with_pty_notify(
                        next_dims.0,
                        next_dims.1,
                        next_dims.2,
                        next_dims.3,
                        false,
                    );
                    let view = self.view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |v, cx| {
                            v.schedule_debounced_pty_resize(
                                next_dims.0,
                                next_dims.1,
                                next_dims.2,
                                next_dims.3,
                                cx,
                            );
                        });
                    });
                } else {
                    self.engine.resize_with_pty_notify(
                        next_dims.0,
                        next_dims.1,
                        next_dims.2,
                        next_dims.3,
                        true,
                    );
                    let view = self.view.clone();
                    cx.defer(move |cx| {
                        view.update(cx, |v, _| {
                            v.cancel_debounced_pty_resize();
                        });
                    });
                }
            }
        }

        let has_marked = self
            .overlay
            .marked_text
            .as_ref()
            .is_some_and(|t| !t.is_empty());
        let solid_block_cursor_allowed =
            !has_marked && self.overlay.is_focused && self.overlay.cursor_blink_on;

        let layout_key = RowCacheLayoutKey {
            cols,
            font_family: self.theme.font_family.clone(),
            font_size: f32::from(font_size).to_bits(),
            line_height_bits: f32::from(line_height).to_bits(),
            cell_width_bits: f32::from(cell_width).to_bits(),
            scale_bits: scale.to_bits(),
            theme_sig: terminal_theme_sig(&self.theme),
        };
        let snapshot_key = SnapshotFastKey {
            grid_revision: self.engine.grid_revision(),
            search_rev: self.overlay.search_rev,
            cols,
            rows,
            solid_block_cursor_allowed,
        };

        // Fast path: if grid revision, layout, theme, and cursor-inversion state are unchanged,
        // skip `engine.snapshot(...)` and lift every cached row directly.
        let fast_hit = {
            let cache = self.prepaint_cache.lock();
            if cache.layout_key.as_ref() == Some(&layout_key)
                && let (Some(prev_snap_key), Some(meta)) =
                    (&cache.snapshot_key, cache.snapshot_meta)
            {
                let snap_matches = prev_snap_key == &snapshot_key
                    || (!matches!(meta.cursor.shape, CursorShape::Block)
                        && prev_snap_key.grid_revision == snapshot_key.grid_revision
                        && prev_snap_key.search_rev == snapshot_key.search_rev
                        && prev_snap_key.cols == snapshot_key.cols
                        && prev_snap_key.rows == snapshot_key.rows);
                if snap_matches
                    && cache.cached_rows.len() == meta.rows
                    && cache.cached_rows.iter().all(Option::is_some)
                {
                    let rows_out: Vec<Arc<CachedRow>> = cache
                        .cached_rows
                        .iter()
                        .filter_map(|r| r.as_ref().map(Arc::clone))
                        .collect();
                    Some((meta, rows_out))
                } else {
                    None
                }
            } else {
                None
            }
        };

        let (meta, paint_rows, row_hits, row_misses, full_rebuild) = if let Some((meta, rows_out)) =
            fast_hit
        {
            let hits = rows_out.len() as u64;
            (meta, rows_out, hits, 0u64, false)
        } else {
            let active_match = if self.overlay.search_matches.is_empty() {
                None
            } else {
                Some(
                    self.overlay
                        .active_match_idx
                        .min(self.overlay.search_matches.len() - 1),
                )
            };
            let snap: TerminalSnapshot = self
                .engine
                .snapshot(&self.overlay.search_matches, active_match);

            let cursor_drawn_here = snap.cursor.visible
                && snap.cursor.shape != CursorShape::Hidden
                && !has_marked
                && (self.overlay.cursor_blink_on || !self.overlay.is_focused);
            let solid_block_cursor_pos = if cursor_drawn_here
                && self.overlay.is_focused
                && matches!(snap.cursor.shape, CursorShape::Block)
            {
                Some((snap.cursor.row, snap.cursor.col))
            } else {
                None
            };

            // Compute effective stamps once so `align_rows` and cache checks match cleanly.
            let target_ids: Vec<(i64, u64)> = snap
                .grid
                .iter()
                .map(|r| (r.abs_line, effective_row_stamp(r)))
                .collect();

            // Take cached rows out of the mutex while shaping misses so the lock is never
            // held across text shaping.
            let (mut cached_rows, invalidated_all) = {
                let mut cache = self.prepaint_cache.lock();
                if cache.layout_key.as_ref() != Some(&layout_key) {
                    cache.cached_rows.clear();
                    (Vec::new(), true)
                } else {
                    (std::mem::take(&mut cache.cached_rows), false)
                }
            };

            if !invalidated_all {
                align_rows(&mut cached_rows, |r: &Arc<CachedRow>| (r.abs_line, r.stamp), &target_ids);
            } else {
                cached_rows.resize_with(snap.grid.len(), || None);
            }

            let mut hits = 0u64;
            let mut misses = 0u64;
            let mut rows_out: Vec<Arc<CachedRow>> = Vec::with_capacity(snap.grid.len());

            for (row_idx, row) in snap.grid.iter().enumerate() {
                let (abs_line, stamp) = target_ids[row_idx];
                let row_cursor_col = match solid_block_cursor_pos {
                    Some((cr, cc)) if cr == row_idx => Some(cc),
                    _ => None,
                };
                let row_contains_solid_block_cursor = row_cursor_col.is_some();

                let reusable = cached_rows.get(row_idx).and_then(|slot| {
                    let existing = slot.as_ref()?;
                    if existing.abs_line == abs_line
                        && existing.stamp == stamp
                        && !row_contains_solid_block_cursor
                        && !existing.had_solid_block_cursor
                    {
                        Some(Arc::clone(existing))
                    } else {
                        None
                    }
                });

                if let Some(cached) = reusable {
                    hits += 1;
                    rows_out.push(cached);
                } else {
                    misses += 1;
                    let built = Arc::new(self.build_cached_row(
                        row_idx,
                        row,
                        stamp,
                        row_cursor_col,
                        cell_width,
                        line_height,
                        font_size,
                        &font_variants,
                        scale,
                        window,
                    ));
                    if row_idx < cached_rows.len() {
                        cached_rows[row_idx] = Some(Arc::clone(&built));
                    } else {
                        cached_rows.push(Some(Arc::clone(&built)));
                    }
                    rows_out.push(built);
                }
            }

            let meta = SnapshotMeta {
                rows: snap.rows,
                history_size: snap.history_size,
                display_offset: snap.display_offset,
                cursor: snap.cursor,
            };

            let mut cache = self.prepaint_cache.lock();
            cache.layout_key = Some(layout_key);
            cache.snapshot_key = Some(snapshot_key);
            cache.snapshot_meta = Some(meta);
            cache.cached_rows = cached_rows;

            (meta, rows_out, hits, misses, invalidated_all)
        };

        let sprite_quads_drawn: u64 = paint_rows
            .iter()
            .map(|r| r.sprite_quads.len() as u64)
            .sum();

        {
            let mut m = self.metrics.lock();
            m.content_origin = content_origin;
            m.content_size = size(content_w, content_h);
            m.pane_origin = bounds.origin;
            m.pane_size = bounds.size;
            m.cell_width = cell_width;
            m.line_height = line_height;
            m.cols = cols;
            m.rows = rows;
            m.history_size = meta.history_size;
            m.display_offset = meta.display_offset;
        }

        let cw_f32 = f32::from(cell_width);
        let cursor_drawn = meta.cursor.visible
            && meta.cursor.shape != CursorShape::Hidden
            && !has_marked
            && (self.overlay.cursor_blink_on || !self.overlay.is_focused);

        let cursor_quad = if cursor_drawn {
            let cx_pos =
                content_origin.x + px(snap_to_device_pixel(cw_f32 * (meta.cursor.col as f32), scale));
            let cy_pos = content_origin.y + line_height * (meta.cursor.row as f32);
            let hollow = !self.overlay.is_focused || meta.cursor.shape == CursorShape::HollowBlock;
            let cbounds = if hollow {
                Bounds::new(point(cx_pos, cy_pos), size(cell_width, line_height))
            } else {
                match meta.cursor.shape {
                    CursorShape::Beam => Bounds::new(
                        point(cx_pos, cy_pos + px(1.0)),
                        size(px(2.0), (line_height - px(2.0)).max(px(4.0))),
                    ),
                    CursorShape::Underline => Bounds::new(
                        point(cx_pos, cy_pos + line_height - px(2.0)),
                        size(cell_width, px(2.0)),
                    ),
                    CursorShape::Block | CursorShape::HollowBlock => {
                        Bounds::new(point(cx_pos, cy_pos), size(cell_width, line_height))
                    }
                    CursorShape::Hidden => unreachable!(),
                }
            };
            Some((cbounds, self.theme.cursor_color, hollow))
        } else {
            None
        };

        let marked_text_line = self
            .overlay
            .marked_text
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|text| {
                let origin = point(
                    content_origin.x
                        + px(snap_to_device_pixel(cw_f32 * (meta.cursor.col as f32), scale)),
                    content_origin.y + line_height * (meta.cursor.row as f32),
                );
                let run = TextRun {
                    len: text.len(),
                    font: font_variants[0].clone(),
                    color: self.theme.term_fg,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.5),
                        color: Some(self.theme.cursor_color),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(text.clone(), font_size, &[run], None);
                let bg_bounds =
                    Bounds::new(origin, size(shaped.width.max(cell_width), line_height));
                (origin, shaped, bg_bounds)
            });

        let link_underline_quad = self.overlay.hovered_link.as_ref().and_then(|(row, span)| {
            if *row >= meta.rows || span.start >= span.end {
                return None;
            }
            let x0 = snap_to_device_pixel(cw_f32 * (span.start as f32), scale);
            let x1 = snap_to_device_pixel(cw_f32 * (span.end as f32), scale);
            let x = content_origin.x + px(x0);
            let w = px((x1 - x0).max(1.0));
            let y = content_origin.y + line_height * (*row as f32 + 1.0) - px(2.0);
            Some((Bounds::new(point(x, y), size(w, px(1.5))), self.theme.accent))
        });

        let show_scrollbar = meta.history_size > 0
            && match self.overlay.scrollbar_visibility {
                ScrollbarVisibility::Never => false,
                ScrollbarVisibility::Always => true,
                ScrollbarVisibility::Automatic => {
                    meta.display_offset > 0
                        || self.overlay.scrollbar_hovered
                        || self.overlay.dragging_scrollbar
                }
            };
        let scrollbar_thumb = if show_scrollbar {
            let total_lines = (meta.history_size + meta.rows).max(1) as f32;
            let track_h = (f32::from(bounds.size.height) - 12.0).max(24.0);
            let thumb_h = ((meta.rows as f32 / total_lines) * track_h).clamp(24.0, track_h);
            let max_travel = (track_h - thumb_h).max(0.0);
            // display_offset == 0 is at the bottom of the track; display_offset == history_size is top
            let ratio_from_top =
                1.0 - (meta.display_offset as f32 / meta.history_size.max(1) as f32);
            let thumb_y =
                f32::from(bounds.origin.y) + 6.0 + max_travel * ratio_from_top.clamp(0.0, 1.0);
            let active = self.overlay.scrollbar_hovered || self.overlay.dragging_scrollbar;
            let thumb_w = if active { 7.0 } else { 4.5 };
            let thumb_x = f32::from(bounds.origin.x + bounds.size.width) - thumb_w - 3.5;
            let color = self
                .theme
                .text_muted
                .opacity(if self.overlay.dragging_scrollbar {
                    0.65
                } else if self.overlay.scrollbar_hovered {
                    0.48
                } else {
                    0.28
                });
            Some((
                Bounds::new(
                    point(px(thumb_x), px(thumb_y)),
                    size(px(thumb_w), px(thumb_h)),
                ),
                color,
                px(thumb_w * 0.5),
            ))
        } else {
            None
        };

        let cpu_ns = thread_cpu_ns().saturating_sub(cpu_start_ns);
        self.prepaint_cache.lock().telemetry.record_prepaint(
            row_hits,
            row_misses,
            full_rebuild,
            sprite_quads_drawn,
            cpu_ns,
        );

        TerminalPrepaint {
            hitbox,
            content_origin,
            rows: paint_rows,
            cursor_quad,
            link_underline_quad,
            scrollbar_thumb,
            marked_text_line,
            line_height,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &self.focus_handle,
            TerminalInputHandler {
                inner: ElementInputHandler::new(bounds, self.view.clone()),
            },
            cx,
        );
        window.set_cursor_style(
            if prepaint.link_underline_quad.is_some() {
                CursorStyle::PointingHand
            } else if self.overlay.scrollbar_hovered || self.overlay.dragging_scrollbar {
                CursorStyle::Arrow
            } else {
                CursorStyle::IBeam
            },
            &prepaint.hitbox,
        );
        let origin_x = f32::from(prepaint.content_origin.x);
        let origin_y = f32::from(prepaint.content_origin.y);
        let lh = f32::from(prepaint.line_height);

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // 1. Background quads lifted by row_y at paint time.
            for (row_idx, row) in prepaint.rows.iter().enumerate() {
                if row.bg_quads.is_empty() {
                    continue;
                }
                let row_y = px(origin_y + lh * (row_idx as f32));
                for &(x_off, width, color) in &row.bg_quads {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(origin_x + x_off), row_y),
                            size(px(width), prepaint.line_height),
                        ),
                        color,
                    ));
                }
            }

            // 2. Cursor quad (under text/sprites so solid-block contrast remains legible).
            if let Some((cbounds, color, hollow)) = prepaint.cursor_quad {
                if hollow {
                    window.paint_quad(quad(
                        cbounds,
                        Corners::all(px(1.5)),
                        Hsla::transparent_black(),
                        Edges::all(px(1.25)),
                        color.opacity(0.80),
                        BorderStyle::Solid,
                    ));
                } else {
                    window.paint_quad(quad(
                        cbounds,
                        Corners::all(px(1.5)),
                        color,
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
            }

            // 3. Procedural box/block/sextant sprite quads lifted by (origin_x, row_y).
            for (row_idx, row) in prepaint.rows.iter().enumerate() {
                if row.sprite_quads.is_empty() {
                    continue;
                }
                let row_y = origin_y + lh * (row_idx as f32);
                for &(dx, dy, w, h, color) in &row.sprite_quads {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(px(origin_x + dx), px(row_y + dy)),
                            size(px(w), px(h)),
                        ),
                        color,
                    ));
                }
            }

            // 4. Shaped text segments with Y-only vertical lifting.
            for (row_idx, row) in prepaint.rows.iter().enumerate() {
                if row.text_segments.is_empty() {
                    continue;
                }
                let row_y = px(origin_y + lh * (row_idx as f32));
                for (x_off, line) in &row.text_segments {
                    let _ = line.paint(
                        point(px(origin_x + *x_off), row_y),
                        prepaint.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }

            if let Some((lbounds, lcolor)) = prepaint.link_underline_quad {
                window.paint_quad(fill(lbounds, lcolor));
            }

            if let Some((sbounds, scolor, srad)) = prepaint.scrollbar_thumb {
                window.paint_quad(quad(
                    sbounds,
                    Corners::all(srad),
                    scolor,
                    Edges::default(),
                    Hsla::transparent_black(),
                    BorderStyle::Solid,
                ));
            }

            if let Some((origin, line, bg_bounds)) = &prepaint.marked_text_line {
                window.paint_quad(fill(*bg_bounds, self.theme.term_bg));
                let _ = line.paint(
                    *origin,
                    prepaint.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_rows_rotates_left_in_place_on_scroll_down() {
        let mut cached: Vec<Option<(i64, u64)>> =
            (0..5).map(|i| Some((100 + i, 1000 + i as u64))).collect();
        // Scrolled down 2 lines: old rows 2,3,4 shift to indices 0,1,2; new rows at 3,4.
        let targets = vec![
            (102, 1002),
            (103, 1003),
            (104, 1004),
            (105, 1005),
            (106, 1006),
        ];
        let delta = align_rows(&mut cached, |&r| r, &targets);
        assert_eq!(delta, 2);
        assert_eq!(cached[0], Some((102, 1002)));
        assert_eq!(cached[1], Some((103, 1003)));
        assert_eq!(cached[2], Some((104, 1004)));
        assert_eq!(cached[3], None);
        assert_eq!(cached[4], None);
    }

    #[test]
    fn align_rows_rotates_right_in_place_on_scroll_up() {
        let mut cached: Vec<Option<(i64, u64)>> =
            (0..5).map(|i| Some((100 + i, 1000 + i as u64))).collect();
        // Scrolled up 2 lines into scrollback: old rows 0,1,2 shift to indices 2,3,4.
        let targets = vec![
            (98, 998),
            (99, 999),
            (100, 1000),
            (101, 1001),
            (102, 1002),
        ];
        let delta = align_rows(&mut cached, |&r| r, &targets);
        assert_eq!(delta, -2);
        assert_eq!(cached[0], None);
        assert_eq!(cached[1], None);
        assert_eq!(cached[2], Some((100, 1000)));
        assert_eq!(cached[3], Some((101, 1001)));
        assert_eq!(cached[4], Some((102, 1002)));
    }

    #[test]
    fn align_rows_prefers_scroll_region_majority_over_pinned_status_line() {
        let mut cached: Vec<Option<(i64, u64)>> = vec![
            Some((10, 10)),
            Some((11, 11)),
            Some((12, 12)),
            Some((13, 13)),
            Some((999, 999)), // pinned status bar
        ];
        let targets = vec![
            (11, 11),
            (12, 12),
            (13, 13),
            (14, 14),
            (999, 999), // stays at row 4
        ];
        let delta = align_rows(&mut cached, |&r| r, &targets);
        assert_eq!(delta, 1);
        assert_eq!(cached[0], Some((11, 11)));
        assert_eq!(cached[1], Some((12, 12)));
        assert_eq!(cached[2], Some((13, 13)));
    }

    #[test]
    fn align_rows_preserves_rows_across_height_change() {
        let mut cached: Vec<Option<(i64, u64)>> =
            (0..4).map(|i| Some((10 + i, 20 + i as u64))).collect();
        let targets = vec![(10, 20), (11, 21), (12, 22), (13, 23), (14, 24), (15, 25)];
        let delta = align_rows(&mut cached, |&r| r, &targets);
        assert_eq!(delta, 0);
        assert_eq!(cached.len(), 6);
        assert_eq!(cached[0], Some((10, 20)));
        assert_eq!(cached[3], Some((13, 23)));
        assert_eq!(cached[4], None);
        assert_eq!(cached[5], None);
    }
}
