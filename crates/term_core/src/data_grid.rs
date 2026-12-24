//! Pure GPUI-free headless tabular DataGrid engine (`gpui-kit-grid` pattern)
//! and Vega-Lite v5 GPU chart specification builder.
//!
//! Reusable across the DB Client result grid, Glim CSV/TSV file viewer,
//! and API Client JSON array responses.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Maximum data points emitted into a Vega-Lite chart specification.
pub const MAX_VEGA_LITE_DATA_POINTS: usize = 200;

/// Sort ordering for a [`DataGridModel`] column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    #[default]
    None,
    Asc,
    Desc,
}

impl SortDirection {
    /// Cycles `None -> Asc -> Desc -> None`.
    pub fn cycle(self) -> Self {
        match self {
            Self::None => Self::Asc,
            Self::Asc => Self::Desc,
            Self::Desc => Self::None,
        }
    }

    pub fn indicator(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Asc => "▲",
            Self::Desc => "▼",
        }
    }
}

/// Active column sort state for a [`DataGridModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GridSort {
    pub column: usize,
    pub direction: SortDirection,
}

/// Headless tabular data grid model supporting filtering, numeric/text sorting,
/// virtualized row slicing, cell-level re-query diff tracking, CSV/JSON codecs,
/// and Vega-Lite chart export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DataGridModel {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub filter_query: String,
    pub sort: Option<GridSort>,
    #[serde(skip)]
    pub changed_cells: HashSet<(usize, usize)>,
}

impl DataGridModel {
    /// Creates a new headless data grid from columns and rows.
    pub fn new(columns: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        Self {
            columns,
            rows,
            filter_query: String::new(),
            sort: None,
            changed_cells: HashSet::new(),
        }
    }

    /// Replaces the grid's columns and rows while computing `changed_cells`
    /// against the previous rows so UI renderers can flash updated cells.
    pub fn update_rows_with_diff(&mut self, columns: Vec<String>, new_rows: Vec<Vec<String>>) {
        let prev_rows = std::mem::replace(&mut self.rows, new_rows);
        self.columns = columns;
        if let Some(sort) = self.sort
            && sort.column >= self.columns.len()
        {
            self.sort = None;
        }
        self.diff_against_previous(&prev_rows);
    }

    /// Populates `self.changed_cells` by comparing `self.rows` against `prev_rows`.
    ///
    /// If the first column contains unique, non-empty keys in both the previous
    /// and current datasets, rows are matched by that primary key; otherwise rows
    /// are compared positionally by row index.
    pub fn diff_against_previous(&mut self, prev_rows: &[Vec<String>]) {
        self.changed_cells.clear();
        if self.rows.is_empty() {
            return;
        }

        if let (Some(prev_by_key), true) = (
            build_unique_first_col_map(prev_rows),
            has_unique_first_col_keys(&self.rows),
        ) {
            for (row_idx, row) in self.rows.iter().enumerate() {
                let key = row.first().map(String::as_str).unwrap_or("");
                if let Some(prev_row) = prev_by_key.get(key) {
                    record_row_cell_diffs(row_idx, row, prev_row, &mut self.changed_cells);
                } else {
                    for col_idx in 0..row.len() {
                        self.changed_cells.insert((row_idx, col_idx));
                    }
                }
            }
            return;
        }

        for (row_idx, row) in self.rows.iter().enumerate() {
            if let Some(prev_row) = prev_rows.get(row_idx) {
                record_row_cell_diffs(row_idx, row, prev_row, &mut self.changed_cells);
            } else {
                for col_idx in 0..row.len() {
                    self.changed_cells.insert((row_idx, col_idx));
                }
            }
        }
    }

    /// Toggles sorting on `col_idx`, cycling `None -> Asc -> Desc -> None`.
    pub fn toggle_sort(&mut self, col_idx: usize) {
        if col_idx >= self.columns.len() {
            return;
        }
        let next_dir = match self.sort {
            Some(current) if current.column == col_idx => current.direction.cycle(),
            _ => SortDirection::Asc,
        };
        if next_dir == SortDirection::None {
            self.sort = None;
        } else {
            self.sort = Some(GridSort {
                column: col_idx,
                direction: next_dir,
            });
        }
    }

    /// Returns row indices in `self.rows` matching `self.filter_query`
    /// (case-insensitive substring match across any cell), ordered by `self.sort`.
    ///
    /// Numeric sorting is used whenever both compared cells parse as finite `f64`;
    /// otherwise case-insensitive lexicographical comparison is used.
    pub fn visible_row_indices(&self) -> Vec<usize> {
        let query = self.filter_query.trim().to_lowercase();
        let mut indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| {
                if query.is_empty()
                    || row
                        .iter()
                        .any(|cell| cell.to_lowercase().contains(&query))
                {
                    Some(idx)
                } else {
                    None
                }
            })
            .collect();

        if let Some(sort) = self.sort
            && sort.direction != SortDirection::None
            && sort.column < self.columns.len()
        {
            let col = sort.column;
            let descending = sort.direction == SortDirection::Desc;
            indices.sort_by(|&a_idx, &b_idx| {
                let a = self
                    .rows
                    .get(a_idx)
                    .and_then(|r| r.get(col))
                    .map(String::as_str)
                    .unwrap_or("");
                let b = self
                    .rows
                    .get(b_idx)
                    .and_then(|r| r.get(col))
                    .map(String::as_str)
                    .unwrap_or("");
                let ord = compare_grid_cells(a, b);
                let directed = if descending { ord.reverse() } else { ord };
                directed.then_with(|| a_idx.cmp(&b_idx))
            });
        }

        indices
    }

    /// Returns a virtualized slice of visible row indices starting at `start`,
    /// bounded to at most `limit` items.
    pub fn visible_window(&self, start: usize, limit: usize) -> Vec<usize> {
        if limit == 0 {
            return Vec::new();
        }
        self.visible_row_indices()
            .into_iter()
            .skip(start)
            .take(limit)
            .collect()
    }

    /// Exports the visible grid rows as RFC 4180 CSV.
    pub fn export_csv(&self) -> String {
        let mut out = String::new();
        if !self.columns.is_empty() {
            append_csv_record(&mut out, &self.columns);
        }
        let col_count = self.columns.len();
        for row_idx in self.visible_row_indices() {
            if let Some(row) = self.rows.get(row_idx) {
                if !out.is_empty() {
                    out.push('\n');
                }
                if col_count == 0 || row.len() == col_count {
                    append_csv_record(&mut out, row);
                } else {
                    let mut normalized = Vec::with_capacity(col_count);
                    for c in 0..col_count {
                        normalized.push(row.get(c).cloned().unwrap_or_default());
                    }
                    append_csv_record(&mut out, &normalized);
                }
            }
        }
        out
    }

    /// Exports the visible grid rows as a pretty-printed JSON array of objects,
    /// preserving the exact column order.
    pub fn export_json(&self) -> String {
        let visible = self.visible_row_indices();
        let records: Vec<OrderedExportRow<'_>> = visible
            .into_iter()
            .filter_map(|row_idx| {
                self.rows.get(row_idx).map(|row| OrderedExportRow {
                    columns: &self.columns,
                    row,
                })
            })
            .collect();
        serde_json::to_string_pretty(&records).unwrap_or_else(|_| "[]".to_string())
    }

    /// Extracts tabular columns and rows from a JSON array of objects,
    /// preserving the original JSON key order.
    ///
    /// Returns `None` if `raw` is not valid JSON, not a JSON array, empty,
    /// or contains no JSON objects.
    pub fn from_json_array(raw: &str) -> Option<DataGridModel> {
        let items: Vec<OrderedJsonItem> = serde_json::from_str(raw).ok()?;
        from_ordered_json_items(&items)
    }

    /// Parses RFC 4180 delimited text (CSV, TSV, etc.) supporting quoted fields,
    /// doubled quote escapes (`""`), and embedded newlines/delimiters inside quotes.
    pub fn parse_delimited(raw: &str, delimiter: char) -> DataGridModel {
        let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let records = parse_rfc4180_records(cleaned, delimiter);
        let mut iter = records.into_iter().filter(|rec| {
            !(rec.is_empty() || (rec.len() == 1 && rec.first().is_some_and(String::is_empty)))
        });

        let Some(mut columns) = iter.next() else {
            return DataGridModel::default();
        };

        let mut rows: Vec<Vec<String>> = iter.collect();
        let max_cols = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(columns.len())
            .max(columns.len());

        while columns.len() < max_cols {
            columns.push(format!("col_{}", columns.len() + 1));
        }
        for row in &mut rows {
            if row.len() < max_cols {
                row.resize(max_cols, String::new());
            }
        }

        DataGridModel::new(columns, rows)
    }
}

struct OrderedExportRow<'a> {
    columns: &'a [String],
    row: &'a [String],
}

impl Serialize for OrderedExportRow<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.columns.len()))?;
        for (idx, col) in self.columns.iter().enumerate() {
            let val = self.row.get(idx).map(String::as_str).unwrap_or("");
            map.serialize_entry(col, val)?;
        }
        map.end()
    }
}

/// JSON array item that preserves object key insertion order without requiring
/// `serde_json`'s `preserve_order` feature.
pub(crate) enum OrderedJsonItem {
    Object(Vec<(String, Value)>),
    Other(Value),
}

impl<'de> Deserialize<'de> for OrderedJsonItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ItemVisitor;

        impl<'de> serde::de::Visitor<'de> for ItemVisitor {
            type Value = OrderedJsonItem;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(Value::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(json!(v)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(json!(v)))
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(json!(v)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(Value::String(v.to_string())))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(Value::String(v)))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(Value::Null))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OrderedJsonItem::Other(Value::Null))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut vals = Vec::new();
                while let Some(el) = seq.next_element::<Value>()? {
                    vals.push(el);
                }
                Ok(OrderedJsonItem::Other(Value::Array(vals)))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    entries.push((k, v));
                }
                Ok(OrderedJsonItem::Object(entries))
            }
        }

        deserializer.deserialize_any(ItemVisitor)
    }
}

/// Converts a slice of [`OrderedJsonItem`] values into a [`DataGridModel`],
/// preserving the exact key order observed in the JSON stream.
pub(crate) fn from_ordered_json_items(items: &[OrderedJsonItem]) -> Option<DataGridModel> {
    if items.is_empty() {
        return None;
    }

    let mut columns: Vec<String> = Vec::new();
    let mut col_lookup: HashMap<String, usize> = HashMap::new();
    let mut has_object = false;

    for item in items {
        if let OrderedJsonItem::Object(entries) = item {
            has_object = true;
            for (key, _) in entries {
                if !col_lookup.contains_key(key) {
                    let idx = columns.len();
                    col_lookup.insert(key.clone(), idx);
                    columns.push(key.clone());
                }
            }
        }
    }

    if !has_object || columns.is_empty() {
        return None;
    }

    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let mut row = vec![String::new(); columns.len()];
        match item {
            OrderedJsonItem::Object(entries) => {
                for (key, val) in entries {
                    if let Some(&col_idx) = col_lookup.get(key)
                        && let Some(slot) = row.get_mut(col_idx)
                    {
                        *slot = json_value_to_cell(val);
                    }
                }
            }
            OrderedJsonItem::Other(other) => {
                if let Some(first) = row.first_mut() {
                    *first = json_value_to_cell(other);
                }
            }
        }
        rows.push(row);
    }

    Some(DataGridModel::new(columns, rows))
}

/// Parses a stream of one or more concatenated JSON arrays (as emitted by
/// `sqlite3 -json` or `duckdb -json`) and returns the last non-empty tabular
/// grid while preserving exact SQL column order.
pub(crate) fn parse_last_json_array_preserving_order(raw: &str) -> Option<DataGridModel> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut last_grid = None;
    let stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Vec<OrderedJsonItem>>();
    for items in stream.flatten() {
        if let Some(grid) = from_ordered_json_items(&items) {
            last_grid = Some(grid);
        }
    }
    last_grid
}

pub(crate) fn json_value_to_cell(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(_) | Value::Object(_) => {
            serde_json::to_string(val).unwrap_or_else(|_| String::new())
        }
    }
}

fn has_unique_first_col_keys(rows: &[Vec<String>]) -> bool {
    if rows.is_empty() {
        return false;
    }
    let mut seen = HashSet::with_capacity(rows.len());
    for row in rows {
        let Some(first) = row.first() else {
            return false;
        };
        if first.is_empty() || !seen.insert(first.as_str()) {
            return false;
        }
    }
    true
}

fn build_unique_first_col_map(rows: &[Vec<String>]) -> Option<HashMap<&str, &[String]>> {
    if !has_unique_first_col_keys(rows) {
        return None;
    }
    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        let key = row.first()?.as_str();
        map.insert(key, row.as_slice());
    }
    Some(map)
}

fn record_row_cell_diffs(
    row_idx: usize,
    curr_row: &[String],
    prev_row: &[String],
    changed: &mut HashSet<(usize, usize)>,
) {
    for (col_idx, curr_val) in curr_row.iter().enumerate() {
        let prev_val = prev_row.get(col_idx).map(String::as_str);
        if prev_val != Some(curr_val.as_str()) {
            changed.insert((row_idx, col_idx));
        }
    }
}

fn compare_grid_cells(a: &str, b: &str) -> Ordering {
    let a_trim = a.trim();
    let b_trim = b.trim();
    if let (Ok(fa), Ok(fb)) = (a_trim.parse::<f64>(), b_trim.parse::<f64>())
        && fa.is_finite()
        && fb.is_finite()
    {
        return fa.total_cmp(&fb);
    }
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

fn append_csv_record(out: &mut String, fields: &[String]) {
    for (idx, field) in fields.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let needs_quotes = field.contains([',', '"', '\n', '\r']);
        if needs_quotes {
            out.push('"');
            for ch in field.chars() {
                if ch == '"' {
                    out.push('"');
                    out.push('"');
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
}

fn parse_rfc4180_records(input: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    current_field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                current_field.push(ch);
            }
        } else if ch == '"' && current_field.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            current_row.push(std::mem::take(&mut current_field));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            current_row.push(std::mem::take(&mut current_field));
            records.push(std::mem::take(&mut current_row));
        } else if ch == '\n' {
            current_row.push(std::mem::take(&mut current_field));
            records.push(std::mem::take(&mut current_row));
        } else {
            current_field.push(ch);
        }
    }

    if !current_field.is_empty() || !current_row.is_empty() {
        current_row.push(current_field);
        records.push(current_row);
    }

    records
}

// ============================================================================
// Vega-Lite v5 GPU Chart Spec Builder
// ============================================================================

/// Chart mark kind for Vega-Lite v5 specifications emitted by [`build_vega_lite_chart_spec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GridChartKind {
    #[default]
    Bar,
    Line,
    Area,
    Point,
}

impl GridChartKind {
    pub const ALL: &'static [GridChartKind] = &[Self::Bar, Self::Line, Self::Area, Self::Point];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::Line => "Line",
            Self::Area => "Area",
            Self::Point => "Point",
        }
    }

    pub fn vega_mark(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Line => "line",
            Self::Area => "area",
            Self::Point => "point",
        }
    }
}

/// Inspects tabular columns and rows to pick a sensible `(x_col, y_col)` pair for charting.
///
/// Prefers the first categorical/ordinal (non-numeric) column as `x_col` and the
/// first numeric column as `y_col`. If all columns are numeric, falls back to `(0, 1)`.
/// Returns `None` if fewer than 2 columns exist, rows are empty, or no numeric column is found.
pub fn detect_chartable_columns(columns: &[String], rows: &[Vec<String>]) -> Option<(usize, usize)> {
    if columns.len() < 2 || rows.is_empty() {
        return None;
    }

    let mut is_numeric = Vec::with_capacity(columns.len());
    for col_idx in 0..columns.len() {
        let mut non_empty = 0usize;
        let mut numeric = 0usize;
        for row in rows.iter().take(MAX_VEGA_LITE_DATA_POINTS) {
            let cell = row.get(col_idx).map(String::as_str).unwrap_or("").trim();
            if !cell.is_empty() {
                non_empty += 1;
                if cell.parse::<f64>().is_ok_and(f64::is_finite) {
                    numeric += 1;
                }
            }
        }
        let col_is_num = non_empty > 0 && (numeric * 5 >= non_empty * 4);
        is_numeric.push(col_is_num);
    }

    let first_non_numeric = is_numeric.iter().position(|&n| !n);
    let first_numeric = is_numeric.iter().position(|&n| n)?;

    match first_non_numeric {
        Some(x_col) => Some((x_col, first_numeric)),
        None => Some((0, 1)),
    }
}

/// Builds a clean Vega-Lite v5 JSON chart specification capped at [`MAX_VEGA_LITE_DATA_POINTS`]
/// points for GPU chart rendering (e.g. `bezel_blocks`).
pub fn build_vega_lite_chart_spec(
    columns: &[String],
    rows: &[Vec<String>],
    x_col: usize,
    y_col: usize,
    kind: GridChartKind,
    title: &str,
) -> Option<String> {
    let x_field = columns.get(x_col)?;
    let y_field = columns.get(y_col)?;
    if rows.is_empty() {
        return None;
    }

    // Disambiguate field keys if x_col == y_col or both headers have identical text.
    let y_key = if x_field == y_field {
        format!("{y_field}_y")
    } else {
        y_field.clone()
    };

    let mut points: Vec<Value> = Vec::new();
    let mut x_all_numeric = true;

    for row in rows {
        if points.len() >= MAX_VEGA_LITE_DATA_POINTS {
            break;
        }
        let x_raw = row.get(x_col).map(String::as_str).unwrap_or("").trim();
        let y_raw = row.get(y_col).map(String::as_str).unwrap_or("").trim();
        let Ok(y_num) = y_raw.parse::<f64>() else {
            continue;
        };
        if !y_num.is_finite() {
            continue;
        }

        let x_val = if let Ok(x_num) = x_raw.parse::<f64>()
            && x_num.is_finite()
        {
            json!(x_num)
        } else {
            x_all_numeric = false;
            Value::String(x_raw.to_string())
        };

        let mut datum = Map::new();
        datum.insert(x_field.clone(), x_val);
        datum.insert(y_key.clone(), json!(y_num));
        points.push(Value::Object(datum));
    }

    if points.is_empty() {
        return None;
    }

    let x_type = if x_all_numeric {
        "quantitative"
    } else {
        "ordinal"
    };

    let resolved_title = if title.trim().is_empty() {
        format!("{y_field} by {x_field}")
    } else {
        title.trim().to_string()
    };

    let spec = json!({
        "$schema": "https://vega.github.io/schema/vega-lite/v5.json",
        "title": resolved_title,
        "data": {
            "values": points
        },
        "mark": {
            "type": kind.vega_mark(),
            "tooltip": true
        },
        "encoding": {
            "x": {
                "field": x_field,
                "type": x_type
            },
            "y": {
                "field": y_key,
                "type": "quantitative",
                "title": y_field
            }
        }
    });

    serde_json::to_string_pretty(&spec).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_numeric_and_text_and_filter_and_virtual_window() {
        let mut grid = DataGridModel::new(
            vec!["name".into(), "latency_ms".into()],
            vec![
                vec!["beta".into(), "100".into()],
                vec!["Alpha".into(), "20".into()],
                vec!["gamma".into(), "5.5".into()],
                vec!["delta".into(), "1000".into()],
            ],
        );

        // Numeric ascending on latency_ms: 5.5, 20, 100, 1000 (not lexicographical!)
        grid.toggle_sort(1);
        assert_eq!(
            grid.sort,
            Some(GridSort {
                column: 1,
                direction: SortDirection::Asc
            })
        );
        assert_eq!(grid.visible_row_indices(), vec![2, 1, 0, 3]);

        // Virtualized window slicing
        assert_eq!(grid.visible_window(1, 2), vec![1, 0]);
        assert_eq!(grid.visible_window(10, 5), Vec::<usize>::new());

        // Numeric descending
        grid.toggle_sort(1);
        assert_eq!(grid.visible_row_indices(), vec![3, 0, 1, 2]);

        // Cycle back to None
        grid.toggle_sort(1);
        assert_eq!(grid.sort, None);
        assert_eq!(grid.visible_row_indices(), vec![0, 1, 2, 3]);

        // Case-insensitive text sort on name
        grid.toggle_sort(0);
        assert_eq!(grid.visible_row_indices(), vec![1, 0, 3, 2]);

        // Case-insensitive filter across any cell
        grid.filter_query = "ALP".into();
        assert_eq!(grid.visible_row_indices(), vec![1]);
    }

    #[test]
    fn diff_against_previous_tracks_keyed_and_positional_changes() {
        let mut grid = DataGridModel::new(
            vec!["id".into(), "status".into(), "ms".into()],
            vec![
                vec!["u1".into(), "ok".into(), "12".into()],
                vec!["u2".into(), "ok".into(), "34".into()],
            ],
        );

        // Keyed by unique first column even when row order swaps + new row added
        grid.update_rows_with_diff(
            vec!["id".into(), "status".into(), "ms".into()],
            vec![
                vec!["u2".into(), "warn".into(), "34".into()],
                vec!["u1".into(), "ok".into(), "12".into()],
                vec!["u3".into(), "new".into(), "99".into()],
            ],
        );

        assert!(grid.changed_cells.contains(&(0, 1)));
        assert!(!grid.changed_cells.contains(&(0, 0)));
        assert!(!grid.changed_cells.contains(&(0, 2)));
        assert!(!grid.changed_cells.contains(&(1, 1)));
        assert!(grid.changed_cells.contains(&(2, 0)));
        assert!(grid.changed_cells.contains(&(2, 1)));
        assert!(grid.changed_cells.contains(&(2, 2)));

        // Positional fallback when first column has duplicate values
        let mut dup_grid = DataGridModel::new(
            vec!["group".into(), "val".into()],
            vec![
                vec!["prod".into(), "10".into()],
                vec!["prod".into(), "20".into()],
            ],
        );
        dup_grid.update_rows_with_diff(
            vec!["group".into(), "val".into()],
            vec![
                vec!["prod".into(), "10".into()],
                vec!["prod".into(), "25".into()],
            ],
        );
        assert_eq!(dup_grid.changed_cells.len(), 1);
        assert!(dup_grid.changed_cells.contains(&(1, 1)));
    }

    #[test]
    fn csv_and_json_roundtrip_and_rfc4180_parsing() {
        let raw_csv = "\u{feff}name,notes,score\r\n\"Alice, A.\",\"Line 1\n\"\"quoted\"\"\",98.5\r\nBob,simple,72\r\n";
        let grid = DataGridModel::parse_delimited(raw_csv, ',');
        assert_eq!(grid.columns, vec!["name", "notes", "score"]);
        assert_eq!(grid.rows.len(), 2);
        assert_eq!(grid.rows[0][0], "Alice, A.");
        assert_eq!(grid.rows[0][1], "Line 1\n\"quoted\"");
        assert_eq!(grid.rows[0][2], "98.5");

        let exported_csv = grid.export_csv();
        let reparsed = DataGridModel::parse_delimited(&exported_csv, ',');
        assert_eq!(reparsed.columns, grid.columns);
        assert_eq!(reparsed.rows, grid.rows);

        let exported_json = grid.export_json();
        let from_json = DataGridModel::from_json_array(&exported_json).expect("json array");
        assert_eq!(from_json.columns, grid.columns);
        assert_eq!(from_json.rows, grid.rows);
    }

    #[test]
    fn from_json_array_handles_sparse_keys_and_nested_values() {
        let raw = r#"[
            {"id": 1, "name": "api", "meta": {"region": "us"}},
            {"id": 2, "name": "web", "active": true}
        ]"#;
        let grid = DataGridModel::from_json_array(raw).expect("parse json array");
        assert_eq!(grid.columns, vec!["id", "name", "meta", "active"]);
        assert_eq!(grid.rows[0], vec!["1", "api", "{\"region\":\"us\"}", ""]);
        assert_eq!(grid.rows[1], vec!["2", "web", "", "true"]);

        assert!(DataGridModel::from_json_array("[]").is_none());
        assert!(DataGridModel::from_json_array("[1, 2, 3]").is_none());
        assert!(DataGridModel::from_json_array("{\"a\":1}").is_none());
    }

    #[test]
    fn vega_lite_column_detection_and_spec_caps_at_200_points() {
        let cols = vec!["day".into(), "requests".into(), "errors".into()];
        let mut rows = Vec::new();
        for i in 0..260 {
            rows.push(vec![
                format!("2026-01-{:03}", i + 1),
                format!("{}", 100 + i),
                format!("{}", i % 5),
            ]);
        }

        assert_eq!(detect_chartable_columns(&cols, &rows), Some((0, 1)));

        let spec_json = build_vega_lite_chart_spec(
            &cols,
            &rows,
            0,
            1,
            GridChartKind::Line,
            "Daily Requests",
        )
        .expect("vega lite spec");
        let parsed: Value = serde_json::from_str(&spec_json).expect("valid json");
        assert_eq!(
            parsed["$schema"].as_str(),
            Some("https://vega.github.io/schema/vega-lite/v5.json")
        );
        assert_eq!(parsed["mark"]["type"].as_str(), Some("line"));
        assert_eq!(parsed["encoding"]["x"]["type"].as_str(), Some("ordinal"));
        assert_eq!(
            parsed["data"]["values"].as_array().map(Vec::len),
            Some(MAX_VEGA_LITE_DATA_POINTS)
        );

        // All-numeric fallback chooses (0, 1) and quantitative X axis
        let num_cols = vec!["x".into(), "y".into()];
        let num_rows = vec![vec!["1".into(), "10".into()], vec!["2".into(), "25".into()]];
        assert_eq!(detect_chartable_columns(&num_cols, &num_rows), Some((0, 1)));
        let scatter = build_vega_lite_chart_spec(
            &num_cols,
            &num_rows,
            0,
            1,
            GridChartKind::Point,
            "",
        )
        .expect("scatter spec");
        let scatter_val: Value = serde_json::from_str(&scatter).expect("valid scatter json");
        assert_eq!(
            scatter_val["encoding"]["x"]["type"].as_str(),
            Some("quantitative")
        );
        assert_eq!(scatter_val["title"].as_str(), Some("y by x"));
    }
}
