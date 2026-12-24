use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Term, viewport_to_point};

/// Maps pane-local pixel coordinates `(x, y)` (already relative to the terminal content origin)
/// into a terminal grid `(Point, Side)` accounting for `display_offset` scrollback.
pub fn pixel_to_grid_point(
    x: f32,
    y: f32,
    cell_width: f32,
    cell_height: f32,
    rows: usize,
    cols: usize,
    display_offset: usize,
) -> (Point, Side) {
    if rows == 0 || cols == 0 || cell_width <= 0.0 || cell_height <= 0.0 {
        return (Point::new(Line(0), Column(0)), Side::Left);
    }

    let max_row = rows.saturating_sub(1);
    let max_col = cols.saturating_sub(1);

    let raw_row = (y / cell_height).floor() as isize;
    let clamped_row = raw_row.clamp(0, max_row as isize) as usize;

    let (clamped_col, side) = if x < 0.0 {
        (0, Side::Left)
    } else if x >= cols as f32 * cell_width {
        (max_col, Side::Right)
    } else {
        let col_f = x / cell_width;
        let col = (col_f.floor() as usize).min(max_col);
        let frac = col_f - col as f32;
        let side = if frac < 0.5 { Side::Left } else { Side::Right };
        (col, side)
    };

    let point = viewport_to_point(display_offset, Point::new(clamped_row, Column(clamped_col)));
    (point, side)
}

/// Computes how many lines to auto-scroll per tick when dragging a selection outside
/// the vertical content bounds `[top_y, bottom_y]`.
/// Positive return = scroll up into scrollback history; negative = scroll down toward live prompt.
pub fn auto_scroll_delta(pointer_y: f32, top_y: f32, bottom_y: f32, cell_height: f32) -> i32 {
    if cell_height <= 0.0 {
        return 0;
    }
    if pointer_y < top_y {
        let dist = top_y - pointer_y;
        ((dist / cell_height).ceil() as i32).clamp(1, 8)
    } else if pointer_y > bottom_y {
        let dist = pointer_y - bottom_y;
        -((dist / cell_height).ceil() as i32).clamp(1, 8)
    } else {
        0
    }
}

pub fn start_selection<T>(term: &mut Term<T>, ty: SelectionType, point: Point, side: Side) {
    term.selection = Some(Selection::new(ty, point, side));
}

pub fn update_selection<T>(term: &mut Term<T>, point: Point, side: Side) {
    if let Some(selection) = term.selection.as_mut() {
        selection.update(point, side);
    }
}

/// Extends the active selection (e.g., Shift+click), or starts a new Simple selection if none exists.
pub fn extend_selection<T>(term: &mut Term<T>, point: Point, side: Side) {
    if let Some(selection) = term.selection.as_mut() {
        selection.update(point, side);
    } else {
        term.selection = Some(Selection::new(SelectionType::Simple, point, side));
    }
}

pub fn select_all<T>(term: &mut Term<T>) {
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    let mut sel = Selection::new(SelectionType::Simple, start, Side::Left);
    sel.update(end, Side::Right);
    term.selection = Some(sel);
}

pub fn clear_selection<T>(term: &mut Term<T>) {
    term.selection = None;
}

pub fn extract_selection<T>(term: &Term<T>) -> Option<String> {
    let text = term.selection_to_string()?;
    if text.is_empty() {
        return None;
    }
    Some(text)
}
