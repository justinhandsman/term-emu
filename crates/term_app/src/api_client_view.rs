//! Arc-inspired GPU-rendered HTTP & GraphQL API Client pane (`ApiClientView`).
//!
//! Backed by the GPUI-free domain, persistence, cURL codec, environment variable
//! interpolation, and cancellable HTTP execution engine in `term_core::api_client`.

use crate::components::button::kbd_badge;
use crate::components::{
    ActionButton, ButtonVariant, IconName, ModalDialog, SegmentOption, SegmentedControl,
    SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent,
};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{Controls as _, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledText,
    Subscription, Task, TextRun, Window, canvas, div, font, relative,
};
use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use term_core::{
    ApiAuth, ApiBody, ApiCollection, ApiEnvironment, ApiHistoryEntry, ApiKeyLocation, ApiRequest,
    ApiRequestCancelHandle, ApiResponse, ApiTimings, ApiWorkspaceStore, HttpMethod, KeyValueRow,
    PaneId, SyntaxKind, execute_api_request, export_to_curl, find_template_vars, format_byte_size,
    http_status_reason, import_from_curl, load_api_store, minify_json, parse_query_params_from_url,
    prettify_json, save_api_store, tokenize_code_line,
};

const SIDEBAR_WIDTH_PX: f32 = 236.0;
const SPLIT_WIDE_WITH_SIDEBAR_PX: f32 = 900.0;
const SPLIT_WIDE_NO_SIDEBAR_PX: f32 = 700.0;
const RESPONSE_PAGE_LINES: usize = 1200;
const MAX_TABLE_ROWS: usize = 200;
const MAX_TABLE_COLS: usize = 12;
const MAX_CHART_BARS: usize = 16;

const RAW_CONTENT_TYPES: &[&str] = &[
    "text/plain",
    "application/xml",
    "text/html",
    "application/javascript",
    "text/csv",
    "application/octet-stream",
];

// ============================================================================
// Public Event Contract
// ============================================================================

#[derive(Debug, Clone)]
pub enum ApiClientViewEvent {
    Focused(PaneId),
    TitleChanged { pane_id: PaneId, title: String },
}

// ============================================================================
// Internal View State Enums & Pure Helpers
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Collections,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestTab {
    Params,
    Headers,
    Auth,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseTab {
    Pretty,
    Raw,
    Headers,
    Timeline,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KvTarget {
    Params,
    Headers,
    Form,
    EnvVars,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MethodTone {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Success,
    Info,
    Warning,
    Danger,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Success,
    Info,
    Danger,
}

#[derive(Debug, Clone)]
struct ApiToast {
    message: String,
    tone: ToastTone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum JsonValidationStatus {
    Empty,
    Valid,
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq)]
struct TimelineSegment {
    label: &'static str,
    duration_ms: f64,
    start_pct: f32,
    width_pct: f32,
    tone: StatusTone,
}

#[derive(Debug, Clone, PartialEq)]
struct JsonNumericColumn {
    name: String,
    values: Vec<(String, f64)>,
    max_abs: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct JsonTableData {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    numeric_columns: Vec<JsonNumericColumn>,
    total_rows: usize,
    source_path: Option<String>,
}

fn next_response_limit(shown: usize, total: usize) -> usize {
    shown.saturating_add(RESPONSE_PAGE_LINES).min(total)
}

struct ResponseViewCache {
    pretty_limit: usize,
    raw_limit: usize,
    pretty_lines: Vec<String>,
    raw_lines: Vec<String>,
    is_json: bool,
    json_table: Option<JsonTableData>,
    selected_chart_col: usize,
}

struct KvRowInputs {
    key_input: Entity<TextInput>,
    value_input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

struct KvEditorSpec<'a> {
    rows: &'a [KeyValueRow],
    inputs: &'a [KvRowInputs],
    target: KvTarget,
    add_label: &'static str,
    id_prefix: &'static str,
}

fn info_blue_color(bt: &BezelTheme) -> Hsla {
    bezel::theme::oklch(if bt.appearance.is_dark() { 0.74 } else { 0.52 }, 0.145, 240.0)
}

fn cyan_accent_color(bt: &BezelTheme) -> Hsla {
    bezel::theme::oklch(if bt.appearance.is_dark() { 0.75 } else { 0.52 }, 0.125, 200.0)
}

fn method_tone(method: HttpMethod) -> MethodTone {
    match method {
        HttpMethod::Get => MethodTone::Get,
        HttpMethod::Post => MethodTone::Post,
        HttpMethod::Put => MethodTone::Put,
        HttpMethod::Patch => MethodTone::Patch,
        HttpMethod::Delete => MethodTone::Delete,
        HttpMethod::Head | HttpMethod::Options => MethodTone::Muted,
    }
}

fn method_color(method: HttpMethod, bt: &BezelTheme) -> Hsla {
    match method_tone(method) {
        MethodTone::Get => bt.success,
        MethodTone::Post => {
            if bt.accent.s > 0.01 {
                bt.accent
            } else {
                info_blue_color(bt)
            }
        }
        MethodTone::Put => bt.warning,
        MethodTone::Patch => cyan_accent_color(bt),
        MethodTone::Delete => bt.danger,
        MethodTone::Muted => bt.text_muted,
    }
}

fn method_short_badge(method: HttpMethod) -> &'static str {
    match method {
        HttpMethod::Get => "GET",
        HttpMethod::Post => "POST",
        HttpMethod::Put => "PUT",
        HttpMethod::Patch => "PTCH",
        HttpMethod::Delete => "DEL",
        HttpMethod::Head => "HEAD",
        HttpMethod::Options => "OPT",
    }
}

fn status_code_tone(code: u16, has_error: bool) -> StatusTone {
    if has_error || code == 0 {
        return StatusTone::Danger;
    }
    match code {
        200..=299 => StatusTone::Success,
        300..=399 => StatusTone::Info,
        400..=499 => StatusTone::Warning,
        500..=599 => StatusTone::Danger,
        _ => StatusTone::Neutral,
    }
}

fn status_tone_color(tone: StatusTone, bt: &BezelTheme) -> Hsla {
    match tone {
        StatusTone::Success => bt.success,
        StatusTone::Info => info_blue_color(bt),
        StatusTone::Warning => bt.warning,
        StatusTone::Danger => bt.danger,
        StatusTone::Neutral => bt.text_muted,
    }
}

fn format_status_badge(code: u16, status_text: &str) -> String {
    if code == 0 {
        return "ERROR".to_string();
    }
    let reason = if status_text.trim().is_empty() {
        http_status_reason(code)
    } else {
        status_text.trim()
    };
    if reason.is_empty() {
        code.to_string()
    } else {
        format!("{code} {reason}")
    }
}

fn format_duration_ms(ms: f64) -> String {
    let clamped = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    if clamped < 1.0 && clamped > 0.0 {
        format!("{clamped:.2} ms")
    } else if clamped < 1000.0 {
        format!("{:.0} ms", clamped.round())
    } else {
        format!("{:.2} s", clamped / 1000.0)
    }
}

fn encode_display_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '&' => out.push_str("%26"),
            '=' => out.push_str("%3D"),
            '#' => out.push_str("%23"),
            '+' => out.push_str("%2B"),
            _ => out.push(ch),
        }
    }
    out
}

fn compose_display_url(base_url: &str, params: &[KeyValueRow]) -> String {
    let (clean_base, _) = parse_query_params_from_url(base_url);
    let (without_frag, fragment) = match clean_base.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (clean_base.as_str(), None),
    };

    let enabled_pairs: Vec<String> = params
        .iter()
        .filter(|row| row.enabled && !row.key.trim().is_empty())
        .map(|row| {
            format!(
                "{}={}",
                encode_display_query_component(row.key.trim()),
                encode_display_query_component(&row.value)
            )
        })
        .collect();

    let mut out = without_frag.to_string();
    if !enabled_pairs.is_empty() {
        out.push('?');
        out.push_str(&enabled_pairs.join("&"));
    }
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    out
}

fn compact_history_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return "(no url)".to_string();
    }
    let stripped = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let no_trailing = stripped.trim_end_matches('/');
    if no_trailing.is_empty() {
        trimmed.to_string()
    } else {
        no_trailing.to_string()
    }
}

fn validate_json_status(raw: &str) -> JsonValidationStatus {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return JsonValidationStatus::Empty;
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(_) => JsonValidationStatus::Valid,
        Err(err) => JsonValidationStatus::Invalid(err.to_string()),
    }
}

fn compute_timeline_segments(timings: &ApiTimings) -> Vec<TimelineSegment> {
    let dns = if timings.dns_ms.is_finite() {
        timings.dns_ms.max(0.0)
    } else {
        0.0
    };
    let connect = if timings.connect_ms.is_finite() {
        timings.connect_ms.max(0.0)
    } else {
        0.0
    };
    let tls = if timings.tls_ms.is_finite() {
        timings.tls_ms.max(0.0)
    } else {
        0.0
    };
    let pre_ttfb = dns + connect + tls;
    let ttfb_cum = if timings.ttfb_ms.is_finite() {
        timings.ttfb_ms.max(0.0)
    } else {
        0.0
    };
    let server_wait = (ttfb_cum - pre_ttfb).max(0.0);
    let transfer_start = ttfb_cum.max(pre_ttfb);
    let total = if timings.total_ms.is_finite() {
        timings.total_ms.max(transfer_start)
    } else {
        transfer_start
    };
    let download = (total - transfer_start).max(0.0);

    let denom = total.max(0.001);
    let mk = |label: &'static str, start: f64, dur: f64, tone: StatusTone| -> TimelineSegment {
        let start_pct = ((start / denom) as f32).clamp(0.0, 1.0);
        let max_w = (1.0 - start_pct).max(0.0);
        let width_pct = if dur > 0.0 {
            ((dur / denom) as f32).clamp(0.0, max_w)
        } else {
            0.0
        };
        TimelineSegment {
            label,
            duration_ms: dur,
            start_pct,
            width_pct,
            tone,
        }
    };

    vec![
        mk("DNS Lookup", 0.0, dns, StatusTone::Info),
        mk("TCP Connect", dns, connect, StatusTone::Warning),
        mk("TLS Handshake", dns + connect, tls, StatusTone::Neutral),
        mk("Server Wait (TTFB)", pre_ttfb, server_wait, StatusTone::Success),
        mk("Content Download", transfer_start, download, StatusTone::Info),
    ]
}

fn json_cell_display(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(arr) => format!("[{} items]", arr.len()),
        serde_json::Value::Object(map) => format!("{{{} keys}}", map.len()),
    }
}

fn extract_json_table(body: &str) -> Option<JsonTableData> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(trimmed).ok()?;

    let (items, source_path): (&[serde_json::Value], Option<String>) = match &parsed {
        serde_json::Value::Array(arr) => (arr.as_slice(), None),
        serde_json::Value::Object(map) => {
            // Support common REST envelopes like {"data": [...]}, {"items": [...]}, {"results": [...]}.
            let preferred_keys = ["data", "items", "results", "records", "rows", "entries"];
            let mut found = None;
            for key in preferred_keys {
                if let Some(serde_json::Value::Array(arr)) = map.get(key)
                    && arr.iter().any(serde_json::Value::is_object)
                {
                    found = Some((arr.as_slice(), Some(key.to_string())));
                    break;
                }
            }
            if found.is_none() {
                for (k, v) in map {
                    if let serde_json::Value::Array(arr) = v
                        && arr.iter().any(serde_json::Value::is_object)
                    {
                        found = Some((arr.as_slice(), Some(k.clone())));
                        break;
                    }
                }
            }
            found?
        }
        _ => return None,
    };

    let objects: Vec<&serde_json::Map<String, serde_json::Value>> =
        items.iter().filter_map(|v| v.as_object()).collect();
    if objects.is_empty() {
        return None;
    }

    let total_rows = objects.len();
    let mut col_set: BTreeSet<String> = BTreeSet::new();
    let mut ordered_cols: Vec<String> = Vec::new();
    for obj in objects.iter().take(MAX_TABLE_ROWS) {
        for key in obj.keys() {
            if col_set.insert(key.clone()) {
                ordered_cols.push(key.clone());
                if ordered_cols.len() >= MAX_TABLE_COLS {
                    break;
                }
            }
        }
        if ordered_cols.len() >= MAX_TABLE_COLS {
            break;
        }
    }

    if ordered_cols.is_empty() {
        return None;
    }

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(total_rows.min(MAX_TABLE_ROWS));
    for obj in objects.iter().take(MAX_TABLE_ROWS) {
        let row = ordered_cols
            .iter()
            .map(|col| {
                obj.get(col)
                    .map(json_cell_display)
                    .unwrap_or_else(|| "—".to_string())
            })
            .collect();
        rows.push(row);
    }

    // Identify a friendly row label column (first string-like key such as name/title/id).
    let label_col_name = ordered_cols
        .iter()
        .find(|c| {
            let l = c.to_ascii_lowercase();
            matches!(l.as_str(), "name" | "title" | "label" | "key" | "path" | "host" | "id")
        })
        .cloned()
        .or_else(|| ordered_cols.first().cloned());

    let mut numeric_columns = Vec::new();
    for col_name in &ordered_cols {
        let mut values: Vec<(String, f64)> = Vec::new();
        let mut max_abs = 0.0_f64;
        for (row_idx, obj) in objects.iter().take(MAX_CHART_BARS).enumerate() {
            if let Some(num) = obj.get(col_name).and_then(|v| v.as_f64())
                && num.is_finite()
            {
                let row_label = label_col_name
                    .as_deref()
                    .and_then(|lk| obj.get(lk))
                    .map(json_cell_display)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("#{}", row_idx + 1));
                max_abs = max_abs.max(num.abs());
                values.push((row_label, num));
            }
        }
        if values.len() >= 2 && max_abs > 0.0 {
            numeric_columns.push(JsonNumericColumn {
                name: col_name.clone(),
                values,
                max_abs,
            });
        }
    }

    Some(JsonTableData {
        columns: ordered_cols,
        rows,
        numeric_columns,
        total_rows,
        source_path,
    })
}

fn build_response_view_cache(resp: &ApiResponse) -> ResponseViewCache {
    let is_json = resp.pretty_body.is_some()
        || resp.content_type.to_ascii_lowercase().contains("json");
    let pretty_src = resp.pretty_body.as_deref().unwrap_or(&resp.body);
    let pretty_lines = pretty_src
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let raw_lines = resp.body.lines().map(str::to_string).collect::<Vec<_>>();
    let json_table = extract_json_table(&resp.body);
    ResponseViewCache {
        pretty_limit: RESPONSE_PAGE_LINES,
        raw_limit: RESPONSE_PAGE_LINES,
        pretty_lines,
        raw_lines,
        is_json,
        json_table,
        selected_chart_col: 0,
    }
}

fn syntax_color(kind: SyntaxKind, bt: &BezelTheme) -> Hsla {
    match kind {
        SyntaxKind::Plain => bt.text,
        SyntaxKind::Keyword => bt.syntax.keyword,
        SyntaxKind::TypeName => bt.syntax.type_name,
        SyntaxKind::StringLit => bt.syntax.string,
        SyntaxKind::Number => bt.syntax.number,
        SyntaxKind::Comment => bt.syntax.comment,
        SyntaxKind::Function => bt.syntax.function,
        SyntaxKind::Macro => bt.syntax.macro_name,
    }
}

fn highlight_response_line(
    line: &str,
    is_json: bool,
    query_lower: &str,
    bt: &BezelTheme,
) -> Vec<TextRun> {
    let mono = font(ui_font_mono(bt));
    if line.is_empty() {
        return vec![TextRun {
            len: 0,
            font: mono,
            color: bt.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let tokens = tokenize_code_line(line, if is_json { "json" } else { "text" });
    let mut base_spans: Vec<(std::ops::Range<usize>, Hsla)> = Vec::with_capacity(tokens.len());
    let mut offset = 0usize;
    let colon_pos = if is_json { line.find(':') } else { None };
    for tok in tokens {
        let len = tok.text.len();
        let end = (offset + len).min(line.len());
        if offset < end && line.is_char_boundary(offset) && line.is_char_boundary(end) {
            let mut color = syntax_color(tok.kind, bt);
            if is_json
                && tok.kind == SyntaxKind::StringLit
                && colon_pos.is_some_and(|c| end <= c)
            {
                color = bt.syntax.function;
            }
            base_spans.push((offset..end, color));
        }
        offset = end;
    }

    // Find ASCII case-insensitive search highlight ranges when a search query is active.
    let mut match_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    if !query_lower.is_empty() && line.is_ascii() && query_lower.is_ascii() {
        let lower_line = line.to_ascii_lowercase();
        let mut search_from = 0usize;
        while let Some(pos) = lower_line[search_from..].find(query_lower) {
            let abs_start = search_from + pos;
            let abs_end = abs_start + query_lower.len();
            if abs_end <= line.len()
                && line.is_char_boundary(abs_start)
                && line.is_char_boundary(abs_end)
            {
                match_ranges.push(abs_start..abs_end);
            }
            search_from = abs_end.max(abs_start + 1);
            if search_from >= lower_line.len() {
                break;
            }
        }
    }

    let mut bounds: Vec<usize> = Vec::with_capacity(base_spans.len() * 2 + match_ranges.len() * 2 + 2);
    bounds.push(0);
    bounds.push(line.len());
    for (r, _) in &base_spans {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    for r in &match_ranges {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    bounds.sort_unstable();
    bounds.dedup();

    let match_bg = if bt.accent.s > 0.01 {
        bt.accent.opacity(0.28)
    } else {
        bt.warning.opacity(0.28)
    };

    let mut runs: Vec<TextRun> = Vec::with_capacity(bounds.len());
    for pair in bounds.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if a >= b {
            continue;
        }
        let color = base_spans
            .iter()
            .find(|(r, _)| r.start <= a && r.end >= b)
            .map(|(_, c)| *c)
            .unwrap_or(bt.text);
        let bg = if match_ranges.iter().any(|r| r.start <= a && r.end >= b) {
            Some(match_bg)
        } else {
            None
        };
        if let Some(last) = runs.last_mut()
            && last.color == color
            && last.background_color == bg
        {
            last.len += b - a;
            continue;
        }
        runs.push(TextRun {
            len: b - a,
            font: mono.clone(),
            color,
            background_color: bg,
            underline: None,
            strikethrough: None,
        });
    }

    if runs.is_empty() {
        runs.push(TextRun {
            len: line.len(),
            font: mono,
            color: bt.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

fn format_compact_number(val: f64) -> String {
    if !val.is_finite() {
        return "0".to_string();
    }
    if (val - val.round()).abs() < 1e-6 && val.abs() < 1e12 {
        format!("{}", val.round() as i64)
    } else {
        format!("{val:.2}")
    }
}

// ============================================================================
// ApiClientView
// ============================================================================

pub struct ApiClientView {
    pane_id: PaneId,
    root_dir: PathBuf,
    store: ApiWorkspaceStore,
    dirty: bool,
    sidebar_open: bool,
    sidebar_tab: SidebarTab,
    collapsed_collections: HashSet<String>,
    request_tab: RequestTab,
    response_tab: ResponseTab,
    method_popup: Popup<()>,
    env_popup: Popup<()>,
    raw_ct_popup: Popup<()>,
    show_import_curl_modal: bool,
    curl_import_error: Option<String>,
    show_env_modal: bool,
    editing_env_id: Option<String>,
    show_new_collection_bar: bool,
    auth_api_key_location: ApiKeyLocation,
    raw_content_type: String,
    in_flight: bool,
    request_generation: u64,
    cancel_handle: Option<ApiRequestCancelHandle>,
    in_flight_started_at: Option<Instant>,
    last_response: Option<ApiResponse>,
    response_cache: Option<ResponseViewCache>,
    toast: Option<ApiToast>,
    pane_width_px: Rc<Cell<f32>>,
    syncing_inputs: bool,

    request_name_input: Entity<TextInput>,
    url_input: Entity<TextInput>,
    sidebar_search_input: Entity<TextInput>,
    response_search_input: Entity<TextInput>,
    new_collection_input: Entity<TextInput>,
    curl_import_area: Entity<TextArea>,

    param_rows: Vec<KvRowInputs>,
    header_rows: Vec<KvRowInputs>,
    form_rows: Vec<KvRowInputs>,

    auth_bearer_input: Entity<TextInput>,
    auth_basic_user_input: Entity<TextInput>,
    auth_basic_pass_input: Entity<TextInput>,
    auth_api_key_input: Entity<TextInput>,
    auth_api_val_input: Entity<TextInput>,

    json_body_area: Entity<TextArea>,
    gql_query_area: Entity<TextArea>,
    gql_vars_area: Entity<TextArea>,
    raw_body_area: Entity<TextArea>,

    env_name_input: Entity<TextInput>,
    env_var_rows: Vec<KvRowInputs>,

    focus_handle: FocusHandle,
    _exec_task: Option<Task<()>>,
    _toast_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ApiClientViewEvent> for ApiClientView {}

impl Focusable for ApiClientView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Drop for ApiClientView {
    fn drop(&mut self) {
        if let Some(handle) = self.cancel_handle.take() {
            handle.cancel();
        }
        self._exec_task = None;
        self._toast_task = None;
    }
}

impl ApiClientView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let store = load_api_store(&root_dir);
        let editing_env_id = store
            .active_environment_id
            .clone()
            .or_else(|| store.environments.first().map(|e| e.id.clone()));

        let request_name_input = cx.new(|cx| {
            TextInput::new("Request name", cx)
                .with_font_size(px(12.5))
                .with_font_weight(FontWeight::MEDIUM)
        });
        let url_input = cx.new(|cx| {
            TextInput::new("https://api.example.com/v1/resource", cx)
                .with_font_size(px(12.5))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });
        let sidebar_search_input = cx.new(|cx| {
            TextInput::new("Filter requests…", cx).with_font_size(px(11.5))
        });
        let response_search_input = cx.new(|cx| {
            TextInput::new("Filter response lines…", cx)
                .with_font_size(px(11.5))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });
        let new_collection_input = cx.new(|cx| {
            TextInput::new("Collection name…", cx).with_font_size(px(11.5))
        });
        let curl_import_area = cx.new(|cx| {
            TextArea::new(
                "curl -X POST 'https://api.example.com/v1/items' \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"name\": \"demo\"}'",
                cx,
            )
            .monospace(true)
            .with_font_size(px(12.0))
            .min_height(px(140.0))
            .max_height(px(260.0))
            .submit_mode(SubmitMode::CmdEnter)
        });

        let auth_bearer_input = cx.new(|cx| {
            TextInput::new("Paste token or {{api_token}}", cx)
                .with_font_size(px(12.0))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });
        let auth_basic_user_input = cx.new(|cx| {
            TextInput::new("Username", cx)
                .with_font_size(px(12.0))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });
        let auth_basic_pass_input = cx.new(|cx| {
            TextInput::new("Password", cx)
                .with_font_size(px(12.0))
                .with_font_family(crate::theme::UI_FONT_MONO)
                .masked(true)
        });
        let auth_api_key_input = cx.new(|cx| {
            TextInput::new("X-API-Key", cx)
                .with_font_size(px(12.0))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });
        let auth_api_val_input = cx.new(|cx| {
            TextInput::new("Value or {{api_key}}", cx)
                .with_font_size(px(12.0))
                .with_font_family(crate::theme::UI_FONT_MONO)
        });

        let json_body_area = cx.new(|cx| {
            TextArea::new("{\n  \"key\": \"value\"\n}", cx)
                .monospace(true)
                .with_font_size(px(12.0))
                .syntax_language(Some("json".to_string()))
                .show_line_numbers(true)
                .fill_height(true)
                .min_height(px(140.0))
                .submit_mode(SubmitMode::CmdEnter)
        });
        let gql_query_area = cx.new(|cx| {
            TextArea::new("query {\n  viewer {\n    id\n    name\n  }\n}", cx)
                .monospace(true)
                .with_font_size(px(12.0))
                .show_line_numbers(true)
                .fill_height(true)
                .min_height(px(120.0))
                .submit_mode(SubmitMode::CmdEnter)
        });
        let gql_vars_area = cx.new(|cx| {
            TextArea::new("{\n  \"limit\": 10\n}", cx)
                .monospace(true)
                .with_font_size(px(12.0))
                .syntax_language(Some("json".to_string()))
                .show_line_numbers(true)
                .fill_height(true)
                .min_height(px(88.0))
                .submit_mode(SubmitMode::CmdEnter)
        });
        let raw_body_area = cx.new(|cx| {
            TextArea::new("Raw request payload…", cx)
                .monospace(true)
                .with_font_size(px(12.0))
                .show_line_numbers(true)
                .fill_height(true)
                .min_height(px(140.0))
                .submit_mode(SubmitMode::CmdEnter)
        });

        let env_name_input = cx.new(|cx| {
            TextInput::new("Environment name", cx)
                .with_font_size(px(12.5))
                .with_font_weight(FontWeight::MEDIUM)
        });

        let mut subscriptions = Vec::new();
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }
        if cx.has_global::<AppThemeState>() {
            subscriptions.push(cx.observe_global::<AppThemeState>(|_, cx| cx.notify()));
        }

        subscriptions.push(cx.subscribe(&request_name_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextInputEvent::Changed => {
                    let val = input.read(cx).value().to_string();
                    if let Some(req) = this.store.active_request_mut() {
                        req.name = val;
                        this.dirty = true;
                        this.emit_title_changed(cx);
                        cx.notify();
                    }
                }
                TextInputEvent::Submit => {
                    this.save_store_with_toast(cx);
                }
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&url_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextInputEvent::Changed => {
                    let val = input.read(cx).value().to_string();
                    this.apply_url_input_change(&val, cx);
                }
                TextInputEvent::Submit => {
                    this.send_active_request(cx);
                }
                TextInputEvent::Cancel => {
                    this.close_all_popovers(cx);
                }
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&sidebar_search_input, |_, _, event, cx| {
            if matches!(event, TextInputEvent::Changed | TextInputEvent::Cancel) {
                cx.notify();
            }
        }));

        subscriptions.push(cx.subscribe(&response_search_input, |this, _, event, cx| {
            if matches!(event, TextInputEvent::Changed | TextInputEvent::Cancel) {
                if let Some(cache) = this.response_cache.as_mut() {
                    cache.pretty_limit = RESPONSE_PAGE_LINES;
                }
                cx.notify();
            }
        }));

        subscriptions.push(cx.subscribe(&new_collection_input, |this, _, event, cx| {
            match event {
                TextInputEvent::Submit => this.commit_new_collection(cx),
                TextInputEvent::Cancel => {
                    this.show_new_collection_bar = false;
                    cx.notify();
                }
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&curl_import_area, |this, _, event, cx| {
            match event {
                TextAreaEvent::Changed => {
                    if this.curl_import_error.is_some() {
                        this.curl_import_error = None;
                        cx.notify();
                    }
                }
                TextAreaEvent::Submit => this.submit_import_curl(cx),
                TextAreaEvent::Cancel => {
                    this.show_import_curl_modal = false;
                    this.curl_import_error = None;
                    cx.notify();
                }
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&auth_bearer_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(event, TextInputEvent::Changed) {
                let token = input.read(cx).value().to_string();
                if let Some(req) = this.store.active_request_mut() {
                    req.auth = ApiAuth::Bearer { token };
                    this.dirty = true;
                    cx.notify();
                }
            } else if matches!(event, TextInputEvent::Submit) {
                this.send_active_request(cx);
            }
        }));

        subscriptions.push(cx.subscribe(&auth_basic_user_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(event, TextInputEvent::Changed) {
                let username = input.read(cx).value().to_string();
                let password = this.auth_basic_pass_input.read(cx).value().to_string();
                if let Some(req) = this.store.active_request_mut() {
                    req.auth = ApiAuth::Basic { username, password };
                    this.dirty = true;
                    cx.notify();
                }
            } else if matches!(event, TextInputEvent::Submit) {
                this.send_active_request(cx);
            }
        }));

        subscriptions.push(cx.subscribe(&auth_basic_pass_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(event, TextInputEvent::Changed) {
                let username = this.auth_basic_user_input.read(cx).value().to_string();
                let password = input.read(cx).value().to_string();
                if let Some(req) = this.store.active_request_mut() {
                    req.auth = ApiAuth::Basic { username, password };
                    this.dirty = true;
                    cx.notify();
                }
            } else if matches!(event, TextInputEvent::Submit) {
                this.send_active_request(cx);
            }
        }));

        subscriptions.push(cx.subscribe(&auth_api_key_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(event, TextInputEvent::Changed) {
                let key = input.read(cx).value().to_string();
                let value = this.auth_api_val_input.read(cx).value().to_string();
                let location = this.auth_api_key_location;
                if let Some(req) = this.store.active_request_mut() {
                    req.auth = ApiAuth::ApiKey {
                        key,
                        value,
                        location,
                    };
                    this.dirty = true;
                    cx.notify();
                }
            } else if matches!(event, TextInputEvent::Submit) {
                this.send_active_request(cx);
            }
        }));

        subscriptions.push(cx.subscribe(&auth_api_val_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            if matches!(event, TextInputEvent::Changed) {
                let key = this.auth_api_key_input.read(cx).value().to_string();
                let value = input.read(cx).value().to_string();
                let location = this.auth_api_key_location;
                if let Some(req) = this.store.active_request_mut() {
                    req.auth = ApiAuth::ApiKey {
                        key,
                        value,
                        location,
                    };
                    this.dirty = true;
                    cx.notify();
                }
            } else if matches!(event, TextInputEvent::Submit) {
                this.send_active_request(cx);
            }
        }));

        subscriptions.push(cx.subscribe(&json_body_area, |this, area, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextAreaEvent::Changed => {
                    let content = area.read(cx).value().to_string();
                    if let Some(req) = this.store.active_request_mut() {
                        req.body = ApiBody::Json { content };
                        this.dirty = true;
                        cx.notify();
                    }
                }
                TextAreaEvent::Submit => this.send_active_request(cx),
                TextAreaEvent::Cancel => {}
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&gql_query_area, |this, area, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextAreaEvent::Changed => {
                    let query = area.read(cx).value().to_string();
                    let variables = this.gql_vars_area.read(cx).value().to_string();
                    if let Some(req) = this.store.active_request_mut() {
                        req.body = ApiBody::GraphQL { query, variables };
                        this.dirty = true;
                        cx.notify();
                    }
                }
                TextAreaEvent::Submit => this.send_active_request(cx),
                TextAreaEvent::Cancel => {}
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&gql_vars_area, |this, area, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextAreaEvent::Changed => {
                    let query = this.gql_query_area.read(cx).value().to_string();
                    let variables = area.read(cx).value().to_string();
                    if let Some(req) = this.store.active_request_mut() {
                        req.body = ApiBody::GraphQL { query, variables };
                        this.dirty = true;
                        cx.notify();
                    }
                }
                TextAreaEvent::Submit => this.send_active_request(cx),
                TextAreaEvent::Cancel => {}
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&raw_body_area, |this, area, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextAreaEvent::Changed => {
                    let content = area.read(cx).value().to_string();
                    let content_type = this.raw_content_type.clone();
                    if let Some(req) = this.store.active_request_mut() {
                        req.body = ApiBody::Raw {
                            content,
                            content_type,
                        };
                        this.dirty = true;
                        cx.notify();
                    }
                }
                TextAreaEvent::Submit => this.send_active_request(cx),
                TextAreaEvent::Cancel => {}
                _ => {}
            }
        }));

        subscriptions.push(cx.subscribe(&env_name_input, |this, input, event, cx| {
            if this.syncing_inputs {
                return;
            }
            match event {
                TextInputEvent::Changed => {
                    let name = input.read(cx).value().to_string();
                    if let Some(env_id) = this.editing_env_id.clone()
                        && let Some(env) =
                            this.store.environments.iter_mut().find(|e| e.id == env_id)
                    {
                        env.name = name;
                        this.persist_store_quiet();
                        cx.notify();
                    }
                }
                TextInputEvent::Cancel => {
                    this.show_env_modal = false;
                    cx.notify();
                }
                _ => {}
            }
        }));

        let mut view = Self {
            pane_id,
            root_dir,
            store,
            dirty: false,
            sidebar_open: true,
            sidebar_tab: SidebarTab::Collections,
            collapsed_collections: HashSet::new(),
            request_tab: RequestTab::Params,
            response_tab: ResponseTab::Pretty,
            method_popup: Popup::default(),
            env_popup: Popup::default(),
            raw_ct_popup: Popup::default(),
            show_import_curl_modal: false,
            curl_import_error: None,
            show_env_modal: false,
            editing_env_id,
            show_new_collection_bar: false,
            auth_api_key_location: ApiKeyLocation::Header,
            raw_content_type: "text/plain".to_string(),
            in_flight: false,
            request_generation: 0,
            cancel_handle: None,
            in_flight_started_at: None,
            last_response: None,
            response_cache: None,
            toast: None,
            pane_width_px: Rc::new(Cell::new(0.0)),
            syncing_inputs: false,
            request_name_input,
            url_input,
            sidebar_search_input,
            response_search_input,
            new_collection_input,
            curl_import_area,
            param_rows: Vec::new(),
            header_rows: Vec::new(),
            form_rows: Vec::new(),
            auth_bearer_input,
            auth_basic_user_input,
            auth_basic_pass_input,
            auth_api_key_input,
            auth_api_val_input,
            json_body_area,
            gql_query_area,
            gql_vars_area,
            raw_body_area,
            env_name_input,
            env_var_rows: Vec::new(),
            focus_handle,
            _exec_task: None,
            _toast_task: None,
            _subscriptions: subscriptions,
        };

        view.sync_editors_from_active_request(cx);
        view.sync_env_editor_inputs(cx);
        view
    }

    #[allow(dead_code)]
    pub fn pane_id(&self) -> PaneId {
        self.pane_id
    }

    #[allow(dead_code)]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    #[allow(dead_code)]
    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        cx.emit(ApiClientViewEvent::Focused(self.pane_id));
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn set_root_dir(&mut self, root_dir: PathBuf, cx: &mut Context<Self>) {
        if self.root_dir == root_dir {
            return;
        }
        self.cancel_in_flight_quiet();
        self.root_dir = root_dir;
        self.store = load_api_store(&self.root_dir);
        self.dirty = false;
        self.last_response = None;
        self.response_cache = None;
        self.editing_env_id = self
            .store
            .active_environment_id
            .clone()
            .or_else(|| self.store.environments.first().map(|e| e.id.clone()));
        self.sync_editors_from_active_request(cx);
        self.sync_env_editor_inputs(cx);
        self.emit_title_changed(cx);
        cx.notify();
    }

    pub fn summary_title(&self) -> String {
        if let Some(req) = self.store.active_request() {
            let name = req.name.trim();
            if name.is_empty() {
                format!("{} Request", req.method.as_str())
            } else {
                format!("{} {}", req.method.as_str(), name)
            }
        } else {
            "API Client".to_string()
        }
    }

    fn emit_title_changed(&self, cx: &mut Context<Self>) {
        cx.emit(ApiClientViewEvent::TitleChanged {
            pane_id: self.pane_id,
            title: self.summary_title(),
        });
    }

    fn show_toast(&mut self, message: impl Into<String>, tone: ToastTone, cx: &mut Context<Self>) {
        self.toast = Some(ApiToast {
            message: message.into(),
            tone,
        });
        self._toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2400))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn persist_store_quiet(&mut self) {
        if save_api_store(&self.root_dir, &self.store).is_ok() {
            self.dirty = false;
        }
    }

    fn save_store_with_toast(&mut self, cx: &mut Context<Self>) {
        match save_api_store(&self.root_dir, &self.store) {
            Ok(()) => {
                self.dirty = false;
                self.show_toast("Saved API workspace", ToastTone::Success, cx);
            }
            Err(err) => {
                self.show_toast(format!("Save failed: {err}"), ToastTone::Danger, cx);
            }
        }
    }

    fn close_all_popovers(&mut self, cx: &mut Context<Self>) {
        if self.method_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.method_popup);
        }
        if self.env_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.env_popup);
        }
        if self.raw_ct_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.raw_ct_popup);
        }
    }

    fn build_kv_inputs(
        &self,
        rows: &[KeyValueRow],
        target: KvTarget,
        key_placeholder: &'static str,
        val_placeholder: &'static str,
        cx: &mut Context<Self>,
    ) -> Vec<KvRowInputs> {
        rows.iter()
            .map(|row| {
                let row_id = row.id.clone();
                let key_val = row.key.clone();
                let value_val = row.value.clone();
                let key_input = cx.new(|cx| {
                    let mut input = TextInput::new(key_placeholder, cx)
                        .with_font_size(px(11.5))
                        .with_font_family(crate::theme::UI_FONT_MONO);
                    input.set_value(key_val, cx);
                    input
                });
                let value_input = cx.new(|cx| {
                    let mut input = TextInput::new(val_placeholder, cx)
                        .with_font_size(px(11.5))
                        .with_font_family(crate::theme::UI_FONT_MONO);
                    input.set_value(value_val, cx);
                    input
                });

                let id_for_key = row_id.clone();
                let sub_k = cx.subscribe(&key_input, move |this, input, event, cx| {
                    if this.syncing_inputs {
                        return;
                    }
                    match event {
                        TextInputEvent::Changed => {
                            let val = input.read(cx).value().to_string();
                            this.update_kv_cell(target, &id_for_key, true, val, cx);
                        }
                        TextInputEvent::Submit if target != KvTarget::EnvVars => {
                            this.send_active_request(cx);
                        }
                        TextInputEvent::Cancel if target == KvTarget::EnvVars => {
                            this.show_env_modal = false;
                            cx.notify();
                        }
                        _ => {}
                    }
                });

                let id_for_val = row_id.clone();
                let sub_v = cx.subscribe(&value_input, move |this, input, event, cx| {
                    if this.syncing_inputs {
                        return;
                    }
                    match event {
                        TextInputEvent::Changed => {
                            let val = input.read(cx).value().to_string();
                            this.update_kv_cell(target, &id_for_val, false, val, cx);
                        }
                        TextInputEvent::Submit if target != KvTarget::EnvVars => {
                            this.send_active_request(cx);
                        }
                        TextInputEvent::Cancel if target == KvTarget::EnvVars => {
                            this.show_env_modal = false;
                            cx.notify();
                        }
                        _ => {}
                    }
                });

                KvRowInputs {
                    key_input,
                    value_input,
                    _subscriptions: vec![sub_k, sub_v],
                }
            })
            .collect()
    }

    fn sync_editors_from_active_request(&mut self, cx: &mut Context<Self>) {
        self.syncing_inputs = true;

        // Always reset ALL auth and body inputs before populating the active request's
        // specific variants so credentials and payloads never bleed across requests.
        self.auth_bearer_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.auth_basic_user_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.auth_basic_pass_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.auth_api_key_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.auth_api_val_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.auth_api_key_location = ApiKeyLocation::Header;

        self.json_body_area
            .update(cx, |a, cx| a.set_value_clean("", cx));
        self.gql_query_area
            .update(cx, |a, cx| a.set_value_clean("", cx));
        self.gql_vars_area
            .update(cx, |a, cx| a.set_value_clean("{}", cx));
        self.raw_body_area
            .update(cx, |a, cx| a.set_value_clean("", cx));
        self.raw_content_type = "text/plain".to_string();
        self.form_rows.clear();

        let active = self.store.active_request().cloned();
        if let Some(req) = active {
            let display_url = compose_display_url(&req.url, &req.params);
            self.request_name_input
                .update(cx, |i, cx| i.set_value(req.name.clone(), cx));
            self.url_input
                .update(cx, |i, cx| i.set_value(display_url, cx));

            self.param_rows =
                self.build_kv_inputs(&req.params, KvTarget::Params, "param", "value", cx);
            self.header_rows =
                self.build_kv_inputs(&req.headers, KvTarget::Headers, "Header-Name", "value", cx);

            match &req.auth {
                ApiAuth::None => {}
                ApiAuth::Bearer { token } => {
                    self.auth_bearer_input
                        .update(cx, |i, cx| i.set_value(token.clone(), cx));
                }
                ApiAuth::Basic { username, password } => {
                    self.auth_basic_user_input
                        .update(cx, |i, cx| i.set_value(username.clone(), cx));
                    self.auth_basic_pass_input
                        .update(cx, |i, cx| i.set_value(password.clone(), cx));
                }
                ApiAuth::ApiKey {
                    key,
                    value,
                    location,
                } => {
                    self.auth_api_key_location = *location;
                    self.auth_api_key_input
                        .update(cx, |i, cx| i.set_value(key.clone(), cx));
                    self.auth_api_val_input
                        .update(cx, |i, cx| i.set_value(value.clone(), cx));
                }
            }

            match &req.body {
                ApiBody::None => {}
                ApiBody::Json { content } => {
                    self.json_body_area
                        .update(cx, |a, cx| a.set_value_clean(content.clone(), cx));
                }
                ApiBody::GraphQL { query, variables } => {
                    self.gql_query_area
                        .update(cx, |a, cx| a.set_value_clean(query.clone(), cx));
                    self.gql_vars_area
                        .update(cx, |a, cx| a.set_value_clean(variables.clone(), cx));
                }
                ApiBody::FormUrlEncoded { rows } => {
                    self.form_rows =
                        self.build_kv_inputs(rows, KvTarget::Form, "field", "value", cx);
                }
                ApiBody::Raw {
                    content,
                    content_type,
                } => {
                    self.raw_content_type = if content_type.trim().is_empty() {
                        "text/plain".to_string()
                    } else {
                        content_type.clone()
                    };
                    self.raw_body_area
                        .update(cx, |a, cx| a.set_value_clean(content.clone(), cx));
                }
            }
        } else {
            self.request_name_input
                .update(cx, |i, cx| i.set_value("", cx));
            self.url_input.update(cx, |i, cx| i.set_value("", cx));
            self.param_rows.clear();
            self.header_rows.clear();
        }
        self.syncing_inputs = false;
    }

    fn sync_url_from_params(&mut self, cx: &mut Context<Self>) {
        if let Some(req) = self.store.active_request() {
            let display = compose_display_url(&req.url, &req.params);
            self.syncing_inputs = true;
            self.url_input.update(cx, |i, cx| i.set_value(display, cx));
            self.syncing_inputs = false;
        }
    }

    fn apply_url_input_change(&mut self, raw_url: &str, cx: &mut Context<Self>) {
        let (base, parsed_params) = parse_query_params_from_url(raw_url);
        let has_query = raw_url.contains('?');
        let mut rebuild_params = None;
        if let Some(req) = self.store.active_request_mut() {
            req.url = base;
            if has_query {
                let disabled_rows: Vec<KeyValueRow> = req
                    .params
                    .iter()
                    .filter(|r| !r.enabled)
                    .cloned()
                    .collect();
                let mut merged = parsed_params;
                merged.extend(disabled_rows);
                req.params = merged;
                rebuild_params = Some(req.params.clone());
            } else {
                // User cleared query string from URL bar: remove enabled params while keeping disabled ones.
                let had_enabled = req.params.iter().any(|r| r.enabled && !r.key.trim().is_empty());
                if had_enabled {
                    req.params.retain(|r| !r.enabled);
                    rebuild_params = Some(req.params.clone());
                }
            }
            self.dirty = true;
        }
        if let Some(rows) = rebuild_params {
            self.param_rows =
                self.build_kv_inputs(&rows, KvTarget::Params, "param", "value", cx);
        }
        cx.notify();
    }

    fn sync_env_editor_inputs(&mut self, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let selected_env = self
            .editing_env_id
            .as_deref()
            .and_then(|id| self.store.environments.iter().find(|e| e.id == id))
            .cloned()
            .or_else(|| self.store.environments.first().cloned());

        if let Some(env) = selected_env {
            self.editing_env_id = Some(env.id.clone());
            self.env_name_input
                .update(cx, |i, cx| i.set_value(env.name.clone(), cx));
            self.env_var_rows =
                self.build_kv_inputs(&env.variables, KvTarget::EnvVars, "variable_name", "value", cx);
        } else {
            self.editing_env_id = None;
            self.env_name_input.update(cx, |i, cx| i.set_value("", cx));
            self.env_var_rows.clear();
        }
        self.syncing_inputs = false;
    }

    fn update_kv_cell(
        &mut self,
        target: KvTarget,
        row_id: &str,
        is_key: bool,
        new_value: String,
        cx: &mut Context<Self>,
    ) {
        match target {
            KvTarget::Params => {
                if let Some(req) = self.store.active_request_mut()
                    && let Some(row) = req.params.iter_mut().find(|r| r.id == row_id)
                {
                    if is_key {
                        row.key = new_value;
                    } else {
                        row.value = new_value;
                    }
                    self.dirty = true;
                }
                self.sync_url_from_params(cx);
            }
            KvTarget::Headers => {
                if let Some(req) = self.store.active_request_mut()
                    && let Some(row) = req.headers.iter_mut().find(|r| r.id == row_id)
                {
                    if is_key {
                        row.key = new_value;
                    } else {
                        row.value = new_value;
                    }
                    self.dirty = true;
                }
            }
            KvTarget::Form => {
                if let Some(req) = self.store.active_request_mut()
                    && let ApiBody::FormUrlEncoded { rows } = &mut req.body
                    && let Some(row) = rows.iter_mut().find(|r| r.id == row_id)
                {
                    if is_key {
                        row.key = new_value;
                    } else {
                        row.value = new_value;
                    }
                    self.dirty = true;
                }
            }
            KvTarget::EnvVars => {
                if let Some(env_id) = self.editing_env_id.clone()
                    && let Some(env) = self.store.environments.iter_mut().find(|e| e.id == env_id)
                    && let Some(row) = env.variables.iter_mut().find(|r| r.id == row_id)
                {
                    if is_key {
                        row.key = new_value;
                    } else {
                        row.value = new_value;
                    }
                    self.persist_store_quiet();
                }
            }
        }
        cx.notify();
    }

    fn toggle_kv_row(&mut self, target: KvTarget, row_id: &str, cx: &mut Context<Self>) {
        match target {
            KvTarget::Params => {
                if let Some(req) = self.store.active_request_mut()
                    && let Some(row) = req.params.iter_mut().find(|r| r.id == row_id)
                {
                    row.enabled = !row.enabled;
                    self.dirty = true;
                }
                self.sync_url_from_params(cx);
            }
            KvTarget::Headers => {
                if let Some(req) = self.store.active_request_mut()
                    && let Some(row) = req.headers.iter_mut().find(|r| r.id == row_id)
                {
                    row.enabled = !row.enabled;
                    self.dirty = true;
                }
            }
            KvTarget::Form => {
                if let Some(req) = self.store.active_request_mut()
                    && let ApiBody::FormUrlEncoded { rows } = &mut req.body
                    && let Some(row) = rows.iter_mut().find(|r| r.id == row_id)
                {
                    row.enabled = !row.enabled;
                    self.dirty = true;
                }
            }
            KvTarget::EnvVars => {
                if let Some(env_id) = self.editing_env_id.clone()
                    && let Some(env) = self.store.environments.iter_mut().find(|e| e.id == env_id)
                    && let Some(row) = env.variables.iter_mut().find(|r| r.id == row_id)
                {
                    row.enabled = !row.enabled;
                    self.persist_store_quiet();
                }
            }
        }
        cx.notify();
    }

    fn delete_kv_row(&mut self, target: KvTarget, row_id: &str, cx: &mut Context<Self>) {
        match target {
            KvTarget::Params => {
                if let Some(req) = self.store.active_request_mut() {
                    req.params.retain(|r| r.id != row_id);
                    let rows = req.params.clone();
                    self.param_rows =
                        self.build_kv_inputs(&rows, KvTarget::Params, "param", "value", cx);
                    self.dirty = true;
                }
                self.sync_url_from_params(cx);
            }
            KvTarget::Headers => {
                if let Some(req) = self.store.active_request_mut() {
                    req.headers.retain(|r| r.id != row_id);
                    let rows = req.headers.clone();
                    self.header_rows = self.build_kv_inputs(
                        &rows,
                        KvTarget::Headers,
                        "Header-Name",
                        "value",
                        cx,
                    );
                    self.dirty = true;
                }
            }
            KvTarget::Form => {
                if let Some(req) = self.store.active_request_mut()
                    && let ApiBody::FormUrlEncoded { rows } = &mut req.body
                {
                    rows.retain(|r| r.id != row_id);
                    let cloned = rows.clone();
                    self.form_rows =
                        self.build_kv_inputs(&cloned, KvTarget::Form, "field", "value", cx);
                    self.dirty = true;
                }
            }
            KvTarget::EnvVars => {
                if let Some(env_id) = self.editing_env_id.clone()
                    && let Some(env) = self.store.environments.iter_mut().find(|e| e.id == env_id)
                {
                    env.variables.retain(|r| r.id != row_id);
                    let cloned = env.variables.clone();
                    self.env_var_rows = self.build_kv_inputs(
                        &cloned,
                        KvTarget::EnvVars,
                        "variable_name",
                        "value",
                        cx,
                    );
                    self.persist_store_quiet();
                }
            }
        }
        cx.notify();
    }

    fn add_kv_row(&mut self, target: KvTarget, cx: &mut Context<Self>) {
        let new_row = KeyValueRow::default();
        match target {
            KvTarget::Params => {
                if let Some(req) = self.store.active_request_mut() {
                    req.params.push(new_row);
                    let rows = req.params.clone();
                    self.param_rows =
                        self.build_kv_inputs(&rows, KvTarget::Params, "param", "value", cx);
                    self.dirty = true;
                }
            }
            KvTarget::Headers => {
                if let Some(req) = self.store.active_request_mut() {
                    req.headers.push(new_row);
                    let rows = req.headers.clone();
                    self.header_rows = self.build_kv_inputs(
                        &rows,
                        KvTarget::Headers,
                        "Header-Name",
                        "value",
                        cx,
                    );
                    self.dirty = true;
                }
            }
            KvTarget::Form => {
                if let Some(req) = self.store.active_request_mut() {
                    if !matches!(req.body, ApiBody::FormUrlEncoded { .. }) {
                        req.body = ApiBody::FormUrlEncoded { rows: Vec::new() };
                    }
                    if let ApiBody::FormUrlEncoded { rows } = &mut req.body {
                        rows.push(new_row);
                        let cloned = rows.clone();
                        self.form_rows =
                            self.build_kv_inputs(&cloned, KvTarget::Form, "field", "value", cx);
                        self.dirty = true;
                    }
                }
            }
            KvTarget::EnvVars => {
                if let Some(env_id) = self.editing_env_id.clone()
                    && let Some(env) = self.store.environments.iter_mut().find(|e| e.id == env_id)
                {
                    env.variables.push(new_row);
                    let cloned = env.variables.clone();
                    self.env_var_rows = self.build_kv_inputs(
                        &cloned,
                        KvTarget::EnvVars,
                        "variable_name",
                        "value",
                        cx,
                    );
                    self.persist_store_quiet();
                }
            }
        }
        cx.notify();
    }

    fn apply_header_preset(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        if let Some(req) = self.store.active_request_mut() {
            if let Some(existing) = req
                .headers
                .iter_mut()
                .find(|h| h.key.eq_ignore_ascii_case(key))
            {
                existing.value = value.to_string();
                existing.enabled = true;
            } else {
                req.headers.push(KeyValueRow::new(key, value));
            }
            let rows = req.headers.clone();
            self.header_rows =
                self.build_kv_inputs(&rows, KvTarget::Headers, "Header-Name", "value", cx);
            self.dirty = true;
            cx.notify();
        }
    }

    fn set_active_method(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        if let Some(req) = self.store.active_request_mut() {
            req.method = method;
            self.dirty = true;
            self.emit_title_changed(cx);
        }
        popover::close_popup(self, cx, |v| &mut v.method_popup);
        cx.notify();
    }

    fn set_active_auth_mode(&mut self, mode: u8, cx: &mut Context<Self>) {
        let bearer = self.auth_bearer_input.read(cx).value().to_string();
        let user = self.auth_basic_user_input.read(cx).value().to_string();
        let pass = self.auth_basic_pass_input.read(cx).value().to_string();
        let api_key = self.auth_api_key_input.read(cx).value().to_string();
        let api_val = self.auth_api_val_input.read(cx).value().to_string();
        let location = self.auth_api_key_location;

        if let Some(req) = self.store.active_request_mut() {
            req.auth = match mode {
                1 => ApiAuth::Bearer { token: bearer },
                2 => ApiAuth::Basic {
                    username: user,
                    password: pass,
                },
                3 => ApiAuth::ApiKey {
                    key: api_key,
                    value: api_val,
                    location,
                },
                _ => ApiAuth::None,
            };
            self.dirty = true;
        }
        cx.notify();
    }

    fn set_api_key_location(&mut self, location: ApiKeyLocation, cx: &mut Context<Self>) {
        self.auth_api_key_location = location;
        if let Some(req) = self.store.active_request_mut()
            && let ApiAuth::ApiKey {
                location: ref mut loc,
                ..
            } = req.auth
        {
            *loc = location;
            self.dirty = true;
        }
        cx.notify();
    }

    fn set_active_body_mode(&mut self, mode: u8, cx: &mut Context<Self>) {
        let json_val = self.json_body_area.read(cx).value().to_string();
        let gql_query = self.gql_query_area.read(cx).value().to_string();
        let gql_vars = self.gql_vars_area.read(cx).value().to_string();
        let raw_val = self.raw_body_area.read(cx).value().to_string();
        let raw_ct = self.raw_content_type.clone();

        let mut rebuild_form = None;
        if let Some(req) = self.store.active_request_mut() {
            req.body = match mode {
                1 => ApiBody::Json { content: json_val },
                2 => ApiBody::GraphQL {
                    query: gql_query,
                    variables: if gql_vars.trim().is_empty() {
                        "{}".to_string()
                    } else {
                        gql_vars
                    },
                },
                3 => {
                    let existing = match &req.body {
                        ApiBody::FormUrlEncoded { rows } if !rows.is_empty() => rows.clone(),
                        _ => vec![KeyValueRow::default()],
                    };
                    rebuild_form = Some(existing.clone());
                    ApiBody::FormUrlEncoded { rows: existing }
                }
                4 => ApiBody::Raw {
                    content: raw_val,
                    content_type: raw_ct,
                },
                _ => ApiBody::None,
            };
            self.dirty = true;
        }
        if let Some(rows) = rebuild_form {
            self.form_rows = self.build_kv_inputs(&rows, KvTarget::Form, "field", "value", cx);
        }
        cx.notify();
    }

    fn set_raw_content_type(&mut self, ct: &str, cx: &mut Context<Self>) {
        self.raw_content_type = ct.to_string();
        if let Some(req) = self.store.active_request_mut()
            && let ApiBody::Raw {
                content_type: ref mut existing_ct,
                ..
            } = req.body
        {
            *existing_ct = ct.to_string();
            self.dirty = true;
        }
        popover::close_popup(self, cx, |v| &mut v.raw_ct_popup);
        cx.notify();
    }

    fn prettify_json_body(&mut self, cx: &mut Context<Self>) {
        let raw = self.json_body_area.read(cx).value().to_string();
        match prettify_json(&raw) {
            Ok(pretty) => {
                self.syncing_inputs = true;
                self.json_body_area
                    .update(cx, |a, cx| a.set_value_clean(pretty.clone(), cx));
                self.syncing_inputs = false;
                if let Some(req) = self.store.active_request_mut() {
                    req.body = ApiBody::Json { content: pretty };
                    self.dirty = true;
                }
                self.show_toast("Formatted JSON", ToastTone::Success, cx);
            }
            Err(err) => {
                self.show_toast(err, ToastTone::Danger, cx);
            }
        }
    }

    fn minify_json_body(&mut self, cx: &mut Context<Self>) {
        let raw = self.json_body_area.read(cx).value().to_string();
        match minify_json(&raw) {
            Ok(compact) => {
                self.syncing_inputs = true;
                self.json_body_area
                    .update(cx, |a, cx| a.set_value_clean(compact.clone(), cx));
                self.syncing_inputs = false;
                if let Some(req) = self.store.active_request_mut() {
                    req.body = ApiBody::Json { content: compact };
                    self.dirty = true;
                }
                self.show_toast("Minified JSON", ToastTone::Info, cx);
            }
            Err(err) => {
                self.show_toast(err, ToastTone::Danger, cx);
            }
        }
    }

    fn select_request(&mut self, request_id: &str, cx: &mut Context<Self>) {
        if self.store.active_request_id.as_deref() == Some(request_id) {
            return;
        }
        if self.store.requests.iter().any(|r| r.id == request_id) {
            self.store.active_request_id = Some(request_id.to_string());
            self.sync_editors_from_active_request(cx);
            self.persist_store_quiet();
            self.emit_title_changed(cx);
            cx.notify();
        }
    }

    fn create_request(&mut self, collection_id: Option<String>, cx: &mut Context<Self>) {
        let mut req = ApiRequest::new("New Request", HttpMethod::Get, "");
        req.collection_id = collection_id;
        let new_id = req.id.clone();
        self.store.requests.push(req);
        self.store.active_request_id = Some(new_id);
        self.sidebar_tab = SidebarTab::Collections;
        self.sync_editors_from_active_request(cx);
        self.persist_store_quiet();
        self.emit_title_changed(cx);
        cx.notify();
    }

    fn duplicate_request(&mut self, request_id: &str, cx: &mut Context<Self>) {
        let Some(orig) = self
            .store
            .requests
            .iter()
            .find(|r| r.id == request_id)
            .cloned()
        else {
            return;
        };
        let mut copy = orig;
        copy.id = ApiRequest::default().id;
        copy.name = format!("{} (Copy)", copy.name.trim());
        let copy_id = copy.id.clone();
        self.store.requests.push(copy);
        self.store.active_request_id = Some(copy_id);
        self.sync_editors_from_active_request(cx);
        self.persist_store_quiet();
        self.emit_title_changed(cx);
        self.show_toast("Duplicated request", ToastTone::Info, cx);
    }

    fn delete_request(&mut self, request_id: &str, cx: &mut Context<Self>) {
        let was_active = self.store.active_request_id.as_deref() == Some(request_id);
        self.store.requests.retain(|r| r.id != request_id);
        if self.store.requests.is_empty() {
            let fallback = ApiRequest::new("New Request", HttpMethod::Get, "");
            self.store.active_request_id = Some(fallback.id.clone());
            self.store.requests.push(fallback);
        } else if was_active {
            self.store.active_request_id = self.store.requests.first().map(|r| r.id.clone());
        }
        self.sync_editors_from_active_request(cx);
        self.persist_store_quiet();
        self.emit_title_changed(cx);
        self.show_toast("Deleted request", ToastTone::Info, cx);
    }

    fn commit_new_collection(&mut self, cx: &mut Context<Self>) {
        let name = self.new_collection_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.show_new_collection_bar = false;
            cx.notify();
            return;
        }
        let col = ApiCollection::new(name, "");
        self.store.collections.push(col);
        self.new_collection_input
            .update(cx, |i, cx| i.set_value("", cx));
        self.show_new_collection_bar = false;
        self.persist_store_quiet();
        self.show_toast("Created collection", ToastTone::Success, cx);
    }

    fn delete_collection(&mut self, collection_id: &str, cx: &mut Context<Self>) {
        self.store.collections.retain(|c| c.id != collection_id);
        for req in &mut self.store.requests {
            if req.collection_id.as_deref() == Some(collection_id) {
                req.collection_id = None;
            }
        }
        self.collapsed_collections.remove(collection_id);
        self.persist_store_quiet();
        self.show_toast("Removed collection", ToastTone::Info, cx);
    }

    fn load_history_entry(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self
            .store
            .history
            .iter()
            .find(|h| h.id == entry_id)
            .cloned()
        else {
            return;
        };
        let mut loaded = entry.request;
        if let Some(existing) = self
            .store
            .requests
            .iter_mut()
            .find(|r| r.id == loaded.id)
        {
            *existing = loaded.clone();
            self.store.active_request_id = Some(loaded.id);
        } else {
            loaded.id = ApiRequest::default().id;
            let new_id = loaded.id.clone();
            self.store.requests.push(loaded);
            self.store.active_request_id = Some(new_id);
        }
        self.sync_editors_from_active_request(cx);
        self.emit_title_changed(cx);
        self.show_toast("Loaded request from history", ToastTone::Info, cx);
    }

    fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.store.history.clear();
        self.persist_store_quiet();
        self.show_toast("Cleared request history", ToastTone::Info, cx);
    }

    fn set_active_environment(&mut self, env_id: Option<String>, cx: &mut Context<Self>) {
        self.store.active_environment_id = env_id;
        popover::close_popup(self, cx, |v| &mut v.env_popup);
        self.persist_store_quiet();
        cx.notify();
    }

    fn open_import_curl_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_all_popovers(cx);
        self.show_env_modal = false;
        self.curl_import_error = None;
        self.show_import_curl_modal = true;
        self.curl_import_area.update(cx, |a, cx| {
            a.set_value_clean("", cx);
            a.focus(window, cx);
        });
        cx.notify();
    }

    fn submit_import_curl(&mut self, cx: &mut Context<Self>) {
        let raw = self.curl_import_area.read(cx).value().to_string();
        match import_from_curl(&raw) {
            Ok(mut req) => {
                let default_col = self
                    .store
                    .active_request()
                    .and_then(|r| r.collection_id.clone())
                    .or_else(|| self.store.collections.first().map(|c| c.id.clone()));
                req.collection_id = default_col;
                let new_id = req.id.clone();
                self.store.requests.push(req);
                self.store.active_request_id = Some(new_id);
                self.show_import_curl_modal = false;
                self.curl_import_error = None;
                self.sidebar_tab = SidebarTab::Collections;
                self.sync_editors_from_active_request(cx);
                self.persist_store_quiet();
                self.emit_title_changed(cx);
                self.show_toast("Imported cURL request", ToastTone::Success, cx);
            }
            Err(err) => {
                self.curl_import_error = Some(err);
                cx.notify();
            }
        }
    }

    fn open_env_modal(&mut self, cx: &mut Context<Self>) {
        self.close_all_popovers(cx);
        self.show_import_curl_modal = false;
        if self.editing_env_id.is_none() {
            self.editing_env_id = self
                .store
                .active_environment_id
                .clone()
                .or_else(|| self.store.environments.first().map(|e| e.id.clone()));
        }
        self.sync_env_editor_inputs(cx);
        self.show_env_modal = true;
        cx.notify();
    }

    fn select_editing_env(&mut self, env_id: String, cx: &mut Context<Self>) {
        self.editing_env_id = Some(env_id);
        self.sync_env_editor_inputs(cx);
        cx.notify();
    }

    fn create_environment(&mut self, cx: &mut Context<Self>) {
        let idx = self.store.environments.len() + 1;
        let env = ApiEnvironment::new(
            format!("Environment {idx}"),
            vec![KeyValueRow::new("base_url", "https://api.example.com")],
        );
        let id = env.id.clone();
        self.store.environments.push(env);
        if self.store.active_environment_id.is_none() {
            self.store.active_environment_id = Some(id.clone());
        }
        self.editing_env_id = Some(id);
        self.sync_env_editor_inputs(cx);
        self.persist_store_quiet();
        cx.notify();
    }

    fn delete_environment(&mut self, env_id: &str, cx: &mut Context<Self>) {
        self.store.environments.retain(|e| e.id != env_id);
        if self.store.active_environment_id.as_deref() == Some(env_id) {
            self.store.active_environment_id = None;
        }
        if self.editing_env_id.as_deref() == Some(env_id) {
            self.editing_env_id = self.store.environments.first().map(|e| e.id.clone());
        }
        self.sync_env_editor_inputs(cx);
        self.persist_store_quiet();
        cx.notify();
    }

    fn copy_curl_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(req) = self.store.active_request() else {
            self.show_toast("No active request to export", ToastTone::Danger, cx);
            return;
        };
        let curl = export_to_curl(req, self.store.active_environment());
        cx.write_to_clipboard(ClipboardItem::new_string(curl));
        self.show_toast("Copied cURL to clipboard", ToastTone::Success, cx);
    }

    fn copy_response_body_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(resp) = self.last_response.as_ref() else {
            return;
        };
        let content = resp.pretty_body.as_deref().unwrap_or(&resp.body);
        cx.write_to_clipboard(ClipboardItem::new_string(content.to_string()));
        self.show_toast("Copied response body", ToastTone::Success, cx);
    }

    fn cancel_in_flight_quiet(&mut self) {
        self.request_generation = self.request_generation.wrapping_add(1);
        if let Some(handle) = self.cancel_handle.take() {
            handle.cancel();
        }
        self.in_flight = false;
        self.in_flight_started_at = None;
        self._exec_task = None;
    }

    fn cancel_in_flight_request(&mut self, cx: &mut Context<Self>) {
        if !self.in_flight {
            return;
        }
        self.cancel_in_flight_quiet();
        self.show_toast("Request cancelled", ToastTone::Info, cx);
    }

    fn send_active_request(&mut self, cx: &mut Context<Self>) {
        let Some(req_snapshot) = self.store.active_request().cloned() else {
            self.show_toast("Create or select a request first", ToastTone::Danger, cx);
            return;
        };
        let env_snapshot = self.store.active_environment().cloned();

        // Cancel any previous in-flight request before starting the next generation.
        if let Some(prev) = self.cancel_handle.take() {
            prev.cancel();
        }

        self.request_generation = self.request_generation.wrapping_add(1);
        let generation = self.request_generation;
        let cancel = ApiRequestCancelHandle::new();
        self.cancel_handle = Some(cancel.clone());
        self.in_flight = true;
        self.in_flight_started_at = Some(Instant::now());
        self.close_all_popovers(cx);
        cx.notify();

        self._exec_task = Some(cx.spawn(async move |this, cx| {
            let req_for_exec = req_snapshot.clone();
            let response = cx
                .background_executor()
                .spawn(async move {
                    execute_api_request(&req_for_exec, env_snapshot.as_ref(), Some(&cancel))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                // Drop stale completions cleanly via monotonic generation counter.
                if view.request_generation != generation {
                    return;
                }
                view.in_flight = false;
                view.cancel_handle = None;
                view.in_flight_started_at = None;
                let history_entry = ApiHistoryEntry::from_execution(&req_snapshot, &response);
                view.store.push_history(history_entry);
                view.response_cache = Some(build_response_view_cache(&response));
                view.last_response = Some(response);
                view.persist_store_quiet();
                cx.notify();
            });
        }));
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if ks.key == "escape" {
            if self.show_import_curl_modal {
                self.show_import_curl_modal = false;
                self.curl_import_error = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.show_env_modal {
                self.show_env_modal = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.show_new_collection_bar {
                self.show_new_collection_bar = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.method_popup.is_open()
                || self.env_popup.is_open()
                || self.raw_ct_popup.is_open()
            {
                self.close_all_popovers(cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.in_flight {
                self.cancel_in_flight_request(cx);
                cx.stop_propagation();
                return;
            }
        }

        if ks.modifiers.platform && !ks.modifiers.alt && !ks.modifiers.control {
            match ks.key.as_str() {
                "enter" => {
                    if self.show_import_curl_modal {
                        self.submit_import_curl(cx);
                    } else if !self.show_env_modal {
                        self.send_active_request(cx);
                    }
                    cx.stop_propagation();
                }
                "s" => {
                    self.save_store_with_toast(cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }

    // ========================================================================
    // Rendering: Top Arc-Style Request Bar & Popovers
    // ========================================================================

    fn render_method_popover(
        &self,
        bt: &BezelTheme,
        current_method: HttpMethod,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .w(px(154.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(popover::menu_heading(bt, "HTTP Method"))
                .children(HttpMethod::ALL.iter().enumerate().map(|(idx, &method)| {
                    let is_selected = method == current_method;
                    let col = method_color(method, bt);
                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!("api-method-opt-{pane_key}-{idx}")))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_active_method(method, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_dot(col))
                                .child(
                                    div()
                                        .font_family(font_mono.clone())
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(col)
                                        .child(method.as_str()),
                                ),
                        )
                        .when(is_selected, |el| {
                            el.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .text_color(bt.text),
                            )
                        })
                })),
            |v| &mut v.method_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("api-method-menu-{pane_key}")),
            card.into_any_element(),
            self.method_popup.closing_since(),
        )
    }

    fn render_env_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let active_env_id = self.store.active_environment_id.as_deref();
        let no_env_selected = active_env_id.is_none();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .w(px(236.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(popover::menu_heading(bt, "Environment"))
                .child(
                    popover::menu_row(bt, no_env_selected, None)
                        .id(SharedString::from(format!("api-env-none-{pane_key}")))
                        .when(!no_env_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_active_environment(None, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_dot(bt.text_faint))
                                .child(
                                    div()
                                        .text_style(TextStyle::Body)
                                        .text_color(bt.text_muted)
                                        .child("No Environment"),
                                ),
                        )
                        .when(no_env_selected, |el| {
                            el.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .text_color(bt.text),
                            )
                        }),
                )
                .children(self.store.environments.iter().enumerate().map(|(idx, env)| {
                    let env_id = env.id.clone();
                    let is_selected = active_env_id == Some(env.id.as_str());
                    let enabled_vars = env
                        .variables
                        .iter()
                        .filter(|v| v.enabled && !v.key.trim().is_empty())
                        .count();
                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!("api-env-opt-{pane_key}-{idx}")))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_active_environment(Some(env_id.clone()), cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(status_dot(if is_selected {
                                    bt.success
                                } else {
                                    bt.text_faint
                                }))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_style(TextStyle::Body)
                                        .text_color(bt.text)
                                        .child(env.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_faint)
                                        .child(format!("{enabled_vars} vars")),
                                )
                                .when(is_selected, |el| {
                                    el.child(
                                        bicons::icon(glyph::Check)
                                            .size(px(12.0))
                                            .text_color(bt.text),
                                    )
                                }),
                        )
                }))
                .child(popover::divider(bt))
                .child(
                    popover::menu_row(bt, false, None)
                        .id(SharedString::from(format!("api-env-manage-{pane_key}")))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_env_modal(cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    bicons::icon(glyph::SlidersHorizontal)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_style(TextStyle::Body)
                                        .text_color(bt.text)
                                        .child("Manage Variables…"),
                                ),
                        ),
                ),
            |v| &mut v.env_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            SharedString::from(format!("api-env-menu-{pane_key}")),
            card.into_any_element(),
            self.env_popup.closing_since(),
        )
    }

    fn render_raw_ct_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .w(px(210.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(popover::menu_heading(bt, "Content-Type"))
                .children(RAW_CONTENT_TYPES.iter().enumerate().map(|(idx, &ct)| {
                    let is_selected = self.raw_content_type.eq_ignore_ascii_case(ct);
                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!("api-raw-ct-{pane_key}-{idx}")))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_raw_content_type(ct, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .child(ct),
                        )
                        .when(is_selected, |el| {
                            el.child(
                                bicons::icon(glyph::Check)
                                    .size(px(12.0))
                                    .text_color(bt.text),
                            )
                        })
                })),
            |v| &mut v.raw_ct_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("api-raw-ct-menu-{pane_key}")),
            card.into_any_element(),
            self.raw_ct_popup.closing_since(),
        )
    }

    fn render_top_request_bar(
        &self,
        bt: &BezelTheme,
        compact_bar: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let active_method = self
            .store
            .active_request()
            .map(|r| r.method)
            .unwrap_or(HttpMethod::Get);
        let method_col = method_color(active_method, bt);

        let url_text = self.url_input.read(cx).value().to_string();
        let template_vars = find_template_vars(&url_text);
        let env_ref = self.store.active_environment();
        let unresolved_count = template_vars
            .iter()
            .filter(|var| {
                !env_ref.is_some_and(|e| {
                    e.variables
                        .iter()
                        .any(|r| r.enabled && r.key.trim() == var.as_str())
                })
            })
            .count();

        let method_open = self.method_popup.is_open();
        let method_showing = self.method_popup.get().is_some();
        let method_trigger = popover::trigger_press(
            div()
                .id(("api-method-trigger", pane_key))
                .h(px(30.0))
                .px(px(10.0))
                .rounded_l(px(BezelTheme::button_radius()))
                .border_r_1()
                .border_color(bt.border)
                .bg(if method_open {
                    bt.element_active
                } else {
                    bt.surface_raised
                })
                .when(!method_open, |el| el.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .tooltip(|window, cx| Tooltip::text("Select HTTP Method", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if this.method_popup.take_press_was_open() {
                        popover::close_popup(this, cx, |v| &mut v.method_popup);
                    } else {
                        this.close_all_popovers(cx);
                        this.method_popup.open(());
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .font_family(font_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(method_col)
                        .child(active_method.as_str()),
                )
                .child(
                    bicons::icon(glyph::ChevronDown)
                        .size(px(11.5))
                        .text_color(bt.text_muted),
                ),
            |v| &mut v.method_popup,
            cx,
        );

        let method_picker_slot = div()
            .relative()
            .flex_none()
            .child(method_trigger)
            .when(method_showing, |el| {
                el.child(self.render_method_popover(bt, active_method, cx))
            });

        let env_open = self.env_popup.is_open();
        let env_showing = self.env_popup.get().is_some();
        let env_label = self
            .store
            .active_environment()
            .map(|e| e.name.clone())
            .unwrap_or_else(|| "No Env".to_string());
        let env_has_active = self.store.active_environment().is_some();
        let env_trigger = popover::trigger_press(
            bt.select_trigger_with(
                Some(status_dot(if env_has_active {
                    bt.success
                } else {
                    bt.text_faint
                })),
                env_label,
            )
            .id(("api-env-trigger", pane_key))
            .h(px(30.0))
            .px(px(9.0))
            .py(px(0.0))
            .gap(px(6.0))
            .max_w(px(136.0))
            .rounded(px(BezelTheme::button_radius()))
            .text_size(px(11.5))
            .when(env_open, |el| el.bg(bt.element_active))
            .when(!env_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .tooltip(|window, cx| Tooltip::text("Switch Environment Variables", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.env_popup.take_press_was_open() {
                    popover::close_popup(this, cx, |v| &mut v.env_popup);
                } else {
                    this.close_all_popovers(cx);
                    this.env_popup.open(());
                }
                cx.notify();
            })),
            |v| &mut v.env_popup,
            cx,
        );

        let env_picker_slot = div()
            .relative()
            .flex_none()
            .child(env_trigger)
            .when(env_showing, |el| el.child(self.render_env_popover(bt, cx)));

        let send_button: AnyElement = if self.in_flight {
            let painter = Painter::of(cx);
            let spinner =
                mini_gradient_spinner(format!("api-send-spin-{pane_key}"), 2.2, painter, cx)
                    .into_any_element();
            div()
                .id(("api-cancel-btn", pane_key))
                .flex_none()
                .h(px(30.0))
                .px(px(11.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(bt.danger)
                .text_color(bt.on_accent)
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .tooltip(|window, cx| Tooltip::text("Cancel In-Flight Request (Esc)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.cancel_in_flight_request(cx);
                    cx.stop_propagation();
                }))
                .child(spinner)
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .font_weight(FontWeight::MEDIUM)
                        .child("Cancel"),
                )
                .into_any_element()
        } else {
            let accent_bg = if bt.accent.s > 0.01 {
                bt.accent_strong
            } else {
                bt.solid
            };
            let accent_fg = if bt.accent.s > 0.01 {
                bt.on_accent
            } else {
                bt.on_solid
            };
            div()
                .id(("api-send-btn", pane_key))
                .flex_none()
                .h(px(30.0))
                .px(px(12.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(accent_bg)
                .text_color(accent_fg)
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.9))
                .tooltip(|window, cx| Tooltip::text("Send Request (⌘↵)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.send_active_request(cx);
                    cx.stop_propagation();
                }))
                .child(bicons::icon(glyph::Send).size(px(12.5)).text_color(accent_fg))
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .font_weight(FontWeight::MEDIUM)
                        .child("Send"),
                )
                .into_any_element()
        };

        let sidebar_active = self.sidebar_open;
        let sidebar_toggle = div()
            .id(("api-sidebar-toggle", pane_key))
            .flex_none()
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(BezelTheme::button_radius()))
            .when(sidebar_active, |el| el.bg(bt.element_active))
            .when(!sidebar_active, |el| el.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::text("Toggle Collections Sidebar", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(glyph::PanelLeft)
                    .size(px(14.0))
                    .text_color(if sidebar_active { bt.text } else { bt.text_muted }),
            );

        let save_btn = div()
            .id(("api-save-btn", pane_key))
            .relative()
            .flex_none()
            .h(px(30.0))
            .px(px(if compact_bar { 8.0 } else { 9.5 }))
            .rounded(px(BezelTheme::button_radius()))
            .bg(bt.surface_raised)
            .border_1()
            .border_color(bt.border)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::text("Save Workspace (⌘S)", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.save_store_with_toast(cx);
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(glyph::Save)
                    .size(px(12.5))
                    .text_color(if self.dirty { bt.warning } else { bt.text_muted }),
            )
            .when(!compact_bar, |el| {
                el.child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text)
                        .child("Save"),
                )
            })
            .when(self.dirty, |el| {
                el.child(status_dot(bt.warning).size(px(5.0)))
            });

        let copy_curl_btn = div()
            .id(("api-copy-curl-btn", pane_key))
            .flex_none()
            .h(px(30.0))
            .px(px(if compact_bar { 8.0 } else { 9.5 }))
            .rounded(px(BezelTheme::button_radius()))
            .bg(bt.surface_raised)
            .border_1()
            .border_color(bt.border)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::text("Copy as cURL Command", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.copy_curl_to_clipboard(cx);
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(glyph::Copy)
                    .size(px(12.5))
                    .text_color(bt.text_muted),
            )
            .when(!compact_bar, |el| {
                el.child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text)
                        .child("cURL"),
                )
            });

        let var_badge_color = if unresolved_count > 0 {
            bt.warning
        } else {
            bt.success
        };
        let var_badge_label = if template_vars.len() == 1 {
            format!("{{{{{}}}}}", template_vars[0])
        } else {
            format!("{{{{}}}} ×{}", template_vars.len())
        };

        // Unified Arc-style pill URL bar containing Method Picker + URL Input + {{var}} indicator.
        let unified_url_bar = div()
            .flex_1()
            .min_w(px(180.0))
            .h(px(32.0))
            .rounded(px(BezelTheme::button_radius() + 1.0))
            .bg(bt.input_bg)
            .border_1()
            .border_color(bt.border_strong)
            .flex()
            .items_center()
            .child(method_picker_slot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .child(self.url_input.clone()),
            )
            .when(!template_vars.is_empty(), |el| {
                el.child(
                    div()
                        .id(("api-url-var-badge", pane_key))
                        .flex_none()
                        .mr(px(6.0))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(var_badge_color.opacity(0.14))
                        .border_1()
                        .border_color(var_badge_color.opacity(0.32))
                        .font_family(font_mono.clone())
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(var_badge_color)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .tooltip(|window, cx| {
                            Tooltip::text("Manage {{variable}} substitutions", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_env_modal(cx);
                            cx.stop_propagation();
                        }))
                        .child(var_badge_label),
                )
            });

        div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(8.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(sidebar_toggle)
            .child(unified_url_bar)
            .child(env_picker_slot)
            .child(send_button)
            .child(save_btn)
            .child(copy_curl_btn)
            .into_any_element()
    }

    // ========================================================================
    // Rendering: Collapsible Left Sidebar
    // ========================================================================

    fn render_sidebar(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let active_bg = bt.element_active;
        let danger_hover_bg = bt.danger.opacity(0.16);
        let search_query = self.sidebar_search_input.read(cx).value().trim().to_ascii_lowercase();
        let active_req_id = self.store.active_request_id.as_deref();

        let seg = SegmentedControl::new()
            .accent_active()
            .option(
                SegmentOption::new(
                    ("api-sb-col", pane_key),
                    "Collections",
                    self.sidebar_tab == SidebarTab::Collections,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_tab = SidebarTab::Collections;
                    cx.notify();
                })),
            )
            .option(
                SegmentOption::new(
                    ("api-sb-hist", pane_key),
                    format!("History ({})", self.store.history.len()),
                    self.sidebar_tab == SidebarTab::History,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_tab = SidebarTab::History;
                    cx.notify();
                })),
            );

        let search_box = div()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.input_bg)
            .border_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                bicons::icon(glyph::Search)
                    .size(px(12.0))
                    .text_color(bt.text_faint),
            )
            .child(div().flex_1().min_w_0().child(self.sidebar_search_input.clone()));

        let action_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id(("api-new-req-btn", pane_key))
                    .flex_1()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_raised)
                    .border_1()
                    .border_color(bt.border)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let col = this
                            .store
                            .active_request()
                            .and_then(|r| r.collection_id.clone())
                            .or_else(|| this.store.collections.first().map(|c| c.id.clone()));
                        this.create_request(col, cx);
                        cx.stop_propagation();
                    }))
                    .child(bicons::icon(glyph::Plus).size(px(11.5)).text_color(bt.text))
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child("Request"),
                    ),
            )
            .child(
                div()
                    .id(("api-import-curl-btn", pane_key))
                    .flex_1()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_raised)
                    .border_1()
                    .border_color(bt.border)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_import_curl_modal(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::ClipboardPaste)
                            .size(px(11.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child("Import cURL"),
                    ),
            );

        let list_body: AnyElement = match self.sidebar_tab {
            SidebarTab::Collections => {
                let mut content = div()
                    .id(("api-sb-col-list", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0));

                if self.show_new_collection_bar {
                    content = content.child(
                        div()
                            .w_full()
                            .p(px(6.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_strong)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .h(px(26.0))
                                    .px(px(7.0))
                                    .rounded(px(4.0))
                                    .bg(bt.input_bg)
                                    .border_1()
                                    .border_color(bt.border)
                                    .flex()
                                    .items_center()
                                    .child(self.new_collection_input.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(5.0))
                                    .child(
                                        ActionButton::new(("api-col-cancel", pane_key), "Cancel")
                                            .variant(ButtonVariant::Ghost)
                                            .compact()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_new_collection_bar = false;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        ActionButton::new(("api-col-create", pane_key), "Add")
                                            .variant(ButtonVariant::Primary)
                                            .compact()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.commit_new_collection(cx);
                                            })),
                                    ),
                            ),
                    );
                }

                for (col_idx, col) in self.store.collections.iter().enumerate() {
                    let col_id = col.id.clone();
                    let col_id_for_add = col.id.clone();
                    let col_id_for_del = col.id.clone();
                    let is_collapsed = self.collapsed_collections.contains(&col.id);
                    let matching_reqs: Vec<&ApiRequest> = self
                        .store
                        .requests
                        .iter()
                        .filter(|r| r.collection_id.as_deref() == Some(col.id.as_str()))
                        .filter(|r| {
                            search_query.is_empty()
                                || r.name.to_ascii_lowercase().contains(&search_query)
                                || r.url.to_ascii_lowercase().contains(&search_query)
                                || r.method
                                    .as_str()
                                    .to_ascii_lowercase()
                                    .contains(&search_query)
                        })
                        .collect();

                    if !search_query.is_empty() && matching_reqs.is_empty() {
                        continue;
                    }

                    let group_name = SharedString::from(format!("api-col-hdr-{pane_key}-{col_idx}"));
                    let mut section = div().w_full().flex().flex_col().gap(px(2.0)).child(
                        div()
                            .id(SharedString::from(format!("api-col-row-{pane_key}-{col_idx}")))
                            .group(group_name.clone())
                            .w_full()
                            .h(px(26.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.collapsed_collections.remove(&col_id) {
                                    this.collapsed_collections.insert(col_id.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        bicons::icon(if is_collapsed {
                                            glyph::ChevronRight
                                        } else {
                                            glyph::ChevronDown
                                        })
                                        .size(px(11.0))
                                        .text_color(bt.text_faint),
                                    )
                                    .child(
                                        bicons::icon(glyph::Folder)
                                            .size(px(12.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_style(TextStyle::Caption)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text)
                                            .child(col.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .mr(px(2.0))
                                            .child(format!("{}", matching_reqs.len())),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "api-col-add-{pane_key}-{col_idx}"
                                            )))
                                            .w(px(19.0))
                                            .h(px(19.0))
                                            .rounded(px(4.0))
                                            .hover(move |s| s.bg(active_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(|window, cx| {
                                                Tooltip::text("Add Request to Collection", window, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.create_request(
                                                    Some(col_id_for_add.clone()),
                                                    cx,
                                                );
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                bicons::icon(glyph::Plus)
                                                    .size(px(11.0))
                                                    .text_color(bt.text_muted),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "api-col-del-{pane_key}-{col_idx}"
                                            )))
                                            .w(px(19.0))
                                            .h(px(19.0))
                                            .rounded(px(4.0))
                                            .opacity(0.0)
                                            .group_hover(group_name, |s| s.opacity(1.0))
                                            .hover(move |s| s.bg(danger_hover_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(|window, cx| {
                                                Tooltip::text("Remove Collection", window, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.delete_collection(&col_id_for_del, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                bicons::icon(glyph::Trash)
                                                    .size(px(10.5))
                                                    .text_color(bt.danger),
                                            ),
                                    ),
                            ),
                    );

                    if !is_collapsed {
                        for (req_idx, req) in matching_reqs.iter().enumerate() {
                            section = section.child(self.render_sidebar_request_row(
                                req,
                                active_req_id == Some(req.id.as_str()),
                                format!("c{col_idx}-r{req_idx}"),
                                bt,
                                cx,
                            ));
                        }
                    }

                    content = content.child(section);
                }

                // Ungrouped requests (collection_id == None or referencing deleted collection).
                let ungrouped: Vec<&ApiRequest> = self
                    .store
                    .requests
                    .iter()
                    .filter(|r| {
                        r.collection_id.as_deref().is_none_or(|cid| {
                            !self.store.collections.iter().any(|c| c.id == cid)
                        })
                    })
                    .filter(|r| {
                        search_query.is_empty()
                            || r.name.to_ascii_lowercase().contains(&search_query)
                            || r.url.to_ascii_lowercase().contains(&search_query)
                            || r.method
                                .as_str()
                                .to_ascii_lowercase()
                                .contains(&search_query)
                    })
                    .collect();

                if !ungrouped.is_empty() {
                    let mut ug_section = div().w_full().flex().flex_col().gap(px(2.0)).child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("Ungrouped")),
                    );
                    for (idx, req) in ungrouped.iter().enumerate() {
                        ug_section = ug_section.child(self.render_sidebar_request_row(
                            req,
                            active_req_id == Some(req.id.as_str()),
                            format!("ug-{idx}"),
                            bt,
                            cx,
                        ));
                    }
                    content = content.child(ug_section);
                }

                content = content.child(
                    div()
                        .id(("api-new-col-btn", pane_key))
                        .mt(px(4.0))
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .border_1()
                        .border_color(bt.border_faint)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show_new_collection_bar = true;
                            this.new_collection_input.update(cx, |i, cx| {
                                i.set_value("", cx);
                                i.focus(window, cx);
                            });
                            cx.notify();
                        }))
                        .child(
                            bicons::icon(glyph::FolderPlus)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .child("New Collection"),
                        ),
                );

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("api-sb-col-vp-{pane_key}")),
                            content,
                            Axis::Vertical,
                        )
                        .fill(),
                    )
                    .into_any_element()
            }
            SidebarTab::History => {
                let filtered: Vec<&ApiHistoryEntry> = self
                    .store
                    .history
                    .iter()
                    .filter(|h| {
                        search_query.is_empty()
                            || h.url.to_ascii_lowercase().contains(&search_query)
                            || h.method
                                .as_str()
                                .to_ascii_lowercase()
                                .contains(&search_query)
                            || h.status_code.to_string().contains(&search_query)
                    })
                    .collect();

                let mut content = div()
                    .id(("api-sb-hist-list", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0));

                if !self.store.history.is_empty() {
                    content = content.child(
                        div()
                            .w_full()
                            .px(px(4.0))
                            .pb(px(2.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_style(TextStyle::Caption2)
                                    .text_color(bt.text_faint)
                                    .child(popover::tracked_upper("Recent Runs")),
                            )
                            .child(
                                div()
                                    .id(("api-hist-clear", pane_key))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .hover(move |s| s.bg(hover_bg))
                                    .cursor_pointer()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clear_history(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("Clear"),
                            ),
                    );
                }

                if filtered.is_empty() {
                    content = content.child(
                        div()
                            .w_full()
                            .py(px(28.0))
                            .px(px(10.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Clock)
                                    .size(px(18.0))
                                    .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .child(if self.store.history.is_empty() {
                                        "No requests sent yet"
                                    } else {
                                        "No matching history"
                                    }),
                            ),
                    );
                } else {
                    for (idx, entry) in filtered.iter().enumerate() {
                        let entry_id = entry.id.clone();
                        let mcol = method_color(entry.method, bt);
                        let s_tone = status_code_tone(entry.status_code, entry.status_code == 0);
                        let scol = status_tone_color(s_tone, bt);
                        let status_label = if entry.status_code == 0 {
                            "ERR".to_string()
                        } else {
                            entry.status_code.to_string()
                        };
                        let compact_url = compact_history_url(&entry.url);

                        content = content.child(
                            div()
                                .id(SharedString::from(format!("api-hist-row-{pane_key}-{idx}")))
                                .w_full()
                                .px(px(7.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(bt.border_faint)
                                .bg(bt.surface_card)
                                .hover(move |s| s.bg(hover_bg))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.load_history_entry(&entry_id, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .font_family(font_mono.clone())
                                                .text_size(px(9.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(mcol)
                                                .child(method_short_badge(entry.method)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .px(px(4.5))
                                                        .py(px(1.0))
                                                        .rounded(px(3.5))
                                                        .bg(scol.opacity(0.14))
                                                        .font_family(font_mono.clone())
                                                        .text_size(px(9.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(scol)
                                                        .child(status_label),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(font_mono.clone())
                                                        .text_size(px(9.5))
                                                        .text_color(bt.text_faint)
                                                        .child(format!("{}ms", entry.elapsed_ms)),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .font_family(font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .child(compact_url),
                                ),
                        );
                    }
                }

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("api-sb-hist-vp-{pane_key}")),
                            content,
                            Axis::Vertical,
                        )
                        .fill(),
                    )
                    .into_any_element()
            }
        };

        div()
            .w(px(SIDEBAR_WIDTH_PX))
            .flex_none()
            .h_full()
            .bg(bt.surface)
            .border_r_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(div().w_full().flex().justify_center().child(seg))
                    .child(search_box)
                    .child(action_row),
            )
            .child(list_body)
            .into_any_element()
    }

    fn render_sidebar_request_row(
        &self,
        req: &ApiRequest,
        is_active: bool,
        key_suffix: String,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let raised_bg = bt.surface_raised;
        let danger_hover_bg = bt.danger.opacity(0.16);
        let mcol = method_color(req.method, bt);
        let req_id_sel = req.id.clone();
        let req_id_dup = req.id.clone();
        let req_id_del = req.id.clone();
        let group_id = SharedString::from(format!("api-req-row-{pane_key}-{key_suffix}"));
        let display_name = if req.name.trim().is_empty() {
            compact_history_url(&req.url)
        } else {
            req.name.clone()
        };

        div()
            .id(group_id.clone())
            .group(group_id.clone())
            .w_full()
            .h(px(28.0))
            .pl(px(14.0))
            .pr(px(5.0))
            .rounded(px(5.0))
            .when(is_active, |el| el.bg(bt.element_active))
            .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_request(&req_id_sel, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w(px(34.0))
                    .flex_none()
                    .font_family(font_mono)
                    .text_size(px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(mcol)
                    .child(method_short_badge(req.method)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_style(TextStyle::Callout)
                    .font_weight(if is_active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if is_active { bt.text } else { bt.text_muted })
                    .child(display_name),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .opacity(0.0)
                    .group_hover(group_id, |s| s.opacity(1.0))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "api-req-dup-{pane_key}-{key_suffix}"
                            )))
                            .w(px(19.0))
                            .h(px(19.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(raised_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Duplicate Request", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.duplicate_request(&req_id_dup, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::CopyPlus)
                                    .size(px(11.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "api-req-del-{pane_key}-{key_suffix}"
                            )))
                            .w(px(19.0))
                            .h(px(19.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(danger_hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Delete Request", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_request(&req_id_del, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::Trash)
                                    .size(px(11.0))
                                    .text_color(bt.danger),
                            ),
                    ),
            )
            .into_any_element()
    }

    // ========================================================================
    // Rendering: Request Panel (Params / Headers / Auth / Body)
    // ========================================================================

    fn render_kv_editor(
        &self,
        spec: KvEditorSpec<'_>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let KvEditorSpec {
            rows,
            inputs,
            target,
            add_label,
            id_prefix,
        } = spec;
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let danger_hover_bg = bt.danger.opacity(0.14);

        let mut list = div()
            .id(SharedString::from(format!("{id_prefix}-list-{pane_key}")))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(5.0));

        // Column headers
        list = list.child(
            div()
                .w_full()
                .px(px(4.0))
                .pb(px(3.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().w(px(20.0)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_style(TextStyle::Caption2)
                        .text_color(bt.text_faint)
                        .child(popover::tracked_upper("Key")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_style(TextStyle::Caption2)
                        .text_color(bt.text_faint)
                        .child(popover::tracked_upper("Value")),
                )
                .child(div().w(px(24.0)).flex_none()),
        );

        for (idx, (row, row_inp)) in rows.iter().zip(inputs.iter()).enumerate() {
            let row_id_toggle = row.id.clone();
            let row_id_del = row.id.clone();
            let enabled = row.enabled;
            let accent_col = if bt.accent.s > 0.01 {
                bt.accent
            } else {
                bt.solid
            };
            let check_fg = if bt.accent.s > 0.01 {
                bt.on_accent
            } else {
                bt.on_solid
            };

            list = list.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(!enabled, |el| el.opacity(0.55))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "{id_prefix}-chk-{pane_key}-{idx}"
                            )))
                            .w(px(18.0))
                            .h(px(18.0))
                            .flex_none()
                            .rounded(px(4.5))
                            .border_1()
                            .border_color(if enabled { accent_col } else { bt.border_strong })
                            .bg(if enabled { accent_col } else { bt.input_bg })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_kv_row(target, &row_id_toggle, cx);
                                cx.stop_propagation();
                            }))
                            .when(enabled, |el| {
                                el.child(
                                    bicons::icon(glyph::Check)
                                        .size(px(11.0))
                                        .text_color(check_fg),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(row_inp.key_input.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(row_inp.value_input.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "{id_prefix}-del-{pane_key}-{idx}"
                            )))
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(danger_hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(|window, cx| Tooltip::text("Remove Row", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_kv_row(target, &row_id_del, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            );
        }

        list = list.child(
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-add-{pane_key}")))
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.add_kv_row(target, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(glyph::Plus)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(add_label),
                        ),
                ),
        );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("{id_prefix}-vp-{pane_key}")),
                    list,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_request_panel(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);
        let Some(req) = self.store.active_request() else {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .child("No request selected"),
                )
                .into_any_element();
        };

        let active_params = req
            .params
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .count();
        let active_headers = req
            .headers
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .count();
        let has_auth = !matches!(req.auth, ApiAuth::None);
        let has_body = !matches!(req.body, ApiBody::None);

        let text_col = bt.text;
        let text_muted_col = bt.text_muted;
        let surface_raised_col = bt.surface_raised;
        let border_strong_col = bt.border_strong;
        let tab_pill = |id: &'static str,
                        label: String,
                        active: bool,
                        dot_col: Option<Hsla>,
                        tab: RequestTab,
                        cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{id}-{pane_key}")))
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(BezelTheme::control_radius()))
                .border_1()
                .when(active, |el| {
                    el.bg(surface_raised_col)
                        .border_color(border_strong_col)
                        .text_color(text_col)
                })
                .when(!active, |el| {
                    el.border_color(gpui::transparent_black())
                        .text_color(text_muted_col)
                        .hover(move |s| s.bg(hover_bg).text_color(text_col))
                })
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.request_tab = tab;
                    cx.notify();
                }))
                .when_some(dot_col, |el, col| el.child(status_dot(col).size(px(5.5))))
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(label),
                )
        };

        let params_label = if active_params > 0 {
            format!("Params ({active_params})")
        } else {
            "Params".to_string()
        };
        let headers_label = if active_headers > 0 {
            format!("Headers ({active_headers})")
        } else {
            "Headers".to_string()
        };
        let body_label = match &req.body {
            ApiBody::None => "Body".to_string(),
            other => format!("Body · {}", other.label()),
        };

        let tab_bar = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(tab_pill(
                        "api-req-tab-params",
                        params_label,
                        self.request_tab == RequestTab::Params,
                        None,
                        RequestTab::Params,
                        cx,
                    ))
                    .child(tab_pill(
                        "api-req-tab-headers",
                        headers_label,
                        self.request_tab == RequestTab::Headers,
                        None,
                        RequestTab::Headers,
                        cx,
                    ))
                    .child(tab_pill(
                        "api-req-tab-auth",
                        "Auth".to_string(),
                        self.request_tab == RequestTab::Auth,
                        has_auth.then_some(bt.success),
                        RequestTab::Auth,
                        cx,
                    ))
                    .child(tab_pill(
                        "api-req-tab-body",
                        body_label,
                        self.request_tab == RequestTab::Body,
                        has_body.then_some(info_blue_color(bt)),
                        RequestTab::Body,
                        cx,
                    )),
            )
            .child(
                div()
                    .w(px(150.0))
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(4.5))
                    .bg(bt.ink(0.04))
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .child(self.request_name_input.clone()),
            );

        let body_content: AnyElement = match self.request_tab {
            RequestTab::Params => self.render_kv_editor(
                KvEditorSpec {
                    rows: &req.params,
                    inputs: &self.param_rows,
                    target: KvTarget::Params,
                    add_label: "Add Param",
                    id_prefix: "api-param",
                },
                bt,
                cx,
            ),
            RequestTab::Headers => {
                let preset_pill = |id: &'static str,
                                   label: &'static str,
                                   h_key: &'static str,
                                   h_val: &'static str,
                                   cx: &mut Context<Self>| {
                    div()
                        .id(SharedString::from(format!("{id}-{pane_key}")))
                        .h(px(22.0))
                        .px(px(7.5))
                        .rounded(px(4.5))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_header_preset(h_key, h_val, cx);
                            cx.stop_propagation();
                        }))
                        .child(label)
                };

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .flex_none()
                            .px(px(10.0))
                            .py(px(6.0))
                            .border_b_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption2)
                                    .text_color(bt.text_faint)
                                    .child(popover::tracked_upper("Presets")),
                            )
                            .child(preset_pill(
                                "api-hdr-json",
                                "+ JSON",
                                "Content-Type",
                                "application/json",
                                cx,
                            ))
                            .child(preset_pill(
                                "api-hdr-accept",
                                "+ Accept JSON",
                                "Accept",
                                "application/json",
                                cx,
                            ))
                            .child(preset_pill(
                                "api-hdr-nocache",
                                "+ No-Cache",
                                "Cache-Control",
                                "no-cache",
                                cx,
                            )),
                    )
                    .child(self.render_kv_editor(
                        KvEditorSpec {
                            rows: &req.headers,
                            inputs: &self.header_rows,
                            target: KvTarget::Headers,
                            add_label: "Add Header",
                            id_prefix: "api-hdr",
                        },
                        bt,
                        cx,
                    ))
                    .into_any_element()
            }
            RequestTab::Auth => {
                let auth_mode = match req.auth {
                    ApiAuth::None => 0u8,
                    ApiAuth::Bearer { .. } => 1,
                    ApiAuth::Basic { .. } => 2,
                    ApiAuth::ApiKey { .. } => 3,
                };
                let auth_seg = SegmentedControl::new()
                    .accent_active()
                    .option(
                        SegmentOption::new(("api-auth-none", pane_key), "None", auth_mode == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_auth_mode(0, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-auth-bearer", pane_key), "Bearer", auth_mode == 1)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_auth_mode(1, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-auth-basic", pane_key), "Basic", auth_mode == 2)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_auth_mode(2, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-auth-apikey", pane_key), "API Key", auth_mode == 3)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_auth_mode(3, cx);
                            })),
                    );

                let auth_fields: AnyElement = match auth_mode {
                    1 => div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .child("Bearer Token (sent as Authorization: Bearer <token>)"),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(32.0))
                                .px(px(10.0))
                                .rounded(px(BezelTheme::button_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .child(self.auth_bearer_input.clone()),
                        )
                        .into_any_element(),
                    2 => div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .child("Username"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(32.0))
                                        .px(px(10.0))
                                        .rounded(px(BezelTheme::button_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.auth_basic_user_input.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .child("Password"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(32.0))
                                        .px(px(10.0))
                                        .rounded(px(BezelTheme::button_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.auth_basic_pass_input.clone()),
                                ),
                        )
                        .into_any_element(),
                    3 => {
                        let loc = self.auth_api_key_location;
                        let loc_seg = SegmentedControl::new()
                            .option(
                                SegmentOption::new(
                                    ("api-key-loc-hdr", pane_key),
                                    "Header",
                                    loc == ApiKeyLocation::Header,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_api_key_location(ApiKeyLocation::Header, cx);
                                })),
                            )
                            .option(
                                SegmentOption::new(
                                    ("api-key-loc-qry", pane_key),
                                    "Query Param",
                                    loc == ApiKeyLocation::Query,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_api_key_location(ApiKeyLocation::Query, cx);
                                })),
                            );
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .child("Attach To"),
                                    )
                                    .child(loc_seg),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .child("Key"),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(32.0))
                                            .px(px(10.0))
                                            .rounded(px(BezelTheme::button_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .flex()
                                            .items_center()
                                            .child(self.auth_api_key_input.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .child("Value"),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(32.0))
                                            .px(px(10.0))
                                            .rounded(px(BezelTheme::button_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .flex()
                                            .items_center()
                                            .child(self.auth_api_val_input.clone()),
                                    ),
                            )
                            .into_any_element()
                    }
                    _ => div()
                        .py(px(18.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bicons::icon(glyph::LockOpen)
                                .size(px(14.0))
                                .text_color(bt.text_faint),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .child("This request does not use authentication."),
                        )
                        .into_any_element(),
                };

                let auth_scroll = div()
                    .id(("api-auth-content", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(div().flex().items_center().child(auth_seg))
                    .child(auth_fields);

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("api-auth-vp-{pane_key}")),
                            auth_scroll,
                            Axis::Vertical,
                        )
                        .fill(),
                    )
                    .into_any_element()
            }
            RequestTab::Body => {
                let body_mode = match &req.body {
                    ApiBody::None => 0u8,
                    ApiBody::Json { .. } => 1,
                    ApiBody::GraphQL { .. } => 2,
                    ApiBody::FormUrlEncoded { .. } => 3,
                    ApiBody::Raw { .. } => 4,
                };
                let body_seg = SegmentedControl::new()
                    .accent_active()
                    .option(
                        SegmentOption::new(("api-body-none", pane_key), "None", body_mode == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_body_mode(0, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-body-json", pane_key), "JSON", body_mode == 1)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_body_mode(1, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-body-gql", pane_key), "GraphQL", body_mode == 2)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_body_mode(2, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-body-form", pane_key), "Form", body_mode == 3)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_body_mode(3, cx);
                            })),
                    )
                    .option(
                        SegmentOption::new(("api-body-raw", pane_key), "Raw", body_mode == 4)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_active_body_mode(4, cx);
                            })),
                    );

                let mut body_toolbar = div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(body_seg);

                if body_mode == 1 {
                    let json_status = validate_json_status(self.json_body_area.read(cx).value());
                    let (pill_label, pill_col) = match &json_status {
                        JsonValidationStatus::Empty => ("Empty".to_string(), bt.text_faint),
                        JsonValidationStatus::Valid => ("Valid JSON".to_string(), bt.success),
                        JsonValidationStatus::Invalid(_) => ("Invalid JSON".to_string(), bt.danger),
                    };
                    body_toolbar = body_toolbar.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .px(px(6.5))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(pill_col.opacity(0.14))
                                    .border_1()
                                    .border_color(pill_col.opacity(0.30))
                                    .text_style(TextStyle::Caption)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pill_col)
                                    .child(pill_label),
                            )
                            .child(
                                div()
                                    .id(("api-json-pretty", pane_key))
                                    .h(px(23.0))
                                    .px(px(7.5))
                                    .rounded(px(4.5))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.prettify_json_body(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("Prettify"),
                            )
                            .child(
                                div()
                                    .id(("api-json-minify", pane_key))
                                    .h(px(23.0))
                                    .px(px(7.5))
                                    .rounded(px(4.5))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .hover(move |s| s.bg(hover_bg))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.minify_json_body(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("Minify"),
                            ),
                    );
                } else if body_mode == 4 {
                    let ct_open = self.raw_ct_popup.is_open();
                    let ct_showing = self.raw_ct_popup.get().is_some();
                    let ct_trigger = popover::trigger_press(
                        bt.select_trigger(self.raw_content_type.clone())
                            .id(("api-raw-ct-trigger", pane_key))
                            .h(px(24.0))
                            .px(px(8.0))
                            .py(px(0.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .font_family(font_mono)
                            .text_size(px(11.0))
                            .when(ct_open, |el| el.bg(bt.element_active))
                            .when(!ct_open, |el| el.hover(move |s| s.bg(hover_bg)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                if this.raw_ct_popup.take_press_was_open() {
                                    popover::close_popup(this, cx, |v| &mut v.raw_ct_popup);
                                } else {
                                    this.close_all_popovers(cx);
                                    this.raw_ct_popup.open(());
                                }
                                cx.notify();
                            })),
                        |v| &mut v.raw_ct_popup,
                        cx,
                    );
                    body_toolbar = body_toolbar.child(
                        div()
                            .relative()
                            .flex_none()
                            .child(ct_trigger)
                            .when(ct_showing, |el| el.child(self.render_raw_ct_popover(bt, cx))),
                    );
                }

                let body_editor: AnyElement = match body_mode {
                    1 => div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(10.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .rounded(px(BezelTheme::panel_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(self.json_body_area.clone()),
                        )
                        .into_any_element(),
                    2 => {
                        let vars_status =
                            validate_json_status(self.gql_vars_area.read(cx).value());
                        let (vars_badge, vars_col) = match vars_status {
                            JsonValidationStatus::Empty | JsonValidationStatus::Valid => {
                                ("Valid JSON", bt.success)
                            }
                            JsonValidationStatus::Invalid(_) => ("Invalid JSON", bt.danger),
                        };
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .p(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption2)
                                            .text_color(bt.text_faint)
                                            .child(popover::tracked_upper("Query")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .rounded(px(BezelTheme::panel_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .child(self.gql_query_area.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(120.0))
                                    .flex_none()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_style(TextStyle::Caption2)
                                                    .text_color(bt.text_faint)
                                                    .child(popover::tracked_upper(
                                                        "Variables (JSON)",
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(vars_col)
                                                    .child(vars_badge),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .w_full()
                                            .rounded(px(BezelTheme::panel_radius()))
                                            .bg(bt.input_bg)
                                            .border_1()
                                            .border_color(bt.border)
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .child(self.gql_vars_area.clone()),
                                    ),
                            )
                            .into_any_element()
                    }
                    3 => {
                        let empty: &[KeyValueRow] = &[];
                        let rows = match &req.body {
                            ApiBody::FormUrlEncoded { rows } => rows.as_slice(),
                            _ => empty,
                        };
                        self.render_kv_editor(
                            KvEditorSpec {
                                rows,
                                inputs: &self.form_rows,
                                target: KvTarget::Form,
                                add_label: "Add Field",
                                id_prefix: "api-form",
                            },
                            bt,
                            cx,
                        )
                    }
                    4 => div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .p(px(10.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .rounded(px(BezelTheme::panel_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(self.raw_body_area.clone()),
                        )
                        .into_any_element(),
                    _ => div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.0))
                        .child(
                            bicons::icon(glyph::FileCode)
                                .size(px(20.0))
                                .text_color(bt.text_faint),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text_muted)
                                .child("No request body"),
                        )
                        .into_any_element(),
                };

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(body_toolbar)
                    .child(body_editor)
                    .into_any_element()
            }
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(bt.bg)
            .flex()
            .flex_col()
            .child(tab_bar)
            .child(body_content)
            .into_any_element()
    }

    // ========================================================================
    // Rendering: Response Panel (Telemetry + Pretty / Raw / Headers / Timeline / Table)
    // ========================================================================

    fn render_response_panel(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        // In-flight loading state
        if self.in_flight {
            let painter = Painter::of(cx);
            let spinner =
                mini_gradient_spinner(format!("api-resp-spin-{pane_key}"), 3.2, painter, cx);
            let elapsed_text = self
                .in_flight_started_at
                .map(|t| format_duration_ms(t.elapsed().as_secs_f64() * 1000.0))
                .unwrap_or_else(|| "0 ms".to_string());
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(bt.bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(spinner)
                .child(
                    div()
                        .text_style(TextStyle::Headline)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("Sending request…"),
                )
                .child(
                    div()
                        .font_family(font_mono)
                        .text_size(px(11.5))
                        .text_color(bt.text_muted)
                        .child(elapsed_text),
                )
                .child(
                    ActionButton::new(("api-resp-cancel", pane_key), "Cancel Request")
                        .variant(ButtonVariant::Secondary)
                        .compact()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cancel_in_flight_request(cx);
                        })),
                )
                .into_any_element();
        }

        // Empty state before first execution
        let Some(resp) = self.last_response.as_ref() else {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(bt.bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(40.0))
                        .h(px(40.0))
                        .rounded(px(10.0))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            bicons::icon(glyph::Zap)
                                .size(px(18.0))
                                .text_color(bt.text_muted),
                        ),
                )
                .child(
                    div()
                        .text_style(TextStyle::Body)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("Ready to send"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(kbd_badge("⌘↵", cx))
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .child("to send request"),
                        ),
                )
                .into_any_element();
        };

        let status_tone = status_code_tone(resp.status_code, resp.error.is_some());
        let status_col = status_tone_color(status_tone, bt);
        let status_label = format_status_badge(resp.status_code, &resp.status_text);
        let latency_label = format_duration_ms(resp.timings.total_ms);
        let size_label = format_byte_size(resp.size_bytes);

        let telemetry_bar = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(7.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .px(px(7.5))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .bg(status_col.opacity(0.15))
                            .border_1()
                            .border_color(status_col.opacity(0.35))
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(status_col)
                            .child(status_label),
                    )
                    .child(
                        div()
                            .px(px(6.5))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_faint)
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(latency_label),
                    )
                    .child(
                        div()
                            .px(px(6.5))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_faint)
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(size_label),
                    )
                    .when(resp.redirect_count > 0, |el| {
                        el.child(
                            div()
                                .px(px(6.5))
                                .py(px(2.5))
                                .rounded(px(5.0))
                                .bg(info_blue_color(bt).opacity(0.14))
                                .font_family(font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(info_blue_color(bt))
                                .child(format!(
                                    "{} redirect{}",
                                    resp.redirect_count,
                                    if resp.redirect_count == 1 { "" } else { "s" }
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .id(("api-copy-body-btn", pane_key))
                    .h(px(24.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_raised)
                    .border_1()
                    .border_color(bt.border)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .cursor_pointer()
                    .tooltip(|window, cx| Tooltip::text("Copy Response Body", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.copy_response_body_to_clipboard(cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(glyph::Copy)
                            .size(px(11.5))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text)
                            .child("Copy Body"),
                    ),
            );

        let has_table = self
            .response_cache
            .as_ref()
            .and_then(|c| c.json_table.as_ref())
            .is_some();

        let text_col = bt.text;
        let text_muted_col = bt.text_muted;
        let surface_raised_col = bt.surface_raised;
        let border_strong_col = bt.border_strong;
        let resp_tab_pill = |id: &'static str,
                             label: String,
                             active: bool,
                             accent_dot: Option<Hsla>,
                             tab: ResponseTab,
                             cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{id}-{pane_key}")))
                .h(px(25.0))
                .px(px(8.5))
                .rounded(px(BezelTheme::control_radius()))
                .border_1()
                .when(active, |el| {
                    el.bg(surface_raised_col)
                        .border_color(border_strong_col)
                        .text_color(text_col)
                })
                .when(!active, |el| {
                    el.border_color(gpui::transparent_black())
                        .text_color(text_muted_col)
                        .hover(move |s| s.bg(hover_bg).text_color(text_col))
                })
                .flex()
                .items_center()
                .gap(px(4.5))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.response_tab = tab;
                    cx.notify();
                }))
                .when_some(accent_dot, |el, c| el.child(status_dot(c).size(px(5.0))))
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(label),
                )
        };

        let resp_tab_bar = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(5.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(resp_tab_pill(
                "api-resp-pretty",
                "Pretty".to_string(),
                self.response_tab == ResponseTab::Pretty,
                None,
                ResponseTab::Pretty,
                cx,
            ))
            .child(resp_tab_pill(
                "api-resp-raw",
                "Raw".to_string(),
                self.response_tab == ResponseTab::Raw,
                None,
                ResponseTab::Raw,
                cx,
            ))
            .child(resp_tab_pill(
                "api-resp-headers",
                format!("Headers ({})", resp.headers.len()),
                self.response_tab == ResponseTab::Headers,
                None,
                ResponseTab::Headers,
                cx,
            ))
            .child(resp_tab_pill(
                "api-resp-timeline",
                "Timeline".to_string(),
                self.response_tab == ResponseTab::Timeline,
                None,
                ResponseTab::Timeline,
                cx,
            ))
            .child(resp_tab_pill(
                "api-resp-table",
                "Table / Chart".to_string(),
                self.response_tab == ResponseTab::Table,
                has_table.then_some(bt.success),
                ResponseTab::Table,
                cx,
            ));

        let error_callout: Option<AnyElement> = resp.error.as_ref().map(|err_msg| {
            div()
                .w_full()
                .flex_none()
                .px(px(12.0))
                .py(px(10.0))
                .bg(bt.danger.opacity(0.09))
                .border_b_1()
                .border_color(bt.danger.opacity(0.28))
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::TriangleAlert)
                        .size(px(14.0))
                        .text_color(bt.danger),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.danger)
                                .child("Request Failed"),
                        )
                        .child(
                            div()
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text)
                                .child(err_msg.clone()),
                        ),
                )
                .into_any_element()
        });

        let tab_body: AnyElement = match self.response_tab {
            ResponseTab::Pretty => self.render_response_pretty(resp, bt, cx),
            ResponseTab::Raw => self.render_response_raw(resp, bt, cx),
            ResponseTab::Headers => self.render_response_headers(resp, bt, cx),
            ResponseTab::Timeline => self.render_response_timeline(resp, bt),
            ResponseTab::Table => self.render_response_table_chart(bt, cx),
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(bt.bg)
            .flex()
            .flex_col()
            .child(telemetry_bar)
            .child(resp_tab_bar)
            .when_some(error_callout, |el, banner| el.child(banner))
            .child(tab_body)
            .into_any_element()
    }

    fn render_load_more_lines(
        &self,
        shown: usize,
        total: usize,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let next = next_response_limit(shown, total);
        let tab = self.response_tab;
        let hover_bg = bt.element_hover;
        div()
            .id(("api-resp-load-more", self.pane_id.0.as_u64_pair().0))
            .flex_none()
            .mt(px(8.0))
            .mx(px(10.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .bg(bt.surface_raised)
            .border_1()
            .border_color(bt.border)
            .text_style(TextStyle::Caption)
            .text_color(bt.accent)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(cache) = this.response_cache.as_mut() {
                    match tab {
                        ResponseTab::Pretty => cache.pretty_limit = next,
                        ResponseTab::Raw => cache.raw_limit = next,
                        _ => return,
                    }
                    cx.notify();
                }
            }))
            .child(format!(
                "Load {} more · {shown} of {total} lines shown",
                next - shown
            ))
            .into_any_element()
    }

    fn render_response_pretty(
        &self,
        resp: &ApiResponse,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let query_raw = self.response_search_input.read(cx).value().trim().to_string();
        let query_lower = query_raw.to_ascii_lowercase();

        let (lines_slice, is_json, limit): (&[String], bool, usize) = match self.response_cache.as_ref() {
            Some(cache) => (&cache.pretty_lines, cache.is_json, cache.pretty_limit),
            None => (&[], false, RESPONSE_PAGE_LINES),
        };

        // Count all matches for the filter bar, but only retain the visible page range.
        let mut matches = lines_slice.iter().enumerate().filter(|(_, line)| {
            query_lower.is_empty() || line.to_ascii_lowercase().contains(&query_lower)
        });
        let matching: Vec<_> = matches.by_ref().take(limit).collect();
        let total_matching = if query_lower.is_empty() {
            lines_slice.len()
        } else {
            matching.len() + matches.count()
        };

        let filter_bar = div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Search)
                            .size(px(11.5))
                            .text_color(bt.text_faint),
                    )
                    .child(div().flex_1().min_w_0().child(self.response_search_input.clone()))
                    .when(!query_raw.is_empty(), |el| {
                        el.child(
                            div()
                                .id(("api-resp-search-clear", pane_key))
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.response_search_input
                                        .update(cx, |i, cx| i.clear(cx));
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(10.5))
                                        .text_color(bt.text_muted),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(font_mono.clone())
                    .text_size(px(10.5))
                    .text_color(bt.text_faint)
                    .child(if query_raw.is_empty() {
                        format!("{} lines", lines_slice.len())
                    } else {
                        format!("{total_matching} / {} lines", lines_slice.len())
                    }),
            );

        let mut code_body = div()
            .id(("api-resp-pretty-lines", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .py(px(8.0))
            .px(px(6.0))
            .flex()
            .flex_col();

        if resp.body.is_empty() && resp.error.is_none() {
            code_body = code_body.child(
                div()
                    .p(px(16.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("(Empty response body)"),
            );
        } else if matching.is_empty() {
            code_body = code_body.child(
                div()
                    .p(px(16.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("No response lines match your filter."),
            );
        } else {
            for (line_idx, line) in matching {
                let runs = highlight_response_line(line, is_json, &query_lower, bt);
                let line_el: AnyElement = if line.is_empty() {
                    div().h(px(17.0)).child(" ").into_any_element()
                } else {
                    StyledText::new(SharedString::from(line.clone()))
                        .with_runs(runs)
                        .into_any_element()
                };

                code_body = code_body.child(
                    div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .px(px(6.0))
                        .py(px(0.5))
                        .child(
                            div()
                                .w(px(36.0))
                                .flex_none()
                                .text_right()
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(format!("{}", line_idx + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .line_height(px(17.5))
                                .child(line_el),
                        ),
                );
            }

            if total_matching > limit {
                code_body =
                    code_body.child(self.render_load_more_lines(limit, total_matching, bt, cx));
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(filter_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("api-resp-pretty-vp-{pane_key}")),
                            code_body,
                            Axis::Vertical,
                        )
                        .fill(),
                    ),
            )
            .into_any_element()
    }

    fn render_response_raw(
        &self,
        resp: &ApiResponse,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let (raw_lines, limit): (&[String], usize) = match self.response_cache.as_ref() {
            Some(cache) => (&cache.raw_lines, cache.raw_limit),
            None => (&[], RESPONSE_PAGE_LINES),
        };

        let mut content = div()
            .id(("api-resp-raw-lines", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(10.0))
            .flex()
            .flex_col();

        if resp.body.is_empty() {
            content = content.child(
                div()
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("(Empty response body)"),
            );
        } else {
            for (idx, line) in raw_lines.iter().take(limit).enumerate() {
                content = content.child(
                    div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(36.0))
                                .flex_none()
                                .text_right()
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child(format!("{}", idx + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .line_height(px(17.5))
                                .text_color(bt.text)
                                .child(if line.is_empty() {
                                    " ".to_string()
                                } else {
                                    line.clone()
                                }),
                        ),
                );
            }
            if raw_lines.len() > limit {
                content = content.child(self.render_load_more_lines(limit, raw_lines.len(), bt, cx));
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("api-resp-raw-vp-{pane_key}")),
                    content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_response_headers(
        &self,
        resp: &ApiResponse,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;

        let mut content = div()
            .id(("api-resp-hdr-list", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if resp.headers.is_empty() {
            content = content.child(
                div()
                    .p(px(12.0))
                    .text_style(TextStyle::Callout)
                    .text_color(bt.text_muted)
                    .child("No response headers received."),
            );
        } else {
            content = content.child(
                div()
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(170.0))
                            .flex_none()
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("Header")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("Value (click to copy)")),
                    ),
            );

            for (idx, (k, v)) in resp.headers.iter().enumerate() {
                let copy_val = v.clone();
                let zebra = !idx.is_multiple_of(2);
                content = content.child(
                    div()
                        .id(SharedString::from(format!("api-resp-hdr-{pane_key}-{idx}")))
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(4.0))
                        .when(zebra, |el| el.bg(bt.ink(0.03)))
                        .hover(move |s| s.bg(hover_bg))
                        .cursor_pointer()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_val.clone()));
                            this.show_toast("Copied header value", ToastTone::Success, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .w(px(170.0))
                                .flex_none()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.syntax.function)
                                .truncate()
                                .child(k.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .child(v.clone()),
                        ),
                );
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("api-resp-hdr-vp-{pane_key}")),
                    content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_response_timeline(&self, resp: &ApiResponse, bt: &BezelTheme) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let segments = compute_timeline_segments(&resp.timings);

        let mut content = div()
            .id(("api-resp-timeline", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(14.0));

        content = content.child(
            div()
                .w_full()
                .p(px(12.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_style(TextStyle::Body)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child("Timing Waterfall"),
                        )
                        .child(
                            div()
                                .font_family(font_mono.clone())
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(format!(
                                    "Total {}",
                                    format_duration_ms(resp.timings.total_ms)
                                )),
                        ),
                )
                .children(segments.into_iter().map(|seg| {
                    let bar_col = status_tone_color(seg.tone, bt);
                    let visible_w = if seg.duration_ms > 0.0 {
                        seg.width_pct.max(0.015).min(1.0 - seg.start_pct)
                    } else {
                        0.0
                    };
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(138.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(status_dot(bar_col))
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .child(seg.label),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(10.0))
                                .rounded(px(5.0))
                                .bg(bt.ink(0.06))
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .when(seg.start_pct > 0.0, |el| {
                                    el.child(div().w(relative(seg.start_pct)).h_full())
                                })
                                .when(visible_w > 0.0, |el| {
                                    el.child(
                                        div()
                                            .w(relative(visible_w))
                                            .h_full()
                                            .rounded(px(5.0))
                                            .bg(bar_col),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .w(px(66.0))
                                .flex_none()
                                .text_right()
                                .font_family(font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text)
                                .child(format_duration_ms(seg.duration_ms)),
                        )
                })),
        );

        if !resp.effective_url.is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_raised)
                    .border_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("Effective URL")),
                    )
                    .child(
                        div()
                            .font_family(font_mono)
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child(resp.effective_url.clone()),
                    ),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("api-resp-time-vp-{pane_key}")),
                    content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_response_table_chart(
        &self,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;

        let Some(cache) = self.response_cache.as_ref() else {
            return div().flex_1().min_h_0().into_any_element();
        };

        let Some(table) = cache.json_table.as_ref() else {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(glyph::ChartColumn)
                        .size(px(20.0))
                        .text_color(bt.text_faint),
                )
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("No tabular JSON array detected"),
                )
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child("Returns a JSON array of objects (or { data: [...] }) to view table & bar chart."),
                )
                .into_any_element();
        };

        let mut content = div()
            .id(("api-resp-table-body", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(14.0));

        // Quick horizontal bar visualization when numeric columns exist
        if !table.numeric_columns.is_empty() {
            let selected_idx = cache
                .selected_chart_col
                .min(table.numeric_columns.len().saturating_sub(1));
            let active_col = &table.numeric_columns[selected_idx];
            let bar_accent = if bt.accent.s > 0.01 {
                bt.accent
            } else {
                info_blue_color(bt)
            };

            let mut chart_card = div()
                .w_full()
                .p(px(12.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_card)
                .border_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .gap(px(9.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bicons::icon(glyph::ChartColumn)
                                        .size(px(13.0))
                                        .text_color(bar_accent),
                                )
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(format!("Distribution · {}", active_col.name)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .children(table.numeric_columns.iter().enumerate().map(
                                    |(c_idx, nc)| {
                                        let is_sel = c_idx == selected_idx;
                                        div()
                                            .id(SharedString::from(format!(
                                                "api-chart-col-{pane_key}-{c_idx}"
                                            )))
                                            .px(px(6.5))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .when(is_sel, |el| {
                                                el.bg(bar_accent.opacity(0.16))
                                                    .border_color(bar_accent.opacity(0.35))
                                                    .text_color(bt.text)
                                            })
                                            .when(!is_sel, |el| {
                                                el.border_color(bt.border_faint)
                                                    .text_color(bt.text_muted)
                                                    .hover(move |s| s.bg(hover_bg))
                                            })
                                            .cursor_pointer()
                                            .font_family(font_mono.clone())
                                            .text_size(px(10.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(cache) = this.response_cache.as_mut() {
                                                    cache.selected_chart_col = c_idx;
                                                }
                                                cx.notify();
                                            }))
                                            .child(nc.name.clone())
                                    },
                                )),
                        ),
                );

            for (label, val) in &active_col.values {
                let ratio = ((val.abs() / active_col.max_abs.max(1e-9)) as f32).clamp(0.02, 1.0);
                let fill_col = if *val < 0.0 { bt.danger } else { bar_accent };
                chart_card = chart_card.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(110.0))
                                .flex_none()
                                .truncate()
                                .font_family(font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(9.0))
                                .rounded(px(4.5))
                                .bg(bt.ink(0.06))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w(relative(ratio))
                                        .h_full()
                                        .rounded(px(4.5))
                                        .bg(fill_col),
                                ),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .flex_none()
                                .text_right()
                                .font_family(font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(bt.text)
                                .child(format_compact_number(*val)),
                        ),
                );
            }

            content = content.child(chart_card);
        }

        // Tabular preview card
        let subtitle = match &table.source_path {
            Some(path) => format!(
                "{} rows · {} columns (from .{path})",
                table.total_rows,
                table.columns.len()
            ),
            None => format!("{} rows · {} columns", table.total_rows, table.columns.len()),
        };

        let mut table_card = div()
            .w_full()
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bt.surface_card)
            .border_1()
            .border_color(bt.border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("Tabular Preview"),
                    )
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(bt.ink(0.04))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(table.columns.iter().map(|col| {
                        div()
                            .flex_1()
                            .min_w(px(64.0))
                            .truncate()
                            .font_family(font_mono.clone())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text_muted)
                            .child(col.clone())
                    })),
            );

        for (r_idx, row) in table.rows.iter().enumerate() {
            let zebra = !r_idx.is_multiple_of(2);
            table_card = table_card.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(5.5))
                    .when(zebra, |el| el.bg(bt.ink(0.025)))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(row.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w(px(64.0))
                            .truncate()
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(bt.text)
                            .child(cell.clone())
                    })),
            );
        }

        content = content.child(table_card);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("api-resp-table-vp-{pane_key}")),
                    content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    // ========================================================================
    // Rendering: Floating Modals (Import cURL & Environment Variables)
    // ========================================================================

    fn render_import_curl_modal(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);

        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                ActionButton::new(("api-curl-cancel", pane_key), "Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_import_curl_modal = false;
                        this.curl_import_error = None;
                        cx.notify();
                    })),
            )
            .child(
                ActionButton::new(("api-curl-submit", pane_key), "Import Request")
                    .variant(ButtonVariant::Primary)
                    .icon(IconName::Check)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.submit_import_curl(cx);
                    })),
            );

        ModalDialog::new(("api-import-curl-modal", pane_key))
            .width(px(560.0))
            .icon(IconName::Terminal)
            .title("Import cURL Command")
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.show_import_curl_modal = false;
                this.curl_import_error = None;
                cx.notify();
            }))
            .footer(footer)
            .child(
                div()
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_muted)
                    .child("Paste any single-line or multiline cURL command (supports -X, -H, -d, --data-raw, -u, query params, JSON, GraphQL, and form bodies)."),
            )
            .child(
                div()
                    .w_full()
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(if self.curl_import_error.is_some() {
                        bt.danger
                    } else {
                        bt.border_strong
                    })
                    .overflow_hidden()
                    .child(self.curl_import_area.clone()),
            )
            .when_some(self.curl_import_error.as_ref(), |el, err| {
                el.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.danger.opacity(0.10))
                        .border_1()
                        .border_color(bt.danger.opacity(0.30))
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            bicons::icon(glyph::TriangleAlert)
                                .size(px(13.0))
                                .text_color(bt.danger),
                        )
                        .child(
                            div()
                                .flex_1()
                                .font_family(font_mono)
                                .text_size(px(11.0))
                                .text_color(bt.danger)
                                .child(err.clone()),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_env_modal(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let hover_bg = bt.element_hover;
        let danger_hover_bg = bt.danger.opacity(0.16);
        let active_env_id = self.store.active_environment_id.as_deref();
        let editing_env_id = self.editing_env_id.as_deref();
        let editing_env = editing_env_id
            .and_then(|id| self.store.environments.iter().find(|e| e.id == id));

        let env_list_content = div()
            .id(("api-env-modal-list", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .children(self.store.environments.iter().enumerate().map(|(idx, env)| {
                let is_editing = editing_env_id == Some(env.id.as_str());
                let is_active = active_env_id == Some(env.id.as_str());
                let id_sel = env.id.clone();
                let id_del = env.id.clone();
                let group_id = SharedString::from(format!("api-env-item-{pane_key}-{idx}"));
                div()
                    .id(group_id.clone())
                    .group(group_id.clone())
                    .w_full()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .when(is_editing, |el| el.bg(bt.element_active))
                    .when(!is_editing, |el| el.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_editing_env(id_sel.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(status_dot(if is_active {
                                bt.success
                            } else {
                                bt.text_faint
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_style(TextStyle::Callout)
                                    .text_color(if is_editing { bt.text } else { bt.text_muted })
                                    .child(env.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("api-env-del-{pane_key}-{idx}")))
                            .w(px(19.0))
                            .h(px(19.0))
                            .rounded(px(4.0))
                            .opacity(0.0)
                            .group_hover(group_id, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(danger_hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_environment(&id_del, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::Trash)
                                    .size(px(10.5))
                                    .text_color(bt.danger),
                            ),
                    )
            }));

        let left_col = div()
            .w(px(176.0))
            .flex_none()
            .h_full()
            .rounded(px(BezelTheme::control_radius()))
            .bg(bt.surface)
            .border_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            SharedString::from(format!("api-env-list-vp-{pane_key}")),
                            env_list_content,
                            Axis::Vertical,
                        )
                        .fill(),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .p(px(6.0))
                    .border_t_1()
                    .border_color(bt.border_faint)
                    .child(
                        div()
                            .id(("api-env-new-btn", pane_key))
                            .w_full()
                            .h(px(26.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border)
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_environment(cx);
                                cx.stop_propagation();
                            }))
                            .child(bicons::icon(glyph::Plus).size(px(11.5)).text_color(bt.text))
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child("New Environment"),
                            ),
                    ),
            );

        let right_col: AnyElement = if let Some(env) = editing_env {
            let is_active = active_env_id == Some(env.id.as_str());
            let toggle_id = env.id.clone();
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .rounded(px(BezelTheme::control_radius()))
                .bg(bt.bg)
                .border_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .flex_none()
                        .p(px(10.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .h(px(30.0))
                                .px(px(9.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .child(self.env_name_input.clone()),
                        )
                        .child(
                            ActionButton::new(
                                ("api-env-set-active", pane_key),
                                if is_active { "Active" } else { "Set Active" },
                            )
                            .variant(if is_active {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Secondary
                            })
                            .compact()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store.active_environment_id = if is_active {
                                    None
                                } else {
                                    Some(toggle_id.clone())
                                };
                                this.persist_store_quiet();
                                cx.notify();
                            })),
                        ),
                )
                .child(self.render_kv_editor(
                    KvEditorSpec {
                        rows: &env.variables,
                        inputs: &self.env_var_rows,
                        target: KvTarget::EnvVars,
                        add_label: "Add Variable",
                        id_prefix: "api-env-var",
                    },
                    bt,
                    cx,
                ))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .h_full()
                .rounded(px(BezelTheme::control_radius()))
                .bg(bt.bg)
                .border_1()
                .border_color(bt.border)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .child("Create an environment to manage {{variables}}."),
                )
                .into_any_element()
        };

        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_faint)
                    .child("Changes auto-save to .term-emu/api-client.json"),
            )
            .child(
                ActionButton::new(("api-env-done", pane_key), "Done")
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_env_modal = false;
                        cx.notify();
                    })),
            );

        ModalDialog::new(("api-env-modal", pane_key))
            .width(px(660.0))
            .height(px(460.0))
            .icon(IconName::Sliders)
            .title("Environment Variables")
            .body_padding(px(12.0))
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.show_env_modal = false;
                cx.notify();
            }))
            .footer(footer)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap(px(10.0))
                    .child(left_col)
                    .child(right_col),
            )
            .into_any_element()
    }
}

impl Render for ApiClientView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let pane_key = self.pane_id.0.as_u64_pair().0;

        let measured_width = self.pane_width_px.get();
        let pane_width_px = if measured_width > 1.0 {
            measured_width
        } else {
            f32::from(window.viewport_size().width)
        };
        let side_by_side = if self.sidebar_open {
            pane_width_px >= SPLIT_WIDE_WITH_SIDEBAR_PX
        } else {
            pane_width_px >= SPLIT_WIDE_NO_SIDEBAR_PX
        };
        let compact_bar = pane_width_px < 760.0;

        let pane_width_cell = Rc::clone(&self.pane_width_px);
        let weak_self = cx.entity().downgrade();
        let sidebar_open_now = self.sidebar_open;
        let width_observer = canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                let width = f32::from(bounds.size.width);
                if width > 1.0 {
                    let prev_width = pane_width_cell.replace(width);
                    let threshold = if sidebar_open_now {
                        SPLIT_WIDE_WITH_SIDEBAR_PX
                    } else {
                        SPLIT_WIDE_NO_SIDEBAR_PX
                    };
                    let split_changed = (prev_width >= threshold) != (width >= threshold);
                    let bar_changed = (prev_width < 760.0) != (width < 760.0);
                    if prev_width <= 1.0 || split_changed || bar_changed {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            },
        )
        .w_full()
        .h(px(0.0))
        .flex_none();

        let request_panel = self.render_request_panel(&bt, cx);
        let response_panel = self.render_response_panel(&bt, cx);

        let split_workspace = if side_by_side {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .border_r_1()
                        .border_color(bt.border)
                        .flex()
                        .flex_col()
                        .child(request_panel),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(response_panel),
                )
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .border_b_1()
                        .border_color(bt.border)
                        .flex()
                        .flex_col()
                        .child(request_panel),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(response_panel),
                )
        };

        let toast_overlay = self.toast.as_ref().map(|toast| {
            let (col, g) = match toast.tone {
                ToastTone::Success => (bt.success, glyph::CircleCheck),
                ToastTone::Info => (info_blue_color(&bt), glyph::Info),
                ToastTone::Danger => (bt.danger, glyph::TriangleAlert),
            };
            div()
                .absolute()
                .bottom(px(14.0))
                .right(px(16.0))
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(col.opacity(0.35))
                .shadow(bezel::theme::surface_shadows())
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(bicons::icon(g).size(px(13.0)).text_color(col))
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(toast.message.clone()),
                )
        });

        div()
            .id(("api-client-root", pane_key))
            .relative()
            .size_full()
            .bg(bt.bg)
            .font_family(font_sans)
            .text_color(bt.text)
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.emit(ApiClientViewEvent::Focused(this.pane_id));
                }),
            )
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(width_observer)
            .child(self.render_top_request_bar(&bt, compact_bar, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .when(self.sidebar_open, |el| {
                        el.child(self.render_sidebar(&bt, cx))
                    })
                    .child(split_workspace),
            )
            .when_some(toast_overlay, |el, t| el.child(t))
            .when(self.show_import_curl_modal, |el| {
                el.child(self.render_import_curl_modal(&bt, cx))
            })
            .when(self.show_env_modal, |el| {
                el.child(self.render_env_modal(&bt, cx))
            })
    }
}

// ============================================================================
// Pure Helper Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_preview_loads_full_pages_then_the_remaining_lines() {
        assert_eq!(next_response_limit(1200, 2501), 2400);
        assert_eq!(next_response_limit(2400, 2501), 2501);
        assert_eq!(next_response_limit(2501, 2501), 2501);
    }

    #[test]
    fn method_tones_and_short_badges_cover_all_verbs() {
        assert_eq!(method_tone(HttpMethod::Get), MethodTone::Get);
        assert_eq!(method_tone(HttpMethod::Post), MethodTone::Post);
        assert_eq!(method_tone(HttpMethod::Put), MethodTone::Put);
        assert_eq!(method_tone(HttpMethod::Patch), MethodTone::Patch);
        assert_eq!(method_tone(HttpMethod::Delete), MethodTone::Delete);
        assert_eq!(method_tone(HttpMethod::Head), MethodTone::Muted);
        assert_eq!(method_tone(HttpMethod::Options), MethodTone::Muted);

        assert_eq!(method_short_badge(HttpMethod::Get), "GET");
        assert_eq!(method_short_badge(HttpMethod::Post), "POST");
        assert_eq!(method_short_badge(HttpMethod::Put), "PUT");
        assert_eq!(method_short_badge(HttpMethod::Patch), "PTCH");
        assert_eq!(method_short_badge(HttpMethod::Delete), "DEL");
        assert_eq!(method_short_badge(HttpMethod::Head), "HEAD");
        assert_eq!(method_short_badge(HttpMethod::Options), "OPT");
    }

    #[test]
    fn status_code_tone_buckets_and_badges_behave_accurately() {
        assert_eq!(status_code_tone(200, false), StatusTone::Success);
        assert_eq!(status_code_tone(204, false), StatusTone::Success);
        assert_eq!(status_code_tone(301, false), StatusTone::Info);
        assert_eq!(status_code_tone(404, false), StatusTone::Warning);
        assert_eq!(status_code_tone(503, false), StatusTone::Danger);
        assert_eq!(status_code_tone(0, false), StatusTone::Danger);
        assert_eq!(status_code_tone(200, true), StatusTone::Danger);

        assert_eq!(format_status_badge(200, ""), "200 OK");
        assert_eq!(format_status_badge(404, "Not Found"), "404 Not Found");
        assert_eq!(format_status_badge(0, ""), "ERROR");
    }

    #[test]
    fn format_duration_ms_handles_sub_ms_ms_and_seconds() {
        assert_eq!(format_duration_ms(0.0), "0 ms");
        assert_eq!(format_duration_ms(0.45), "0.45 ms");
        assert_eq!(format_duration_ms(42.3), "42 ms");
        assert_eq!(format_duration_ms(1250.0), "1.25 s");
        assert_eq!(format_duration_ms(f64::NAN), "0 ms");
    }

    #[test]
    fn compose_display_url_syncs_enabled_params_and_preserves_templates() {
        let mut disabled = KeyValueRow::new("debug", "1");
        disabled.enabled = false;
        let params = vec![
            KeyValueRow::new("env", "{{stage}}"),
            disabled,
            KeyValueRow::new("limit", "25"),
        ];
        assert_eq!(
            compose_display_url("{{base_url}}/v1/users?stale=true", &params),
            "{{base_url}}/v1/users?env={{stage}}&limit=25"
        );
        assert_eq!(
            compose_display_url("https://api.example.com/health#top", &[]),
            "https://api.example.com/health#top"
        );
    }

    #[test]
    fn compose_display_url_round_trips_special_chars_and_templates() {
        let params = vec![
            KeyValueRow::new("filter", "a&b=c#d+e%20{{stage}}"),
            KeyValueRow::new("expr+1", "x=1&y=2#frag"),
            KeyValueRow::new("rate", "100%"),
        ];
        let composed = compose_display_url("https://api.example.com/v1/search#section", &params);
        assert!(
            composed.contains("{{stage}}"),
            "template syntax must stay readable in display URL: {composed}"
        );
        assert_eq!(
            composed,
            "https://api.example.com/v1/search?filter=a%26b%3Dc%23d%2Be%2520{{stage}}&expr%2B1=x%3D1%26y%3D2%23frag&rate=100%25#section"
        );

        let (base, parsed) = parse_query_params_from_url(&composed);
        assert_eq!(base, "https://api.example.com/v1/search#section");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].key, "filter");
        assert_eq!(parsed[0].value, "a&b=c#d+e%20{{stage}}");
        assert_eq!(parsed[1].key, "expr+1");
        assert_eq!(parsed[1].value, "x=1&y=2#frag");
        assert_eq!(parsed[2].key, "rate");
        assert_eq!(parsed[2].value, "100%");
    }

    #[test]
    fn compact_history_url_strips_scheme_and_trailing_slash() {
        assert_eq!(
            compact_history_url("https://api.example.com/v1/items/"),
            "api.example.com/v1/items"
        );
        assert_eq!(
            compact_history_url("http://localhost:3000/health"),
            "localhost:3000/health"
        );
        assert_eq!(compact_history_url("  "), "(no url)");
    }

    #[test]
    fn timeline_segments_compute_accurate_waterfall_offsets_and_widths() {
        let timings = ApiTimings {
            dns_ms: 10.0,
            connect_ms: 20.0,
            tls_ms: 30.0,
            ttfb_ms: 110.0, // server wait = 110 - (10+20+30) = 50ms
            total_ms: 200.0, // download = 200 - 110 = 90ms
        };
        let segs = compute_timeline_segments(&timings);
        assert_eq!(segs.len(), 5);

        assert!((segs[0].start_pct - 0.0).abs() < 1e-4);
        assert!((segs[0].width_pct - 0.05).abs() < 1e-4);

        assert!((segs[1].start_pct - 0.05).abs() < 1e-4);
        assert!((segs[1].width_pct - 0.10).abs() < 1e-4);

        assert!((segs[2].start_pct - 0.15).abs() < 1e-4);
        assert!((segs[2].width_pct - 0.15).abs() < 1e-4);

        assert!((segs[3].start_pct - 0.30).abs() < 1e-4);
        assert!((segs[3].width_pct - 0.25).abs() < 1e-4);
        assert!((segs[3].duration_ms - 50.0).abs() < 1e-4);

        assert!((segs[4].start_pct - 0.55).abs() < 1e-4);
        assert!((segs[4].width_pct - 0.45).abs() < 1e-4);
        assert!((segs[4].duration_ms - 90.0).abs() < 1e-4);

        // Zero-duration edge case stays finite and clamped
        let zero_segs = compute_timeline_segments(&ApiTimings::default());
        for s in zero_segs {
            assert!(s.start_pct.is_finite() && (0.0..=1.0).contains(&s.start_pct));
            assert!(s.width_pct.is_finite() && (0.0..=1.0).contains(&s.width_pct));
        }
    }

    #[test]
    fn extract_json_table_supports_top_level_and_wrapped_arrays_with_numeric_columns() {
        let top_level = r#"[
            {"name": "alpha", "latency_ms": 12.5, "ok": true},
            {"name": "beta", "latency_ms": 48.0, "ok": false}
        ]"#;
        let table = extract_json_table(top_level).expect("should parse top-level JSON array");
        assert_eq!(table.total_rows, 2);
        assert_eq!(table.source_path, None);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.numeric_columns.len(), 1);
        assert_eq!(table.numeric_columns[0].name, "latency_ms");
        assert!((table.numeric_columns[0].max_abs - 48.0).abs() < 1e-6);

        let wrapped = r#"{"status": "ok", "data": [{"id": 1, "score": 90}, {"id": 2, "score": 75}]}"#;
        let wrapped_table = extract_json_table(wrapped).expect("should unwrap data array");
        assert_eq!(wrapped_table.source_path.as_deref(), Some("data"));
        assert_eq!(wrapped_table.total_rows, 2);
        assert_eq!(wrapped_table.numeric_columns.len(), 2);

        // Primitives or plain single objects without arrays return None
        assert!(extract_json_table(r#"{"ok": true}"#).is_none());
        assert!(extract_json_table("not json").is_none());
    }
}
