use crate::terminal_view::TerminalView;
use crate::theme::ThemeTokens;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::CursorShape;
use bezel::theme::Theme as BezelTheme;
use gpui::{
    App, Bounds, ContentMask, Corners, CursorStyle, Edges, Element, ElementId, ElementInputHandler,
    Entity, FocusHandle, Font, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior,
    Hsla, InputHandler, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ShapedLine, SharedString, Size,
    StrikethroughStyle, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, fill,
    point, px, quad, relative, size,
};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::ops::Range;
use std::panic::Location;
use std::sync::Arc;
use term_core::{SearchMatch, TerminalEngine, TerminalSnapshot};

#[derive(Debug, Clone, Copy)]
pub struct PaneMetrics {
    pub content_origin: Point<Pixels>,
    pub content_size: Size<Pixels>,
    pub pane_right_x: Pixels,
    pub cell_width: Pixels,
    pub line_height: Pixels,
    pub cols: usize,
    pub rows: usize,
}

impl Default for PaneMetrics {
    fn default() -> Self {
        Self {
            content_origin: point(px(0.0), px(0.0)),
            content_size: size(px(0.0), px(0.0)),
            pane_right_x: px(0.0),
            cell_width: px(8.0),
            line_height: px(17.0),
            cols: 80,
            rows: 24,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TerminalOverlayProps {
    pub is_focused: bool,
    pub search_matches: Vec<SearchMatch>,
    pub active_match_idx: usize,
    pub marked_text: Option<SharedString>,
    pub dragging_scrollbar: bool,
    pub scrollbar_edge_hovered: bool,
    pub scrollbar_enabled: bool,
    pub find_open: bool,
    pub cursor_blink_on: bool,
    pub hovered_link: Option<(usize, Range<usize>)>,
}

/// Thin wrapper over GPUI's `ElementInputHandler` that disables macOS press-and-hold accent
/// popups inside the terminal so holding navigation keys (e.g. `j`/`k`/`h`/`l` in Vim) repeats cleanly.
struct TerminalInputHandler {
    inner: ElementInputHandler<TerminalView>,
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

pub struct TerminalElement {
    id: ElementId,
    source_location: &'static Location<'static>,
    engine: Arc<TerminalEngine>,
    metrics: Arc<Mutex<PaneMetrics>>,
    theme: ThemeTokens,
    bezel_theme: BezelTheme,
    focus_handle: FocusHandle,
    view: Entity<TerminalView>,
    overlay: TerminalOverlayProps,
}

impl TerminalElement {
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: ElementId,
        engine: Arc<TerminalEngine>,
        metrics: Arc<Mutex<PaneMetrics>>,
        theme: ThemeTokens,
        bezel_theme: BezelTheme,
        focus_handle: FocusHandle,
        view: Entity<TerminalView>,
        overlay: TerminalOverlayProps,
    ) -> Self {
        Self {
            id,
            source_location: Location::caller(),
            engine,
            metrics,
            theme,
            bezel_theme,
            focus_handle,
            view,
            overlay,
        }
    }
}

struct PaintQuad {
    bounds: Bounds<Pixels>,
    color: Hsla,
}

struct PositionedText {
    origin: Point<Pixels>,
    line: ShapedLine,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ScrollbarTick {
    bounds: Bounds<Pixels>,
    active: bool,
}

struct ScrollbarGeometry {
    track_bounds: Bounds<Pixels>,
    thumb_bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    history_size: usize,
    display_offset: usize,
    ticks: Vec<ScrollbarTick>,
}

pub struct TerminalPrepaintState {
    content_bounds: Bounds<Pixels>,
    content_hitbox: Hitbox,
    mouse_reporting_active: bool,
    edge_bg: Option<Hsla>,
    bg_quads: Vec<PaintQuad>,
    text_segments: Vec<PositionedText>,
    cursor_quad: Option<(Bounds<Pixels>, Hsla, bool)>,
    scrollbar: Option<ScrollbarGeometry>,
    line_height: Pixels,
    marked_text_segment: Option<(Bounds<Pixels>, PositionedText)>,
    hovered_link_underline: Option<Bounds<Pixels>>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaintState;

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
        let font_size = self.theme.font_size;
        let line_height = px((f32::from(font_size) * self.theme.line_height_multiplier).ceil());

        // Pre-build the 4 font variants once per frame (avoiding per-cell Font allocations)
        let font_variants = [
            Font {
                family: self.theme.font_family.clone(),
                features: Default::default(),
                fallbacks: None,
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
            },
            Font {
                family: self.theme.font_family.clone(),
                features: Default::default(),
                fallbacks: None,
                weight: FontWeight::BOLD,
                style: FontStyle::Normal,
            },
            Font {
                family: self.theme.font_family.clone(),
                features: Default::default(),
                fallbacks: None,
                weight: FontWeight::NORMAL,
                style: FontStyle::Italic,
            },
            Font {
                family: self.theme.font_family.clone(),
                features: Default::default(),
                fallbacks: None,
                weight: FontWeight::BOLD,
                style: FontStyle::Italic,
            },
        ];

        // Cached font advance measurement via TextSystem instead of shaping a dummy line every frame
        let font_id = window.text_system().resolve_font(&font_variants[0]);
        let cell_width = window
            .text_system()
            .advance(font_id, font_size, 'M')
            .map(|adv| px(f32::from(adv.width).max(5.0)))
            .unwrap_or_else(|_| px((f32::from(font_size) * 0.6).max(5.0)));

        let pad_x = self.theme.pane_padding;
        let pad_y = self.theme.pane_padding_y;
        let content_origin = point(bounds.origin.x + pad_x, bounds.origin.y + pad_y);
        let content_width = px((f32::from(bounds.size.width) - f32::from(pad_x) * 2.0).max(0.0));
        let content_height = px((f32::from(bounds.size.height) - f32::from(pad_y) * 2.0).max(0.0));
        let content_bounds = Bounds::new(content_origin, size(content_width, content_height));

        let cols = ((f32::from(content_width) / f32::from(cell_width)).floor() as usize).max(2);
        let rows = ((f32::from(content_height) / f32::from(line_height)).floor() as usize).max(1);

        let dims_changed = {
            let mut metrics = self.metrics.lock();
            let changed = metrics.cols != cols
                || metrics.rows != rows
                || (f32::from(metrics.cell_width) - f32::from(cell_width)).abs() > 0.25
                || (f32::from(metrics.line_height) - f32::from(line_height)).abs() > 0.25;
            *metrics = PaneMetrics {
                content_origin,
                content_size: size(content_width, content_height),
                pane_right_x: bounds.right(),
                cell_width,
                line_height,
                cols,
                rows,
            };
            changed
        };

        if dims_changed {
            self.engine.resize(
                cols as u16,
                rows as u16,
                f32::from(cell_width).round() as u16,
                f32::from(line_height).round() as u16,
            );
        }

        let search_arg = if self.overlay.search_matches.is_empty() {
            None
        } else {
            Some((
                self.overlay.search_matches.as_slice(),
                self.overlay.active_match_idx,
            ))
        };
        let snap: TerminalSnapshot = self.engine.snapshot(search_arg);

        let has_marked_text = self
            .overlay
            .marked_text
            .as_ref()
            .is_some_and(|s| !s.is_empty());
        let cursor_blink_visible =
            !self.overlay.is_focused || !snap.cursor.blinking || self.overlay.cursor_blink_on;
        let solid_block_cursor_pos = if snap.cursor.visible
            && self.overlay.is_focused
            && cursor_blink_visible
            && !has_marked_text
            && snap.cursor.shape == CursorShape::Block
        {
            Some((snap.cursor.row, snap.cursor.col))
        } else {
            None
        };

        let mut bg_quads = Vec::with_capacity(64);
        let mut text_segments = Vec::with_capacity(snap.rows);

        for (row_idx, row) in snap.rows_data.iter().enumerate() {
            let y = content_origin.y + line_height * (row_idx as f32);

            // 1. Batched background / selection / search quads for this row
            let mut active_bg: Option<(usize, usize, Hsla)> = None;
            for (col_idx, cell) in row.cells.iter().enumerate() {
                let bg_color = if cell.search_active {
                    Some(self.theme.search_active_bg)
                } else if cell.selected {
                    Some(self.theme.selection_bg)
                } else if cell.search_match {
                    Some(self.theme.search_match_bg)
                } else {
                    self.theme.resolve_bg(cell.bg, cell.flags)
                };

                match (active_bg, bg_color) {
                    (Some((start, end, prev_col)), Some(curr_col))
                        if end + 1 == col_idx && prev_col == curr_col =>
                    {
                        active_bg = Some((start, col_idx, prev_col));
                    }
                    (Some((start, end, prev_col)), next) => {
                        bg_quads.push(PaintQuad {
                            bounds: Bounds::new(
                                point(content_origin.x + cell_width * (start as f32), y),
                                size(cell_width * ((end - start + 1) as f32), line_height),
                            ),
                            color: prev_col,
                        });
                        active_bg = next.map(|c| (col_idx, col_idx, c));
                    }
                    (None, Some(curr_col)) => {
                        active_bg = Some((col_idx, col_idx, curr_col));
                    }
                    (None, None) => {}
                }
            }
            if let Some((start, end, prev_col)) = active_bg {
                bg_quads.push(PaintQuad {
                    bounds: Bounds::new(
                        point(content_origin.x + cell_width * (start as f32), y),
                        size(cell_width * ((end - start + 1) as f32), line_height),
                    ),
                    color: prev_col,
                });
            }

            // 2. Contiguous-row text shaping: find last visible cell so trailing blanks are skipped
            // while interior spaces stay in the same shape_line call (~10x fewer shape_line calls!).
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

            let mut seg_start_col: Option<usize> = None;
            let mut seg_text = String::with_capacity(last_col + 1);
            let mut seg_runs: Vec<TextRun> = Vec::with_capacity(8);

            let flush_segment = |seg_start_col: &mut Option<usize>,
                                 seg_text: &mut String,
                                 seg_runs: &mut Vec<TextRun>,
                                 text_segments: &mut Vec<PositionedText>| {
                if let Some(start_col) = seg_start_col.take()
                    && !seg_text.is_empty()
                {
                    let shaped = window.text_system().shape_line(
                        SharedString::from(std::mem::take(seg_text)),
                        font_size,
                        seg_runs,
                        Some(cell_width),
                    );
                    text_segments.push(PositionedText {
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

                let is_plain_space = cell.c == ' '
                    && cell.zerowidth.is_none()
                    && !cell.flags.intersects(
                        Flags::UNDERLINE
                            | Flags::DOUBLE_UNDERLINE
                            | Flags::UNDERCURL
                            | Flags::STRIKEOUT,
                    );

                // Skip leading plain spaces before the first visible glyph on the row
                if seg_start_col.is_none() && is_plain_space {
                    continue;
                }

                // Choose a high-contrast foreground under a focused solid block cursor so light
                // or chromatic cursors always keep the character crisp & readable.
                let fg = if solid_block_cursor_pos == Some((row_idx, col_idx)) {
                    bezel::theme::legible_on(
                        self.theme.cursor_color,
                        self.bezel_theme.solid,
                        self.bezel_theme.on_solid,
                    )
                } else {
                    self.theme.resolve_fg(cell.fg, cell.bg, cell.flags)
                };

                let variant_idx = (usize::from(cell.flags.contains(Flags::BOLD)))
                    | (usize::from(cell.flags.contains(Flags::ITALIC)) << 1);
                let run_font = &font_variants[variant_idx];

                let underline = if cell.flags.intersects(
                    Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE | Flags::UNDERCURL,
                ) {
                    Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(fg),
                        wavy: cell.flags.contains(Flags::UNDERCURL),
                    })
                } else {
                    None
                };
                let strikethrough = if cell.flags.contains(Flags::STRIKEOUT) {
                    Some(StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(fg),
                    })
                } else {
                    None
                };

                if cell.flags.contains(Flags::WIDE_CHAR) || cell.zerowidth.is_some() {
                    flush_segment(
                        &mut seg_start_col,
                        &mut seg_text,
                        &mut seg_runs,
                        &mut text_segments,
                    );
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
                    if seg_start_col.is_none() {
                        seg_start_col = Some(col_idx);
                    }
                    let mut ch_buf = [0u8; 4];
                    let ch_str = cell.c.encode_utf8(&mut ch_buf);
                    seg_text.push_str(ch_str);

                    let merged = if let Some(last) = seg_runs.last_mut()
                        && last.font == *run_font
                        && last.color == fg
                        && last.underline == underline
                        && last.strikethrough == strikethrough
                    {
                        last.len += ch_str.len();
                        true
                    } else {
                        false
                    };
                    if !merged {
                        seg_runs.push(TextRun {
                            len: ch_str.len(),
                            font: run_font.clone(),
                            color: fg,
                            background_color: None,
                            underline,
                            strikethrough,
                        });
                    }
                }
            }

            flush_segment(
                &mut seg_start_col,
                &mut seg_text,
                &mut seg_runs,
                &mut text_segments,
            );
        }

        // 3. Cursor geometry (skip when Hidden, blinked off, or when IME preedit is active)
        let cursor_quad = if snap.cursor.visible
            && snap.cursor.shape != CursorShape::Hidden
            && cursor_blink_visible
            && !has_marked_text
        {
            let cursor_x = content_origin.x + cell_width * (snap.cursor.col as f32);
            let cursor_y = content_origin.y + line_height * (snap.cursor.row as f32);
            let is_hollow = !self.overlay.is_focused || snap.cursor.shape == CursorShape::HollowBlock;
            let cursor_bounds = if is_hollow {
                Bounds::new(point(cursor_x, cursor_y), size(cell_width, line_height))
            } else {
                match snap.cursor.shape {
                    CursorShape::Beam => Bounds::new(
                        point(cursor_x, cursor_y + px(1.0)),
                        size(px(2.0), (line_height - px(2.0)).max(px(4.0))),
                    ),
                    CursorShape::Underline => Bounds::new(
                        point(cursor_x, cursor_y + line_height - px(2.0)),
                        size(cell_width, px(2.0)),
                    ),
                    CursorShape::Block | CursorShape::HollowBlock => {
                        Bounds::new(point(cursor_x, cursor_y), size(cell_width, line_height))
                    }
                    CursorShape::Hidden => unreachable!(),
                }
            };
            Some((cursor_bounds, self.theme.cursor_color, is_hollow))
        } else {
            None
        };

        // 4. IME preedit overlay clamped cleanly inside pane bounds
        let marked_text_segment = self
            .overlay
            .marked_text
            .as_ref()
            .filter(|s| !s.is_empty())
            .map(|text| {
                let run = TextRun {
                    len: text.len(),
                    font: font_variants[0].clone(),
                    color: self.bezel_theme.text,
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.5),
                        color: Some(self.bezel_theme.accent),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(text.clone(), font_size, &[run], None);
                let box_w = shaped.width + px(6.0);
                let raw_x = content_origin.x + cell_width * (snap.cursor.col as f32);
                let clamped_x = raw_x
                    .min(bounds.right() - box_w - px(4.0))
                    .max(bounds.origin.x + px(4.0));
                let cursor_y = content_origin.y + line_height * (snap.cursor.row as f32);
                let bg_bounds = Bounds::new(point(clamped_x, cursor_y), size(box_w, line_height));
                (
                    bg_bounds,
                    PositionedText {
                        origin: point(clamped_x + px(3.0), cursor_y),
                        line: shaped,
                    },
                )
            });

        // 4b. Hovered Cmd+Link underline geometry (crisp 1.5px accent bar beneath grid columns)
        let hovered_link_underline = self.overlay.hovered_link.as_ref().and_then(|(row, span)| {
            if *row >= snap.rows || span.start >= span.end || span.start >= snap.cols {
                return None;
            }
            let end_col = span.end.min(snap.cols);
            if end_col <= span.start {
                return None;
            }
            let x = content_origin.x + cell_width * (span.start as f32);
            let y = content_origin.y + line_height * (*row as f32 + 1.0) - px(2.0);
            let w = cell_width * ((end_col - span.start) as f32);
            Some(Bounds::new(point(x, y), size(w, px(1.5))))
        });

        // 5. Transient right-edge overlay scrollbar + search-match ticks (zero reserved grid columns)
        let content_hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let scrollbar = if self.overlay.scrollbar_enabled
            && snap.history_size > 0
            && f32::from(bounds.size.height) > 32.0
        {
            let track_margin = 10.0_f32;
            let track_h = (f32::from(bounds.size.height) - track_margin * 2.0).max(12.0);
            let total_lines = (snap.history_size + snap.rows) as f32;
            let visible_ratio = (snap.rows as f32 / total_lines).clamp(0.06, 1.0);
            let min_thumb = 24.0_f32.min(track_h);
            let thumb_h = (track_h * visible_ratio).clamp(min_thumb, track_h);
            let scroll_frac = 1.0 - (snap.display_offset as f32 / snap.history_size as f32);
            let track_y = f32::from(bounds.origin.y) + track_margin;
            let thumb_y = track_y + (track_h - thumb_h) * scroll_frac.clamp(0.0, 1.0);
            let track_width = px(12.0);
            let thumb_width = px(6.0);
            let thumb_x = f32::from(bounds.origin.x + bounds.size.width) - 9.0;

            let track_bounds = Bounds::new(
                point(bounds.origin.x + bounds.size.width - track_width, px(track_y)),
                size(track_width, px(track_h)),
            );
            let thumb_bounds = Bounds::new(
                point(px(thumb_x), px(thumb_y)),
                size(thumb_width, px(thumb_h)),
            );
            let hitbox = window.insert_hitbox(track_bounds, HitboxBehavior::Normal);
            let ticks = compute_scrollbar_match_ticks(
                &self.overlay.search_matches,
                self.overlay.active_match_idx,
                snap.history_size,
                snap.rows,
                px(thumb_x),
                thumb_width,
                track_y,
                track_h,
            );

            Some(ScrollbarGeometry {
                track_bounds,
                thumb_bounds,
                hitbox,
                history_size: snap.history_size,
                display_offset: snap.display_offset,
                ticks,
            })
        } else {
            None
        };

        let edge_bg = detect_tui_edge_bg(&snap, &self.theme);
        TerminalPrepaintState {
            content_bounds,
            content_hitbox,
            mouse_reporting_active: snap.mode.intersects(TermMode::MOUSE_MODE),
            edge_bg,
            bg_quads,
            text_segments,
            cursor_quad,
            scrollbar,
            line_height,
            marked_text_segment,
            hovered_link_underline,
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
        // Register native IME handler with press-and-hold disabled for smooth key repeat
        window.handle_input(
            &self.focus_handle,
            TerminalInputHandler {
                inner: ElementInputHandler::new(bounds, self.view.clone()),
            },
            cx,
        );

        // Set pointer cursors (PointingHand on Cmd+hovered link, Arrow on scrollbar/TUI mouse mode, IBeam on content)
        let content_cursor = if prepaint.hovered_link_underline.is_some() {
            CursorStyle::PointingHand
        } else if prepaint.mouse_reporting_active {
            CursorStyle::Arrow
        } else {
            CursorStyle::IBeam
        };
        window.set_cursor_style(content_cursor, &prepaint.content_hitbox);

        if let Some(sb) = &prepaint.scrollbar {
            window.set_cursor_style(CursorStyle::Arrow, &sb.hitbox);

            // Interactive scrollbar scrubbing
            let sb_hitbox = sb.hitbox.clone();
            let sb_track = sb.track_bounds;
            let sb_history = sb.history_size;
            let view_down = self.view.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && sb_hitbox.is_hovered(window)
                {
                    let offset = scrollbar_y_to_offset(event.position.y, sb_track, sb_history);
                    view_down.update(cx, |view, cx| {
                        view.begin_scrollbar_drag(offset, cx);
                    });
                    cx.stop_propagation();
                }
            });

            let view_move = self.view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                if phase == gpui::DispatchPhase::Bubble {
                    let dragging = view_move.read(cx).is_dragging_scrollbar();
                    if dragging {
                        let offset = scrollbar_y_to_offset(event.position.y, sb_track, sb_history);
                        view_move.update(cx, |view, cx| {
                            view.update_scrollbar_drag(offset, cx);
                        });
                    }
                }
            });
        }

        // Window-level mouse move & up listeners ensure selection dragging, auto-scroll, and
        // scrollbar dragging continue outside pane bounds and NEVER get stuck on mouse-up outside!
        let view_drag_move = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Bubble && view_drag_move.read(cx).is_dragging_selection() {
                view_drag_move.update(cx, |view, cx| {
                    view.handle_selection_drag_move(event, window, cx);
                });
            }
        });

        let view_drag_up = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Bubble && event.button == MouseButton::Left {
                let needs_finish = view_drag_up.read(cx).is_dragging_selection()
                    || view_drag_up.read(cx).is_dragging_scrollbar();
                if needs_finish {
                    view_drag_up.update(cx, |view, cx| {
                        view.finish_active_drags(event, window, cx);
                    });
                }
            }
        });

        // Paint terminal content clipped cleanly within `content_bounds`, and IME + scrollbar inside `bounds`.
        // When a full-screen TUI sets a uniform background across the grid corners, bleed it cleanly
        // through the inner padding so there is never a harsh inner rectangle around the text.
        window.with_content_mask(Some(ContentMask::new(bounds)), |window| {
            if let Some(edge_bg) = prepaint.edge_bg {
                window.paint_quad(fill(bounds, edge_bg));
            }
            window.with_content_mask(
                Some(ContentMask::new(prepaint.content_bounds)),
                |window| {
                    for bg in &prepaint.bg_quads {
                        window.paint_quad(fill(bg.bounds, bg.color));
                    }

                    if let Some((cursor_bounds, color, is_hollow)) = prepaint.cursor_quad {
                        if is_hollow {
                            window.paint_quad(quad(
                                cursor_bounds,
                                Corners::all(px(1.5)),
                                Hsla::transparent_black(),
                                Edges::all(px(1.0)),
                                color,
                                Default::default(),
                            ));
                        } else {
                            window.paint_quad(quad(
                                cursor_bounds,
                                Corners::all(px(1.5)),
                                color,
                                Edges::all(px(0.0)),
                                Hsla::transparent_black(),
                                Default::default(),
                            ));
                        }
                    }

                    for segment in &prepaint.text_segments {
                        if let Err(err) = segment.line.paint(
                            segment.origin,
                            prepaint.line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        ) {
                            tracing::warn!(?err, "failed to paint terminal text segment");
                        }
                    }

                    if let Some(underline_bounds) = prepaint.hovered_link_underline {
                        window.paint_quad(fill(underline_bounds, self.bezel_theme.accent));
                    }
                },
            );

            if let Some((bg_bounds, segment)) = &prepaint.marked_text_segment {
                window.paint_quad(quad(
                    *bg_bounds,
                    Corners::all(px(4.0)),
                    self.bezel_theme.surface_overlay,
                    Edges::all(px(1.0)),
                    self.bezel_theme.accent,
                    Default::default(),
                ));
                if let Err(err) = segment.line.paint(
                    segment.origin,
                    prepaint.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                ) {
                    tracing::warn!(?err, "failed to paint terminal IME preedit");
                }
            }

            if let Some(sb) = &prepaint.scrollbar {
                // Paint 2px accent search-match ticks along the scrollbar track whenever matches exist
                for tick in &sb.ticks {
                    let tick_color = if tick.active {
                        self.bezel_theme.accent
                    } else {
                        self.bezel_theme.accent.opacity(0.75)
                    };
                    window.paint_quad(quad(
                        tick.bounds,
                        Corners::all(px(1.0)),
                        tick_color,
                        Edges::all(px(0.0)),
                        Hsla::transparent_black(),
                        Default::default(),
                    ));
                }

                let sb_hovered = sb.hitbox.is_hovered(window);
                let show_thumb = sb.display_offset > 0
                    || self.overlay.dragging_scrollbar
                    || self.overlay.scrollbar_edge_hovered
                    || self.overlay.find_open
                    || sb_hovered;

                if show_thumb {
                    let thumb_color = if self.overlay.dragging_scrollbar || sb_hovered {
                        self.bezel_theme.text_muted
                    } else {
                        self.bezel_theme.text_faint
                    };
                    window.paint_quad(quad(
                        sb.thumb_bounds,
                        Corners::all(px(3.0)),
                        thumb_color,
                        Edges::all(px(0.0)),
                        Hsla::transparent_black(),
                        Default::default(),
                    ));
                }
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_scrollbar_match_ticks(
    search_matches: &[SearchMatch],
    active_match_idx: usize,
    history_size: usize,
    rows: usize,
    tick_x: Pixels,
    tick_width: Pixels,
    track_y: f32,
    track_h: f32,
) -> Vec<ScrollbarTick> {
    if search_matches.is_empty() || history_size == 0 || track_h <= 0.0 {
        return Vec::new();
    }
    let total_lines = (history_size + rows).max(1);
    let denom = (total_lines.saturating_sub(1)).max(1) as f32;
    let usable_h = (track_h - 2.0).max(0.0);

    // Deduplicate ticks that map to the same integer pixel row while preserving active-match priority.
    let mut by_pixel: BTreeMap<i32, bool> = BTreeMap::new();
    for (idx, m) in search_matches.iter().enumerate() {
        let index_from_top =
            (m.line + history_size as i32).clamp(0, total_lines.saturating_sub(1) as i32) as f32;
        let frac = (index_from_top / denom).clamp(0.0, 1.0);
        let y = (track_y + usable_h * frac).round() as i32;
        let is_active = idx == active_match_idx;
        by_pixel
            .entry(y)
            .and_modify(|active| *active |= is_active)
            .or_insert(is_active);
    }

    by_pixel
        .into_iter()
        .map(|(y, active)| ScrollbarTick {
            bounds: Bounds::new(point(tick_x, px(y as f32)), size(tick_width, px(2.0))),
            active,
        })
        .collect()
}

fn detect_tui_edge_bg(snap: &TerminalSnapshot, theme: &ThemeTokens) -> Option<Hsla> {
    let first_row = snap.rows_data.first()?;
    let last_row = snap.rows_data.last()?;
    let corners = [
        first_row.cells.first(),
        first_row.cells.last(),
        last_row.cells.first(),
        last_row.cells.last(),
    ];
    let resolved: Vec<Hsla> = corners
        .into_iter()
        .flatten()
        .filter_map(|cell| theme.resolve_bg(cell.bg, cell.flags))
        .collect();
    if resolved.len() < 3 {
        return None;
    }
    resolved
        .iter()
        .copied()
        .find(|&candidate| resolved.iter().filter(|&&c| c == candidate).count() >= 3)
}

fn scrollbar_y_to_offset(y: Pixels, track: Bounds<Pixels>, history_size: usize) -> usize {
    let track_h = f32::from(track.size.height).max(1.0);
    let rel = ((f32::from(y) - f32::from(track.origin.y)) / track_h).clamp(0.0, 1.0);
    ((1.0 - rel) * history_size as f32).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollbar_match_ticks_map_top_bottom_and_deduplicate_same_pixel() {
        let matches = vec![
            SearchMatch {
                line: -100,
                start_col: 0,
                end_col: 3,
            },
            SearchMatch {
                line: -100,
                start_col: 10,
                end_col: 13,
            },
            SearchMatch {
                line: 23,
                start_col: 0,
                end_col: 4,
            },
        ];
        let ticks = compute_scrollbar_match_ticks(
            &matches,
            1,
            100,
            24,
            px(791.0),
            px(6.0),
            10.0,
            200.0,
        );
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].bounds.origin.y, px(10.0));
        assert!(ticks[0].active);
        assert_eq!(ticks[1].bounds.origin.y, px(208.0));
        assert!(!ticks[1].active);
        assert_eq!(ticks[0].bounds.size.height, px(2.0));
    }
}
