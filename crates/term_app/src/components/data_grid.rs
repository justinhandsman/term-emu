//! Shared GPU-rendered tabular DataGrid (`gpui-kit-grid` pattern) and
//! Vega-Lite / native GPU Chart view backed by `term_core::DataGridModel`.
//!
//! Reusable across the DB Client result pane, Glim CSV/TSV file previews,
//! and API Client tabular JSON responses.

use crate::theme::{app_zoom, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::scroll;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Axis, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use term_core::{
    DataGridModel, GridChartKind, MAX_VEGA_LITE_DATA_POINTS, SortDirection,
    build_vega_lite_chart_spec,
};

/// Default windowed row page size for smooth 60fps GPU rendering.
pub const DEFAULT_DATA_GRID_PAGE_SIZE: usize = 200;

const ROW_GUTTER_WIDTH: f32 = 48.0;
const MIN_COL_WIDTH: f32 = 96.0;
const MAX_COL_WIDTH: f32 = 280.0;
const HEADER_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 28.0;
const MAX_CELL_PREVIEW_CHARS: usize = 160;
const WIDTH_SAMPLE_ROWS: usize = 60;
const MAX_NATIVE_CHART_POINTS: usize = 36;
const VEGA_CHART_BASE_HEIGHT: f32 = 280.0;

/// Props for [`render_data_grid`].
pub struct DataGridProps<'a> {
    pub id_prefix: SharedString,
    pub grid: &'a DataGridModel,
    /// Active selected row index into `grid.rows`.
    pub selected_row: Option<usize>,
    /// Starting offset into the sorted/filtered visible rows.
    pub page_offset: usize,
    /// Number of rows rendered per page (defaults to [`DEFAULT_DATA_GRID_PAGE_SIZE`] when 0).
    pub page_size: usize,
    pub bt: &'a BezelTheme,
}

/// Renders a sticky-header, horizontally and vertically scrollable GPU DataGrid
/// with sortable columns, zebra striping, row selection, NULL styling,
/// `changed_cells` diff-flash highlights, and windowed pagination.
pub fn render_data_grid(
    props: DataGridProps<'_>,
    on_sort: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_select_row: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_page: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let bt = props.bt;
    let grid = props.grid;
    let id_prefix = props.id_prefix;
    let font_sans = ui_font_sans(bt);
    let font_mono = ui_font_mono(bt);

    if grid.columns.is_empty() && grid.rows.is_empty() {
        return div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .font_family(font_sans)
            .child(
                bicons::icon(glyph::Grid3x3)
                    .size(px(20.0))
                    .text_color(bt.text_faint),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(bt.text_muted)
                    .child("No tabular rows to display"),
            )
            .into_any_element();
    }

    let page_size = if props.page_size == 0 {
        DEFAULT_DATA_GRID_PAGE_SIZE
    } else {
        props.page_size
    };

    let all_visible = grid.visible_row_indices();
    let total_visible = all_visible.len();
    let clamped_offset = clamp_page_offset(props.page_offset, page_size, total_visible);
    let page_end = (clamped_offset + page_size).min(total_visible);
    let page_rows: Vec<usize> = all_visible
        .get(clamped_offset..page_end)
        .map(|slice| slice.to_vec())
        .unwrap_or_default();

    let col_widths = compute_column_widths(grid, &page_rows);
    let gutter_w = compute_gutter_width(total_visible);
    let total_table_width: f32 = gutter_w + col_widths.iter().sum::<f32>();

    let hover_bg = bt.element_hover;
    let selected_bg = bt.accent.opacity(0.14);
    let changed_bg = bt.accent.opacity(0.19);
    let changed_border = bt.accent.opacity(0.45);
    let zebra_bg = bt.ink(0.024);

    // Sticky header row
    let mut header_row = div()
        .w_full()
        .h(px(HEADER_HEIGHT))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .bg(bt.surface)
        .border_b_1()
        .border_color(bt.border)
        .font_family(font_sans.clone())
        .child(
            div()
                .w(px(gutter_w))
                .h_full()
                .flex_shrink_0()
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_end()
                .border_r_1()
                .border_color(bt.border_faint)
                .font_family(font_mono.clone())
                .text_size(px(10.5))
                .text_color(bt.text_faint)
                .child("#"),
        );

    for (col_idx, col_name) in grid.columns.iter().enumerate() {
        let col_w = col_widths.get(col_idx).copied().unwrap_or(MIN_COL_WIDTH);
        let active_dir = grid
            .sort
            .filter(|s| s.column == col_idx && s.direction != SortDirection::None)
            .map(|s| s.direction)
            .unwrap_or(SortDirection::None);
        let is_sorted = active_dir != SortDirection::None;
        let sort_cb = on_sort.clone();

        header_row = header_row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-hdr-{col_idx}")))
                .w(px(col_w))
                .h_full()
                .flex_shrink_0()
                .px(px(10.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .border_r_1()
                .border_color(bt.border_faint)
                .cursor_pointer()
                .when(is_sorted, |el| el.bg(bt.accent.opacity(0.08)))
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, window, cx| {
                    sort_cb(col_idx, window, cx);
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_sorted { bt.accent } else { bt.text })
                        .child(col_name.clone()),
                )
                .child(if is_sorted {
                    div()
                        .flex_none()
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.accent)
                        .child(active_dir.indicator())
                        .into_any_element()
                } else {
                    bicons::icon(glyph::ArrowUpDown)
                        .size(px(10.5))
                        .text_color(bt.text_faint.opacity(0.45))
                        .into_any_element()
                }),
        );
    }

    // Windowed rows content
    let mut rows_content = div()
        .id(SharedString::from(format!("{id_prefix}-rows-body")))
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .font_family(font_mono.clone());

    if page_rows.is_empty() {
        rows_content = rows_content.child(
            div()
                .w_full()
                .py(px(28.0))
                .px(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .font_family(font_sans.clone())
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child(if grid.filter_query.trim().is_empty() {
                    "Query returned 0 rows."
                } else {
                    "No rows match the current filter."
                }),
        );
    } else {
        let col_count = grid.columns.len();
        for (window_pos, row_idx) in page_rows.iter().copied().enumerate() {
            let Some(row) = grid.rows.get(row_idx) else {
                continue;
            };
            let is_selected = props.selected_row == Some(row_idx);
            let is_odd = (window_pos & 1) == 1;
            let display_row_num = clamped_offset + window_pos + 1;
            let select_cb = on_select_row.clone();

            let mut row_el = div()
                .id(SharedString::from(format!(
                    "{id_prefix}-row-{clamped_offset}-{window_pos}"
                )))
                .w_full()
                .h(px(ROW_HEIGHT))
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .border_b_1()
                .border_color(bt.border_faint.opacity(0.65))
                .cursor_pointer()
                .when(is_selected, |el| el.bg(selected_bg))
                .when(!is_selected && is_odd, |el| el.bg(zebra_bg))
                .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| {
                    select_cb(row_idx, window, cx);
                })
                .child(
                    div()
                        .w(px(gutter_w))
                        .h_full()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .border_r_1()
                        .border_color(bt.border_faint.opacity(0.75))
                        .when(is_selected, |el| {
                            el.border_l_2().border_color(bt.accent)
                        })
                        .text_size(px(10.5))
                        .text_color(if is_selected {
                            bt.accent
                        } else {
                            bt.text_faint
                        })
                        .child(display_row_num.to_string()),
                );

            for col_idx in 0..col_count {
                let col_w = col_widths.get(col_idx).copied().unwrap_or(MIN_COL_WIDTH);
                let cell = row.get(col_idx).map(String::as_str).unwrap_or("");
                let is_changed = grid.changed_cells.contains(&(row_idx, col_idx));
                let is_null = is_null_cell(cell);
                let is_num = !is_null && is_numeric_cell(cell);

                let cell_inner = if is_null {
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(bt.ink(0.055))
                        .text_size(px(10.5))
                        .italic()
                        .text_color(bt.text_faint)
                        .child("NULL")
                        .into_any_element()
                } else {
                    let preview = truncate_cell_preview(cell, MAX_CELL_PREVIEW_CHARS);
                    div()
                        .w_full()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .when(is_num, |el| el.text_right())
                        .text_color(if is_changed { bt.text } else { bt.text.opacity(0.92) })
                        .child(preview)
                        .into_any_element()
                };

                row_el = row_el.child(
                    div()
                        .w(px(col_w))
                        .h_full()
                        .flex_shrink_0()
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .when(is_num, |el| el.justify_end())
                        .border_r_1()
                        .border_color(if is_changed {
                            changed_border
                        } else {
                            bt.border_faint.opacity(0.55)
                        })
                        .when(is_changed, |el| el.bg(changed_bg))
                        .child(cell_inner),
                );
            }

            rows_content = rows_content.child(row_el);
        }
    }

    // Vertical scroll viewport directly inside a flex_col container
    let table_column = div()
        .w_full()
        .min_w(px(total_table_width))
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(header_row)
        .child(
            scroll::Viewport::new(
                SharedString::from(format!("{id_prefix}-rows-vp")),
                rows_content,
                Axis::Vertical,
            )
            .fill(),
        );

    // Horizontal scroll container keeping sticky header & rows horizontally aligned
    let horiz_content = div()
        .id(SharedString::from(format!("{id_prefix}-horiz-body")))
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(table_column);

    let show_pagination = total_visible > page_size;

    let mut root = div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(bt.bg)
        .child(
            scroll::Viewport::new(
                SharedString::from(format!("{id_prefix}-horiz-vp")),
                horiz_content,
                Axis::Horizontal,
            )
            .fill(),
        );

    if show_pagination {
        let can_prev = clamped_offset > 0;
        let can_next = page_end < total_visible;
        let prev_offset = clamped_offset.saturating_sub(page_size);
        let next_offset = page_end;
        let showing_start = if total_visible == 0 {
            0
        } else {
            clamped_offset + 1
        };
        let prev_cb = on_page.clone();
        let next_cb = on_page;

        let footer = div()
            .w_full()
            .h(px(32.0))
            .flex_none()
            .px(px(10.0))
            .border_t_1()
            .border_color(bt.border_faint)
            .bg(bt.surface)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .font_family(font_sans)
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(bt.text_muted)
                    .child(format!(
                        "Showing {showing_start}–{page_end} of {total_visible} rows"
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-page-prev")))
                            .h(px(22.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(if can_prev { bt.text } else { bt.text_faint })
                            .when(can_prev, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(move |_, window, cx| {
                                        prev_cb(prev_offset, window, cx);
                                    })
                            })
                            .child(
                                bicons::icon(glyph::ChevronLeft)
                                    .size(px(11.0))
                                    .text_color(if can_prev { bt.text_muted } else { bt.text_faint }),
                            )
                            .child("Prev"),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-page-next")))
                            .h(px(22.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .text_color(if can_next { bt.text } else { bt.text_faint })
                            .when(can_next, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(move |_, window, cx| {
                                        next_cb(next_offset, window, cx);
                                    })
                            })
                            .child("Next")
                            .child(
                                bicons::icon(glyph::ChevronRight)
                                    .size(px(11.0))
                                    .text_color(if can_next { bt.text_muted } else { bt.text_faint }),
                            ),
                    ),
            );

        root = root.child(footer);
    }

    root.into_any_element()
}

// ============================================================================
// GPU Chart Renderer (bezel_blocks Vega-Lite + Deterministic Native Fallback)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
struct ChartPoint {
    label: String,
    y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ChartStats {
    count: usize,
    min: f64,
    max: f64,
    avg: f64,
}

/// `RenderOnce` wrapper that delegates to `bezel_blocks::vega_lite::render`
/// and gracefully falls back to a deterministic native GPU chart if needed.
#[derive(IntoElement)]
struct VegaLiteChartSurface {
    spec: String,
    height_px: u32,
    fallback: AnyElement,
}

impl RenderOnce for VegaLiteChartSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(el) =
            bezel_blocks::vega_lite::render(&self.spec, Some(self.height_px), window, cx)
        {
            el
        } else {
            self.fallback
        }
    }
}

/// Renders an interactive GPU Chart view for a [`DataGridModel`] with chart kind
/// pills (`Bar | Line | Area | Point`), X/Y column selectors, Vega-Lite GPU chart
/// rendering via `bezel_blocks`, and a deterministic native GPU fallback.
#[allow(clippy::too_many_arguments)]
pub fn render_grid_chart_view(
    id_prefix: SharedString,
    grid: &DataGridModel,
    chart_kind: GridChartKind,
    x_col: usize,
    y_col: usize,
    bt: &BezelTheme,
    on_kind: impl Fn(GridChartKind, &mut Window, &mut App) + Clone + 'static,
    on_x_col: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_y_col: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let font_sans = ui_font_sans(bt);
    let font_mono = ui_font_mono(bt);
    let hover_bg = bt.element_hover;

    if grid.columns.is_empty() || grid.rows.is_empty() {
        return div()
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .font_family(font_sans)
            .child(
                bicons::icon(glyph::ChartColumn)
                    .size(px(22.0))
                    .text_color(bt.text_faint),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(bt.text_muted)
                    .child("Run a query with numeric columns to plot a chart"),
            )
            .into_any_element();
    }

    let col_count = grid.columns.len();
    let safe_x = x_col.min(col_count.saturating_sub(1));
    let safe_y = y_col.min(col_count.saturating_sub(1));
    let numeric_flags: Vec<bool> = (0..col_count)
        .map(|idx| column_is_numeric(grid, idx))
        .collect();

    // Chart kind segmented bar
    let mut kind_pills = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(bt.ink(0.04))
        .border_1()
        .border_color(bt.border_faint);

    for &kind in GridChartKind::ALL {
        let active = kind == chart_kind;
        let cb = on_kind.clone();
        kind_pills = kind_pills.child(
            div()
                .id(SharedString::from(format!(
                    "{id_prefix}-chart-kind-{}",
                    kind.vega_mark()
                )))
                .h(px(22.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { bt.accent } else { bt.text_muted })
                .when(active, |el| {
                    el.bg(bt.accent.opacity(0.16))
                        .border_1()
                        .border_color(bt.accent.opacity(0.32))
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| cb(kind, window, cx))
                .child(kind.label()),
        );
    }

    // X column selector chips
    let x_picker = render_axis_column_strip(
        SharedString::from(format!("{id_prefix}-x-col")),
        "X",
        &grid.columns,
        &numeric_flags,
        safe_x,
        false,
        bt,
        on_x_col,
    );

    // Y column selector chips (highlight numeric columns)
    let y_picker = render_axis_column_strip(
        SharedString::from(format!("{id_prefix}-y-col")),
        "Y",
        &grid.columns,
        &numeric_flags,
        safe_y,
        true,
        bt,
        on_y_col.clone(),
    );

    let controls_bar = div()
        .w_full()
        .flex_none()
        .px(px(12.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(bt.border_faint)
        .bg(bt.surface)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .font_family(font_sans.clone())
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(kind_pills)
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(bt.text_faint)
                        .child("GPU Vega-Lite"),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(x_picker)
                .child(y_picker),
        );

    let visible_indices = grid.visible_row_indices();
    let visible_rows: Vec<Vec<String>> = visible_indices
        .iter()
        .filter_map(|&idx| grid.rows.get(idx).cloned())
        .collect();
    let points = extract_chart_points(grid, &visible_indices, safe_x, safe_y);
    let stats = compute_chart_stats(&points);

    let x_name = grid
        .columns
        .get(safe_x)
        .map(String::as_str)
        .unwrap_or("x");
    let y_name = grid
        .columns
        .get(safe_y)
        .map(String::as_str)
        .unwrap_or("y");
    let title = format!("{y_name} by {x_name}");

    let chart_body: AnyElement = if let Some(spec) =
        build_vega_lite_chart_spec(&grid.columns, &visible_rows, safe_x, safe_y, chart_kind, &title)
    {
        let scaled_h = (VEGA_CHART_BASE_HEIGHT * app_zoom()).round().clamp(180.0, 520.0) as u32;
        let fallback = render_native_gpu_chart(&points, chart_kind, x_name, y_name, bt);

        let mut chart_col = div()
            .id(SharedString::from(format!("{id_prefix}-chart-scroll-body")))
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .w_full()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(bt.border_faint)
                    .bg(bt.surface_card)
                    .p(px(8.0))
                    .child(VegaLiteChartSurface {
                        spec,
                        height_px: scaled_h,
                        fallback,
                    }),
            );

        if let Some(st) = stats {
            let capped = visible_rows.len() > MAX_VEGA_LITE_DATA_POINTS;
            chart_col = chart_col.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .bg(bt.surface)
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.0))
                    .font_family(font_mono)
                    .text_size(px(11.0))
                    .child(stat_chip("Points", st.count.to_string(), bt))
                    .child(stat_chip("Min", format_compact_number(st.min), bt))
                    .child(stat_chip("Max", format_compact_number(st.max), bt))
                    .child(stat_chip("Avg", format_compact_number(st.avg), bt))
                    .when(capped, |el| {
                        el.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(bt.warning_muted)
                                .child(format!("(capped at {MAX_VEGA_LITE_DATA_POINTS} pts)")),
                        )
                    }),
            );
        }

        scroll::Viewport::new(
            SharedString::from(format!("{id_prefix}-chart-vp")),
            chart_col,
            Axis::Vertical,
        )
        .fill()
        .into_any_element()
    } else {
        // Selected Y column is non-numeric — offer 1-click jump to any numeric column
        let numeric_cols: Vec<(usize, String)> = grid
            .columns
            .iter()
            .enumerate()
            .filter(|(idx, _)| numeric_flags.get(*idx).copied().unwrap_or(false))
            .map(|(idx, name)| (idx, name.clone()))
            .collect();

        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(20.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .font_family(font_sans)
            .child(
                bicons::icon(glyph::ChartArea)
                    .size(px(22.0))
                    .text_color(bt.text_faint),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(bt.text)
                    .child(format!("Column \"{y_name}\" has no numeric values to plot")),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(bt.text_muted)
                    .child(if numeric_cols.is_empty() {
                        "Run a query returning at least one numeric column (e.g. COUNT, revenue, latency)."
                    } else {
                        "Pick a numeric Y-axis column below:"
                    }),
            )
            .when(!numeric_cols.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(4.0))
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .children(numeric_cols.into_iter().map(|(idx, name)| {
                            let cb = on_y_col.clone();
                            div()
                                .id(SharedString::from(format!("{id_prefix}-suggest-y-{idx}")))
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .bg(bt.accent.opacity(0.14))
                                .border_1()
                                .border_color(bt.accent.opacity(0.32))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(bt.accent)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(move |_, window, cx| cb(idx, window, cx))
                                .child(format!("Plot {name}"))
                        })),
                )
            })
            .into_any_element()
    };

    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(bt.bg)
        .child(controls_bar)
        .child(chart_body)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_axis_column_strip(
    id_prefix: SharedString,
    axis_label: &'static str,
    columns: &[String],
    numeric_flags: &[bool],
    selected_idx: usize,
    mark_numeric: bool,
    bt: &BezelTheme,
    on_select: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let mut strip = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .px(px(5.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(bt.ink(0.06))
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(bt.text_muted)
                .child(axis_label),
        );

    for (idx, col) in columns.iter().enumerate().take(12) {
        let is_active = idx == selected_idx;
        let is_num = numeric_flags.get(idx).copied().unwrap_or(false);
        let cb = on_select.clone();
        strip = strip.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .h(px(21.0))
                .px(px(7.0))
                .rounded(px(5.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .text_size(px(11.0))
                .border_1()
                .border_color(if is_active {
                    bt.accent.opacity(0.4)
                } else {
                    bt.border_faint
                })
                .when(is_active, |el| el.bg(bt.accent.opacity(0.15)))
                .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                .on_click(move |_, window, cx| cb(idx, window, cx))
                .when(mark_numeric && is_num, |el| {
                    el.child(
                        div()
                            .text_size(px(9.5))
                            .text_color(if is_active { bt.accent } else { bt.success })
                            .child("#"),
                    )
                })
                .child(
                    div()
                        .max_w(px(112.0))
                        .truncate()
                        .text_color(if is_active {
                            bt.accent
                        } else if mark_numeric && !is_num {
                            bt.text_faint
                        } else {
                            bt.text_muted
                        })
                        .child(col.clone()),
                ),
        );
    }

    strip.into_any_element()
}

fn stat_chip(label: &'static str, value: String, bt: &BezelTheme) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(div().text_color(bt.text_faint).child(label))
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text)
                .child(value),
        )
        .into_any_element()
}

/// Deterministic native GPU bar/point chart fallback when `bezel_blocks` declines a spec.
fn render_native_gpu_chart(
    points: &[ChartPoint],
    kind: GridChartKind,
    x_name: &str,
    y_name: &str,
    bt: &BezelTheme,
) -> AnyElement {
    let font_mono = ui_font_mono(bt);
    let shown: Vec<&ChartPoint> = points.iter().take(MAX_NATIVE_CHART_POINTS).collect();
    if shown.is_empty() {
        return div().into_any_element();
    }

    let min_y = shown
        .iter()
        .map(|p| p.y)
        .fold(f64::INFINITY, f64::min)
        .min(0.0);
    let max_y = shown
        .iter()
        .map(|p| p.y)
        .fold(f64::NEG_INFINITY, f64::max)
        .max(min_y + 1.0);
    let span = (max_y - min_y).max(f64::EPSILON);
    let plot_h: f32 = 190.0;
    let bar_fill: Hsla = match kind {
        GridChartKind::Bar => bt.accent.opacity(0.82),
        GridChartKind::Area => bt.accent.opacity(0.38),
        GridChartKind::Line => bt.accent,
        GridChartKind::Point => bt.accent,
    };

    let mut cols_row = div()
        .flex_1()
        .min_w_0()
        .h(px(plot_h))
        .flex()
        .flex_row()
        .items_end()
        .gap(px(4.0))
        .border_l_1()
        .border_b_1()
        .border_color(bt.border);

    for pt in &shown {
        let ratio = ((pt.y - min_y) / span).clamp(0.02, 1.0) as f32;
        let bar_h = (ratio * (plot_h - 14.0)).max(4.0);
        let mark = match kind {
            GridChartKind::Point => div()
                .w_full()
                .h(px(bar_h))
                .flex()
                .flex_col()
                .items_center()
                .justify_start()
                .child(div().size(px(7.0)).rounded_full().bg(bar_fill))
                .into_any_element(),
            GridChartKind::Line => div()
                .w_full()
                .h(px(bar_h))
                .flex()
                .flex_col()
                .items_center()
                .justify_start()
                .child(div().w_full().h(px(2.5)).rounded(px(1.5)).bg(bar_fill))
                .into_any_element(),
            GridChartKind::Bar | GridChartKind::Area => div()
                .w_full()
                .h(px(bar_h))
                .rounded_t(px(3.0))
                .bg(bar_fill)
                .when(kind == GridChartKind::Area, |el| {
                    el.border_t_2().border_color(bt.accent)
                })
                .into_any_element(),
        };
        cols_row = cols_row.child(
            div()
                .flex_1()
                .min_w(px(8.0))
                .h_full()
                .px(px(2.0))
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .child(mark),
        );
    }

    let x_labels = div()
        .w_full()
        .pl(px(54.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .children(shown.iter().map(|pt| {
            div()
                .flex_1()
                .min_w(px(8.0))
                .truncate()
                .text_center()
                .font_family(font_mono.clone())
                .text_size(px(9.5))
                .text_color(bt.text_faint)
                .child(truncate_cell_preview(&pt.label, 12))
        }));

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(8.0))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text)
                .child(format!("{y_name} by {x_name}")),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(48.0))
                        .h(px(plot_h))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .font_family(font_mono)
                        .text_size(px(9.5))
                        .text_color(bt.text_faint)
                        .child(format_compact_number(max_y))
                        .child(format_compact_number((max_y + min_y) * 0.5))
                        .child(format_compact_number(min_y)),
                )
                .child(cols_row),
        )
        .child(x_labels)
        .into_any_element()
}

// ============================================================================
// Pure Testable Helpers
// ============================================================================

pub(crate) fn compute_gutter_width(total_rows: usize) -> f32 {
    if total_rows >= 100_000 {
        64.0
    } else if total_rows >= 10_000 {
        56.0
    } else {
        ROW_GUTTER_WIDTH
    }
}

pub(crate) fn clamp_page_offset(
    page_offset: usize,
    page_size: usize,
    total_visible: usize,
) -> usize {
    let effective_size = page_size.max(1);
    if total_visible == 0 {
        return 0;
    }
    if page_offset < total_visible {
        page_offset
    } else {
        ((total_visible - 1) / effective_size) * effective_size
    }
}

pub(crate) fn compute_column_widths(grid: &DataGridModel, sample_rows: &[usize]) -> Vec<f32> {
    let mut widths = Vec::with_capacity(grid.columns.len());
    for (col_idx, header) in grid.columns.iter().enumerate() {
        let mut max_chars = header.chars().count().saturating_add(3);
        for &row_idx in sample_rows.iter().take(WIDTH_SAMPLE_ROWS) {
            if let Some(cell) = grid.rows.get(row_idx).and_then(|r| r.get(col_idx)) {
                let len = cell.chars().take(40).count();
                if len > max_chars {
                    max_chars = len;
                }
            }
        }
        let estimated = (max_chars as f32) * 7.6 + 26.0;
        widths.push(estimated.clamp(MIN_COL_WIDTH, MAX_COL_WIDTH));
    }
    widths
}

pub(crate) fn is_null_cell(cell: &str) -> bool {
    cell.is_empty()
}

pub(crate) fn is_numeric_cell(cell: &str) -> bool {
    let trimmed = cell.trim();
    !trimmed.is_empty() && trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

pub(crate) fn truncate_cell_preview(cell: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(cell.len().min(max_chars + 4));
    let mut truncated = false;
    for (count, ch) in cell.chars().enumerate() {
        let normalized = match ch {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        };
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(normalized);
    }
    if truncated {
        out.push('…');
    }
    out
}

pub(crate) fn column_is_numeric(grid: &DataGridModel, col_idx: usize) -> bool {
    let mut non_empty = 0usize;
    let mut numeric = 0usize;
    for row in grid.rows.iter().take(MAX_VEGA_LITE_DATA_POINTS) {
        let cell = row.get(col_idx).map(String::as_str).unwrap_or("").trim();
        if !cell.is_empty() {
            non_empty += 1;
            if cell.parse::<f64>().is_ok_and(f64::is_finite) {
                numeric += 1;
            }
        }
    }
    non_empty > 0 && (numeric * 5 >= non_empty * 4)
}

fn extract_chart_points(
    grid: &DataGridModel,
    visible_indices: &[usize],
    x_col: usize,
    y_col: usize,
) -> Vec<ChartPoint> {
    let mut out = Vec::new();
    for &row_idx in visible_indices {
        if out.len() >= MAX_VEGA_LITE_DATA_POINTS {
            break;
        }
        let Some(row) = grid.rows.get(row_idx) else {
            continue;
        };
        let label = row
            .get(x_col)
            .map(String::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let y_raw = row.get(y_col).map(String::as_str).unwrap_or("").trim();
        if let Ok(y) = y_raw.parse::<f64>()
            && y.is_finite()
        {
            out.push(ChartPoint { label, y });
        }
    }
    out
}

fn compute_chart_stats(points: &[ChartPoint]) -> Option<ChartStats> {
    if points.is_empty() {
        return None;
    }
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0f64;
    for pt in points {
        if pt.y < min {
            min = pt.y;
        }
        if pt.y > max {
            max = pt.y;
        }
        sum += pt.y;
    }
    Some(ChartStats {
        count: points.len(),
        min,
        max,
        avg: sum / (points.len() as f64),
    })
}

pub(crate) fn format_compact_number(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    let abs = val.abs();
    if abs >= 1_000_000_000.0 {
        format!("{:.2}B", val / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.2}M", val / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:.1}K", val / 1_000.0)
    } else if (val - val.round()).abs() < 1e-6 {
        format!("{}", val.round() as i64)
    } else {
        format!("{val:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_page_offset_handles_empty_and_out_of_bounds_filters() {
        assert_eq!(clamp_page_offset(0, 200, 0), 0);
        assert_eq!(clamp_page_offset(400, 200, 0), 0);
        assert_eq!(clamp_page_offset(200, 200, 500), 200);
        assert_eq!(clamp_page_offset(600, 200, 450), 400);
        assert_eq!(clamp_page_offset(200, 200, 12), 0);
    }

    #[test]
    fn compute_column_widths_respects_bounds() {
        let grid = DataGridModel::new(
            vec!["id".into(), "very_long_metadata_payload".into()],
            vec![vec![
                "1".into(),
                "a".repeat(200),
            ]],
        );
        let widths = compute_column_widths(&grid, &[0]);
        assert_eq!(widths.len(), 2);
        assert!((widths[0] - MIN_COL_WIDTH).abs() < 0.01);
        assert!((widths[1] - MAX_COL_WIDTH).abs() < 0.01);
    }

    #[test]
    fn cell_helpers_classify_null_numeric_and_truncate_newlines() {
        assert!(is_null_cell(""));
        assert!(!is_null_cell("0"));
        assert!(is_numeric_cell("42.5"));
        assert!(is_numeric_cell(" -10 "));
        assert!(!is_numeric_cell("NaN"));
        assert!(!is_numeric_cell("hello"));

        let preview = truncate_cell_preview("line1\nline2\tcol3", 10);
        assert_eq!(preview, "line1 line…");
    }

    #[test]
    fn chart_points_and_stats_extract_numeric_series() {
        let grid = DataGridModel::new(
            vec!["day".into(), "requests".into()],
            vec![
                vec!["Mon".into(), "100".into()],
                vec!["Tue".into(), "250".into()],
                vec!["Wed".into(), "bad".into()],
                vec!["Thu".into(), "400".into()],
            ],
        );
        assert!(!column_is_numeric(&grid, 0));
        assert!(!column_is_numeric(&grid, 1)); // 3/4 = 75% < 80%

        let pts = extract_chart_points(&grid, &[0, 1, 2, 3], 0, 1);
        assert_eq!(pts.len(), 3);
        let stats = compute_chart_stats(&pts).expect("stats");
        assert_eq!(stats.count, 3);
        assert!((stats.min - 100.0).abs() < 1e-6);
        assert!((stats.max - 400.0).abs() < 1e-6);
        assert!((stats.avg - 250.0).abs() < 1e-6);
        assert_eq!(format_compact_number(12_500.0), "12.5K");
        assert_eq!(format_compact_number(42.0), "42");
    }
}
