use crate::terminal_pane::TerminalPaneView;
use crate::theme::{ThemeTokens, legible_on, rgb_hex};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::CursorShape;
use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, CursorStyle, Edges, Element, ElementId,
    ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InputHandler, InspectorElementId, LayoutId, Pixels, Point, ShapedLine,
    SharedString, Size, StrikethroughStyle, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, fill, point, px, quad, relative, size,
};
use parking_lot::Mutex;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::panic::Location;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use term_core::{RenderCursor, ScrollbarVisibility, SearchMatch, TerminalEngine, TerminalSnapshot};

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct TerminalPrepaintKey {
    grid_revision: u64,
    origin_x: u32,
    origin_y: u32,
    width: u32,
    height: u32,
    top_clearance: u32,
    font_family: SharedString,
    font_size: u32,
    line_height_mult: u32,
    pad_x: u32,
    pad_y: u32,
    theme_sig: u64,
    solid_block_cursor_allowed: bool,
    search_rev: u64,
}

struct CachedTerminalGrid {
    cell_width: Pixels,
    rows: usize,
    history_size: usize,
    display_offset: usize,
    cursor: RenderCursor,
    bg_quads: Vec<(Bounds<Pixels>, Hsla)>,
    text_segments: Vec<PositionedText>,
}

#[derive(Default)]
pub struct TerminalPrepaintCache {
    cell_width_key: Option<(SharedString, u32)>,
    cell_width: Pixels,
    grid_key: Option<TerminalPrepaintKey>,
    grid: Option<Arc<CachedTerminalGrid>>,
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
}

struct PositionedText {
    origin: Point<Pixels>,
    line: ShapedLine,
}

pub struct TerminalPrepaint {
    hitbox: Hitbox,
    cached_grid: Arc<CachedTerminalGrid>,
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
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        let font_size = self.theme.font_size;
        let line_height = px((f32::from(font_size) * self.theme.line_height_multiplier).round());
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
        let content_origin = point(bounds.origin.x + pad_x, bounds.origin.y + top_pad);
        let content_w = (bounds.size.width - pad_x * 2.0).max(cell_width * 2.0);
        let content_h = (bounds.size.height - top_pad - pad_y).max(line_height);
        let cols = ((f32::from(content_w) / f32::from(cell_width)).floor() as usize).max(2);
        let rows = ((f32::from(content_h) / f32::from(line_height)).floor() as usize).max(1);

        if !DEFER_PTY_RESIZE.load(Ordering::Relaxed) {
            self.engine.resize(
                cols as u16,
                rows as u16,
                f32::from(cell_width).round() as u16,
                f32::from(line_height).round() as u16,
            );
        }

        let has_marked = self
            .overlay
            .marked_text
            .as_ref()
            .is_some_and(|t| !t.is_empty());
        let solid_block_cursor_allowed =
            !has_marked && self.overlay.is_focused && self.overlay.cursor_blink_on;
        let grid_key = TerminalPrepaintKey {
            grid_revision: self.engine.grid_revision(),
            origin_x: f32::from(bounds.origin.x).to_bits(),
            origin_y: f32::from(bounds.origin.y).to_bits(),
            width: f32::from(bounds.size.width).to_bits(),
            height: f32::from(bounds.size.height).to_bits(),
            top_clearance: self.overlay.top_clearance_px.to_bits(),
            font_family: self.theme.font_family.clone(),
            font_size: f32::from(font_size).to_bits(),
            line_height_mult: self.theme.line_height_multiplier.to_bits(),
            pad_x: f32::from(pad_x).to_bits(),
            pad_y: f32::from(pad_y).to_bits(),
            theme_sig: terminal_theme_sig(&self.theme),
            solid_block_cursor_allowed,
            search_rev: self.overlay.search_rev,
        };

        let cached_hit = {
            let cache = self.prepaint_cache.lock();
            match (&cache.grid_key, &cache.grid) {
                (Some(prev_key), Some(prev_grid)) => {
                    // For non-Block cursors (Beam / Underline / HollowBlock / Hidden), cursor
                    // blink never inverts any cell's foreground, so ignore `solid_block_cursor_allowed`.
                    let keys_match = prev_key == &grid_key
                        || (!matches!(prev_grid.cursor.shape, CursorShape::Block)
                            && prev_key.grid_revision == grid_key.grid_revision
                            && prev_key.origin_x == grid_key.origin_x
                            && prev_key.origin_y == grid_key.origin_y
                            && prev_key.width == grid_key.width
                            && prev_key.height == grid_key.height
                            && prev_key.top_clearance == grid_key.top_clearance
                            && prev_key.font_family == grid_key.font_family
                            && prev_key.font_size == grid_key.font_size
                            && prev_key.line_height_mult == grid_key.line_height_mult
                            && prev_key.pad_x == grid_key.pad_x
                            && prev_key.pad_y == grid_key.pad_y
                            && prev_key.theme_sig == grid_key.theme_sig
                            && prev_key.search_rev == grid_key.search_rev);
                    keys_match.then(|| Arc::clone(prev_grid))
                }
                _ => None,
            }
        };

        let cached_grid = if let Some(hit) = cached_hit {
            hit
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

            let mut bg_quads: Vec<(Bounds<Pixels>, Hsla)> = Vec::new();
            let mut text_segments: Vec<PositionedText> = Vec::with_capacity(snap.rows * 2);

            for (row_idx, row) in snap.grid.iter().enumerate() {
                let y = content_origin.y + line_height * (row_idx as f32);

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
                                bg_quads.push((
                                    Bounds::new(
                                        point(content_origin.x + cell_width * (*start as f32), y),
                                        size(cell_width * ((*end - *start) as f32), line_height),
                                    ),
                                    *color,
                                ));
                                run_bg = Some((col_idx, col_idx + 1, bg));
                            }
                            None => run_bg = Some((col_idx, col_idx + 1, bg)),
                        }
                    } else if let Some((start, end, color)) = run_bg.take() {
                        bg_quads.push((
                            Bounds::new(
                                point(content_origin.x + cell_width * (start as f32), y),
                                size(cell_width * ((end - start) as f32), line_height),
                            ),
                            color,
                        ));
                    }
                }
                if let Some((start, end, color)) = run_bg.take() {
                    bg_quads.push((
                        Bounds::new(
                            point(content_origin.x + cell_width * (start as f32), y),
                            size(cell_width * ((end - start) as f32), line_height),
                        ),
                        color,
                    ));
                }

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
                let Some(last_col) = last_visible_col else {
                    continue;
                };

                let mut seg_start: Option<usize> = None;
                let mut seg_text = String::with_capacity(last_col + 1);
                let mut seg_runs: Vec<TextRun> = Vec::with_capacity(8);

                let flush = |seg_start: &mut Option<usize>,
                             seg_text: &mut String,
                             seg_runs: &mut Vec<TextRun>,
                             out: &mut Vec<PositionedText>| {
                    if let Some(start_col) = seg_start.take()
                        && !seg_text.is_empty()
                    {
                        let shaped = window.text_system().shape_line(
                            SharedString::from(std::mem::take(seg_text)),
                            font_size,
                            seg_runs,
                            Some(cell_width),
                        );
                        out.push(PositionedText {
                            origin: point(content_origin.x + cell_width * (start_col as f32), y),
                            line: shaped,
                        });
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

                    let fg = if solid_block_cursor_pos == Some((row_idx, col_idx)) {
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
                        text_segments.push(PositionedText {
                            origin: point(content_origin.x + cell_width * (col_idx as f32), y),
                            line: shaped,
                        });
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

            let built = Arc::new(CachedTerminalGrid {
                cell_width,
                rows: snap.rows,
                history_size: snap.history_size,
                display_offset: snap.display_offset,
                cursor: snap.cursor,
                bg_quads,
                text_segments,
            });
            let mut cache = self.prepaint_cache.lock();
            cache.grid_key = Some(grid_key);
            cache.grid = Some(Arc::clone(&built));
            built
        };

        {
            let mut m = self.metrics.lock();
            m.content_origin = content_origin;
            m.content_size = size(content_w, content_h);
            m.pane_origin = bounds.origin;
            m.pane_size = bounds.size;
            m.cell_width = cached_grid.cell_width;
            m.line_height = line_height;
            m.cols = cols;
            m.rows = rows;
            m.history_size = cached_grid.history_size;
            m.display_offset = cached_grid.display_offset;
        }

        let cursor_drawn = cached_grid.cursor.visible
            && cached_grid.cursor.shape != CursorShape::Hidden
            && !has_marked
            && (self.overlay.cursor_blink_on || !self.overlay.is_focused);

        let cursor_quad = if cursor_drawn {
            let cx_pos = content_origin.x + cell_width * (cached_grid.cursor.col as f32);
            let cy_pos = content_origin.y + line_height * (cached_grid.cursor.row as f32);
            let hollow =
                !self.overlay.is_focused || cached_grid.cursor.shape == CursorShape::HollowBlock;
            let cbounds = if hollow {
                Bounds::new(point(cx_pos, cy_pos), size(cell_width, line_height))
            } else {
                match cached_grid.cursor.shape {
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
                    content_origin.x + cell_width * (cached_grid.cursor.col as f32),
                    content_origin.y + line_height * (cached_grid.cursor.row as f32),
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
                let bg_bounds = Bounds::new(origin, size(shaped.width.max(cell_width), line_height));
                (origin, shaped, bg_bounds)
            });

        let link_underline_quad = self.overlay.hovered_link.as_ref().and_then(|(row, span)| {
            if *row >= cached_grid.rows || span.start >= span.end {
                return None;
            }
            let x = content_origin.x + cell_width * (span.start as f32);
            let w = cell_width * ((span.end - span.start) as f32);
            let y = content_origin.y + line_height * (*row as f32 + 1.0) - px(2.0);
            Some((Bounds::new(point(x, y), size(w, px(1.5))), self.theme.accent))
        });

        let show_scrollbar = cached_grid.history_size > 0
            && match self.overlay.scrollbar_visibility {
                ScrollbarVisibility::Never => false,
                ScrollbarVisibility::Always => true,
                ScrollbarVisibility::Automatic => {
                    cached_grid.display_offset > 0
                        || self.overlay.scrollbar_hovered
                        || self.overlay.dragging_scrollbar
                }
            };
        let scrollbar_thumb = if show_scrollbar {
            let total_lines = (cached_grid.history_size + cached_grid.rows).max(1) as f32;
            let track_h = (f32::from(bounds.size.height) - 12.0).max(24.0);
            let thumb_h = ((cached_grid.rows as f32 / total_lines) * track_h).clamp(24.0, track_h);
            let max_travel = (track_h - thumb_h).max(0.0);
            // display_offset == 0 is at the bottom of the track; display_offset == history_size is top
            let ratio_from_top =
                1.0 - (cached_grid.display_offset as f32 / cached_grid.history_size.max(1) as f32);
            let thumb_y = f32::from(bounds.origin.y) + 6.0 + max_travel * ratio_from_top.clamp(0.0, 1.0);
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
                Bounds::new(point(px(thumb_x), px(thumb_y)), size(px(thumb_w), px(thumb_h))),
                color,
                px(thumb_w * 0.5),
            ))
        } else {
            None
        };

        TerminalPrepaint {
            hitbox,
            cached_grid,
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
        window.with_content_mask(
            Some(ContentMask { bounds }),
            |window| {
                for &(qbounds, color) in &prepaint.cached_grid.bg_quads {
                    window.paint_quad(fill(qbounds, color));
                }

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

                for seg in &prepaint.cached_grid.text_segments {
                    let _ = seg.line.paint(
                        seg.origin,
                        prepaint.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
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
            },
        );
    }
}
