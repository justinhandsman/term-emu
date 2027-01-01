use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Time window filter for the OMP Usage Insights view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OmpUsageRange {
    Last7Days,
    Last14Days,
    #[default]
    Last30Days,
    AllTime,
}

impl OmpUsageRange {
    pub const ALL: &[Self] = &[
        Self::Last7Days,
        Self::Last14Days,
        Self::Last30Days,
        Self::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Last7Days => "7D",
            Self::Last14Days => "14D",
            Self::Last30Days => "30D",
            Self::AllTime => "All",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Last7Days => "Last 7 days",
            Self::Last14Days => "Last 14 days",
            Self::Last30Days => "Last 30 days",
            Self::AllTime => "All recorded sessions",
        }
    }

    pub fn days_window(self) -> Option<i64> {
        match self {
            Self::Last7Days => Some(7),
            Self::Last14Days => Some(14),
            Self::Last30Days => Some(30),
            Self::AllTime => None,
        }
    }
}

/// Token breakdown series for the stacked area chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    CacheRead,
    Input,
    CacheWrite,
    Output,
}

impl TokenKind {
    /// Bottom-to-top stacking order (CacheRead forms the broad base, Output caps the top).
    pub const STACK_ORDER: &[Self] = &[
        Self::CacheRead,
        Self::Input,
        Self::CacheWrite,
        Self::Output,
    ];

    /// Top-to-bottom tooltip display order (matching the Volt Usage Insights card).
    pub const TOOLTIP_ORDER: &[Self] = &[
        Self::Output,
        Self::CacheWrite,
        Self::Input,
        Self::CacheRead,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CacheRead => "Cache read",
            Self::Input => "Input",
            Self::CacheWrite => "Cache write",
            Self::Output => "Output",
        }
    }

    pub fn headline_plural(self) -> &'static str {
        match self {
            Self::CacheRead => "cache reads",
            Self::Input => "fresh input",
            Self::CacheWrite => "cache writes",
            Self::Output => "output",
        }
    }
}

/// Single parsed usage event from an OMP session `.jsonl` transcript.
#[derive(Debug, Clone)]
pub struct OmpUsageEvent {
    /// Local calendar day as days since 1970-01-01.
    pub day_epoch: i64,
    pub session_id: String,
    pub project_key: String,
    pub project_label: String,
    pub model: String,
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_total: f64,
}

/// Cached raw dataset loaded from `~/.omp/agent/sessions`.
#[derive(Debug, Clone)]
pub struct OmpUsageDataset {
    pub sessions_dir: PathBuf,
    pub sessions_dir_exists: bool,
    pub scanned_files: usize,
    pub scan_ms: u64,
    pub today_day_epoch: i64,
    pub events: Vec<OmpUsageEvent>,
    pub projects: Vec<(String, String)>,
}

impl OmpUsageDataset {
    pub fn empty(sessions_dir: PathBuf) -> Self {
        let today_day_epoch = current_local_day_epoch(local_utc_offset_seconds());
        Self {
            sessions_dir,
            sessions_dir_exists: false,
            scanned_files: 0,
            scan_ms: 0,
            today_day_epoch,
            events: Vec::new(),
            projects: Vec::new(),
        }
    }
}

/// One contiguous calendar day in the aggregated report.
#[derive(Debug, Clone)]
pub struct DailyUsageBucket {
    pub day_epoch: i64,
    pub date_iso: String,
    pub short_label: String,
    pub tooltip_label: String,
    pub cache_read_tokens: u64,
    pub input_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub requests: u64,
    /// Per-model spend aligned to `report.chart_models` indices (plus optional `"Other"` slot).
    pub model_spend: Vec<f64>,
    /// Per-model tokens aligned to `report.chart_models` indices (plus optional `"Other"` slot).
    pub model_tokens: Vec<u64>,
}

impl DailyUsageBucket {
    pub fn tokens_for_kind(&self, kind: TokenKind) -> u64 {
        match kind {
            TokenKind::CacheRead => self.cache_read_tokens,
            TokenKind::Input => self.input_tokens,
            TokenKind::CacheWrite => self.cache_write_tokens,
            TokenKind::Output => self.output_tokens,
        }
    }
}

/// Summary totals over the active range and filter.
#[derive(Debug, Clone, Default)]
pub struct UsageTotals {
    pub cache_read_tokens: u64,
    pub input_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub requests: u64,
    pub active_days: usize,
    pub session_count: usize,
    pub cache_hit_pct: f64,
}

/// Model-level rollup for the legend and breakdown table.
#[derive(Debug, Clone)]
pub struct ModelUsageSummary {
    pub model: String,
    pub provider: String,
    pub total_cost: f64,
    pub cost_share_pct: f64,
    pub token_share_pct: f64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub requests: u64,
    pub color_slot: usize,
}

/// Project-level rollup for filtering and the Projects breakdown tab.
#[derive(Debug, Clone)]
pub struct ProjectUsageSummary {
    pub project_key: String,
    pub label: String,
    pub total_cost: f64,
    pub cost_share_pct: f64,
    pub total_tokens: u64,
    pub requests: u64,
    pub sessions: usize,
}

/// Legend entry for the stacked spend bar chart (top models + optional "Other").
#[derive(Debug, Clone)]
pub struct SpendSeriesEntry {
    pub label: String,
    pub total_cost: f64,
    pub total_tokens: u64,
    pub share_pct: f64,
    pub color_slot: usize,
}

/// Aggregated report ready for direct rendering by `UsageInsightsView`.
#[derive(Debug, Clone)]
pub struct OmpUsageReport {
    pub range: OmpUsageRange,
    pub project_filter: Option<String>,
    pub days: Vec<DailyUsageBucket>,
    pub totals: UsageTotals,
    pub models: Vec<ModelUsageSummary>,
    pub projects: Vec<ProjectUsageSummary>,
    pub spend_series: Vec<SpendSeriesEntry>,
    /// True when the spend bar chart uses USD spend; false if all costs are zero and it falls back to token share.
    pub spend_uses_cost: bool,
    pub token_headline: String,
    pub token_subtitle: String,
    pub spend_headline: String,
    pub spend_subtitle: String,
    pub max_daily_tokens: u64,
    pub max_daily_cost: f64,
}

/// Resolves the canonical OMP agent directory (`$PI_CODING_AGENT_DIR` or `~/.omp/agent`).
pub fn resolve_omp_agent_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("PI_CODING_AGENT_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".omp")
        .join("agent")
}

/// Resolves the OMP sessions directory (`<omp_agent_dir>/sessions`).
pub fn resolve_omp_sessions_dir() -> PathBuf {
    resolve_omp_agent_dir().join("sessions")
}

/// Scans all OMP session `.jsonl` files under the default sessions directory.
pub fn load_omp_usage_dataset() -> OmpUsageDataset {
    let offset_secs = local_utc_offset_seconds();
    let today_day_epoch = current_local_day_epoch(offset_secs);
    let mut ds = load_omp_usage_dataset_with_clock(
        &resolve_omp_sessions_dir(),
        offset_secs,
        today_day_epoch,
    );
    let emu_events = load_emu_usage_events(offset_secs);
    if !emu_events.is_empty() {
        ds.sessions_dir_exists = true;
        let mut proj_map: HashMap<String, String> = ds.projects.iter().cloned().collect();
        for ev in emu_events {
            proj_map
                .entry(ev.project_key.clone())
                .or_insert_with(|| ev.project_label.clone());
            ds.events.push(ev);
        }
        let mut projects: Vec<(String, String)> = proj_map.into_iter().collect();
        projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        ds.projects = projects;
    }
    ds
}

/// Queries TermEmu's first-party `emu usage --json` (if installed) and converts SQLite
/// usage records into `OmpUsageEvent`s so Usage Insights merges Emu + OMP history natively.
fn load_emu_usage_events(utc_offset_secs: i64) -> Vec<OmpUsageEvent> {
    let Some(emu_bin) = crate::agent::resolve_agent_binary(crate::agent::AgentKind::Emu, None) else {
        return Vec::new();
    };
    let Ok(output) = std::process::Command::new(&emu_bin)
        .args(["usage", "--json"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return Vec::new();
    };
    let Some(records) = val.get("records").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(records.len());
    for rec in records {
        let ts_ms = rec.get("created_at_ms").and_then(|v| v.as_i64()).unwrap_or(0);
        let unix_secs = ts_ms / 1000;
        let day_epoch = (unix_secs + utc_offset_secs).div_euclid(86_400);
        let session_id = rec
            .get("session_id")
            .and_then(|v| v.as_str())
            .unwrap_or("emu")
            .to_string();
        let cwd = rec
            .get("cwd")
            .and_then(|v| v.as_str())
            .unwrap_or("emu")
            .to_string();
        let label = std::path::Path::new(&cwd)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("emu")
            .to_string();
        let provider = rec
            .get("provider")
            .and_then(|v| v.as_str())
            .unwrap_or("emu")
            .to_string();
        let model = rec
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let input_tokens = rec.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
        let output_tokens = rec.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
        let cache_read_tokens = rec
            .get("cache_read_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cache_write_tokens = rec
            .get("cache_write_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let reasoning_tokens = rec
            .get("reasoning_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let total_tokens = input_tokens + output_tokens + cache_read_tokens + cache_write_tokens;
        let cost_total = rec.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        out.push(OmpUsageEvent {
            day_epoch,
            session_id,
            project_key: cwd,
            project_label: label,
            model,
            provider,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
            total_tokens,
            cost_total,
        });
    }
    out
}

/// Scans all OMP session `.jsonl` files under `sessions_dir`.
pub fn load_omp_usage_dataset_from_dir(sessions_dir: &Path) -> OmpUsageDataset {
    let offset_secs = local_utc_offset_seconds();
    let today_day_epoch = current_local_day_epoch(offset_secs);
    load_omp_usage_dataset_with_clock(sessions_dir, offset_secs, today_day_epoch)
}

pub fn load_omp_usage_dataset_with_clock(
    sessions_dir: &Path,
    utc_offset_secs: i64,
    today_day_epoch: i64,
) -> OmpUsageDataset {
    let started = Instant::now();
    if !sessions_dir.is_dir() {
        return OmpUsageDataset {
            sessions_dir: sessions_dir.to_path_buf(),
            sessions_dir_exists: false,
            scanned_files: 0,
            scan_ms: started.elapsed().as_millis() as u64,
            today_day_epoch,
            events: Vec::new(),
            projects: Vec::new(),
        };
    }

    let mut jsonl_files = Vec::new();
    collect_jsonl_files(sessions_dir, &mut jsonl_files);

    let mut events = Vec::new();
    let mut project_labels: HashMap<String, String> = HashMap::new();

    for path in &jsonl_files {
        parse_session_jsonl_file(path, sessions_dir, utc_offset_secs, &mut events);
    }

    for ev in &events {
        project_labels
            .entry(ev.project_key.clone())
            .or_insert_with(|| ev.project_label.clone());
    }

    let mut projects: Vec<(String, String)> = project_labels.into_iter().collect();
    projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));

    OmpUsageDataset {
        sessions_dir: sessions_dir.to_path_buf(),
        sessions_dir_exists: true,
        scanned_files: jsonl_files.len(),
        scan_ms: started.elapsed().as_millis() as u64,
        today_day_epoch,
        events,
        projects,
    }
}

fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_jsonl_files(&path, out);
        } else if meta.is_file() {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".jsonl") && name != "changes.jsonl" {
                out.push(path);
            }
        }
    }
}

fn parse_session_jsonl_file(
    path: &Path,
    sessions_root: &Path,
    utc_offset_secs: i64,
    out: &mut Vec<OmpUsageEvent>,
) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);

    let fallback_session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();
    let (fallback_proj_key, fallback_proj_label) = derive_project_from_path(path, sessions_root);

    let mut session_id = fallback_session_id;
    let mut project_key = fallback_proj_key;
    let mut project_label = fallback_proj_label;
    let mut saw_session_header = false;
    let mut line = String::new();
    let mut line_ix = 0usize;

    loop {
        line.clear();
        let bytes = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(_) => break,
        };
        if bytes == 0 {
            break;
        }
        line_ix += 1;

        if !saw_session_header && line_ix <= 6 && line.contains("\"session\"") {
            if let Ok(val) = serde_json::from_str::<Value>(&line)
                && val.get("type").and_then(Value::as_str) == Some("session")
            {
                saw_session_header = true;
                if let Some(id) = val.get("id").and_then(Value::as_str)
                    && !id.trim().is_empty()
                {
                    session_id = id.trim().to_string();
                }
                if let Some(cwd) = val.get("cwd").and_then(Value::as_str)
                    && !cwd.trim().is_empty()
                {
                    let (k, l) = normalize_project_cwd(cwd);
                    project_key = k;
                    project_label = l;
                }
            }
            continue;
        }

        // Fast substring guard skips 98%+ of tool results, diffs, and text lines.
        if !line.contains("\"usage\"") {
            continue;
        }

        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };

        let Some(ev) = extract_usage_event(
            &val,
            &session_id,
            &project_key,
            &project_label,
            utc_offset_secs,
        ) else {
            continue;
        };
        out.push(ev);
    }
}

fn extract_usage_event(
    val: &Value,
    session_id: &str,
    project_key: &str,
    project_label: &str,
    utc_offset_secs: i64,
) -> Option<OmpUsageEvent> {
    let entry_type = val.get("type").and_then(Value::as_str).unwrap_or("");

    let (usage_obj, model_val, provider_val, ts_val) = if entry_type == "message" {
        let msg = val.get("message")?;
        let usage = msg.get("usage").filter(|u| u.is_object())?;
        let model = msg
            .get("model")
            .and_then(Value::as_str)
            .or_else(|| val.get("model").and_then(Value::as_str));
        let provider = msg
            .get("provider")
            .and_then(Value::as_str)
            .or_else(|| val.get("provider").and_then(Value::as_str));
        let ts = val.get("timestamp").or_else(|| msg.get("timestamp"));
        (usage, model, provider, ts)
    } else if entry_type == "model_usage" {
        let usage = val.get("usage").filter(|u| u.is_object())?;
        let model = val.get("model").and_then(Value::as_str);
        let provider = val.get("provider").and_then(Value::as_str);
        let ts = val.get("timestamp");
        (usage, model, provider, ts)
    } else {
        // Fallback for any future usage record carrying a top-level `usage` object.
        let usage = val.get("usage").filter(|u| u.is_object())?;
        let model = val.get("model").and_then(Value::as_str);
        let provider = val.get("provider").and_then(Value::as_str);
        let ts = val.get("timestamp");
        (usage, model, provider, ts)
    };

    let day_epoch = parse_timestamp_to_local_day(ts_val?, utc_offset_secs)?;

    let input_tokens = json_u64(usage_obj, &["input", "inputTokens", "input_tokens"]);
    let output_tokens = json_u64(usage_obj, &["output", "outputTokens", "output_tokens"]);
    let cache_read_tokens = json_u64(usage_obj, &["cacheRead", "cache_read", "cacheReadTokens"]);
    let cache_write_tokens =
        json_u64(usage_obj, &["cacheWrite", "cache_write", "cacheWriteTokens"]);
    let reasoning_tokens = json_u64(
        usage_obj,
        &["reasoningTokens", "reasoning_tokens", "reasoning"],
    );

    let sum_parts = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens);
    let reported_total = json_u64(usage_obj, &["totalTokens", "total_tokens", "total"]);
    let total_tokens = reported_total.max(sum_parts);

    let cost_total = extract_cost_total(usage_obj);

    if total_tokens == 0 && cost_total <= 0.0 {
        return None;
    }

    let model = model_val
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let provider = provider_val
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();

    Some(OmpUsageEvent {
        day_epoch,
        session_id: session_id.to_string(),
        project_key: project_key.to_string(),
        project_label: project_label.to_string(),
        model,
        provider,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        total_tokens,
        cost_total,
    })
}

fn json_u64(obj: &Value, keys: &[&str]) -> u64 {
    for &k in keys {
        if let Some(v) = obj.get(k) {
            if let Some(n) = v.as_u64() {
                return n;
            }
            if let Some(f) = v.as_f64()
                && f.is_finite()
                && f > 0.0
            {
                return f.round() as u64;
            }
        }
    }
    0
}

fn extract_cost_total(usage_obj: &Value) -> f64 {
    let Some(cost) = usage_obj.get("cost") else {
        return 0.0;
    };
    if let Some(f) = cost.as_f64()
        && f.is_finite()
        && f > 0.0
    {
        return f;
    }
    if let Some(map) = cost.as_object() {
        if let Some(t) = map.get("total").and_then(Value::as_f64)
            && t.is_finite()
            && t >= 0.0
        {
            return t;
        }
        let sum = ["input", "output", "cacheRead", "cacheWrite"]
            .iter()
            .filter_map(|k| map.get(*k).and_then(Value::as_f64))
            .filter(|v| v.is_finite() && *v > 0.0)
            .sum::<f64>();
        return sum;
    }
    0.0
}

fn derive_project_from_path(path: &Path, sessions_root: &Path) -> (String, String) {
    let rel = path.strip_prefix(sessions_root).unwrap_or(path);
    let bucket = rel
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("unknown");
    let cleaned = bucket.trim_matches('-');
    if cleaned.is_empty() {
        return ("home".to_string(), "~".to_string());
    }
    let label = cleaned
        .rsplit('-')
        .find(|seg| !seg.is_empty())
        .unwrap_or(cleaned)
        .to_string();
    (bucket.to_string(), label)
}

fn normalize_project_cwd(cwd: &str) -> (String, String) {
    let trimmed = cwd.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return ("/".to_string(), "/".to_string());
    }
    let label = Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string();
    (trimmed.to_string(), label)
}

/// Builds an `OmpUsageReport` from a loaded dataset for the given range and optional project filter.
pub fn build_usage_report(
    dataset: &OmpUsageDataset,
    range: OmpUsageRange,
    project_filter: Option<&str>,
) -> OmpUsageReport {
    let filtered_by_project: Vec<&OmpUsageEvent> = dataset
        .events
        .iter()
        .filter(|ev| project_filter.is_none_or(|p| ev.project_key == p))
        .collect();

    // Determine inclusive calendar day span [start_day, end_day].
    let latest_event_day = filtered_by_project.iter().map(|e| e.day_epoch).max();
    let earliest_event_day = filtered_by_project.iter().map(|e| e.day_epoch).min();

    let end_day = latest_event_day
        .map(|d| d.max(dataset.today_day_epoch))
        .unwrap_or(dataset.today_day_epoch);

    let start_day = match range.days_window() {
        Some(window_days) => end_day - (window_days - 1),
        None => earliest_event_day
            .map(|first| first.min(end_day - 6))
            .unwrap_or(end_day - 29),
    };

    let mut in_window: Vec<&OmpUsageEvent> = Vec::new();
    for ev in filtered_by_project {
        if ev.day_epoch >= start_day && ev.day_epoch <= end_day {
            in_window.push(ev);
        }
    }

    // Also compute project rollups across the same time window (ignoring `project_filter` so the
    // project table/picker stays helpful even while inspecting a single project).
    let mut proj_map: HashMap<&str, (&str, f64, u64, u64, HashSet<&str>)> = HashMap::new();
    let mut all_proj_cost = 0.0_f64;
    for ev in &dataset.events {
        if ev.day_epoch < start_day || ev.day_epoch > end_day {
            continue;
        }
        all_proj_cost += ev.cost_total;
        let entry = proj_map
            .entry(ev.project_key.as_str())
            .or_insert_with(|| (ev.project_label.as_str(), 0.0, 0, 0, HashSet::new()));
        entry.1 += ev.cost_total;
        entry.2 = entry.2.saturating_add(ev.total_tokens);
        entry.3 = entry.3.saturating_add(1);
        entry.4.insert(ev.session_id.as_str());
    }
    let mut projects: Vec<ProjectUsageSummary> = proj_map
        .into_iter()
        .map(|(k, (label, cost, tokens, requests, sessions))| ProjectUsageSummary {
            project_key: k.to_string(),
            label: label.to_string(),
            total_cost: cost,
            cost_share_pct: if all_proj_cost > 0.0 {
                (cost / all_proj_cost) * 100.0
            } else {
                0.0
            },
            total_tokens: tokens,
            requests,
            sessions: sessions.len(),
        })
        .collect();
    projects.sort_by(|a, b| {
        b.total_cost
            .total_cmp(&a.total_cost)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| a.label.cmp(&b.label))
    });

    // Aggregate totals & models in-window.
    let mut totals = UsageTotals::default();
    let mut sessions_seen: HashSet<&str> = HashSet::new();
    let mut active_day_set: HashSet<i64> = HashSet::new();

    #[derive(Default)]
    struct ModelAcc {
        provider: String,
        cost: f64,
        total_tokens: u64,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        requests: u64,
    }
    let mut model_map: HashMap<&str, ModelAcc> = HashMap::new();

    for ev in &in_window {
        totals.cache_read_tokens = totals.cache_read_tokens.saturating_add(ev.cache_read_tokens);
        totals.input_tokens = totals.input_tokens.saturating_add(ev.input_tokens);
        totals.cache_write_tokens = totals
            .cache_write_tokens
            .saturating_add(ev.cache_write_tokens);
        totals.output_tokens = totals.output_tokens.saturating_add(ev.output_tokens);
        totals.reasoning_tokens = totals.reasoning_tokens.saturating_add(ev.reasoning_tokens);
        totals.total_tokens = totals.total_tokens.saturating_add(ev.total_tokens);
        totals.total_cost += ev.cost_total;
        totals.requests = totals.requests.saturating_add(1);
        sessions_seen.insert(ev.session_id.as_str());
        active_day_set.insert(ev.day_epoch);

        let m = model_map.entry(ev.model.as_str()).or_default();
        if m.provider.is_empty() || m.provider == "unknown" {
            m.provider = ev.provider.clone();
        }
        m.cost += ev.cost_total;
        m.total_tokens = m.total_tokens.saturating_add(ev.total_tokens);
        m.input_tokens = m.input_tokens.saturating_add(ev.input_tokens);
        m.output_tokens = m.output_tokens.saturating_add(ev.output_tokens);
        m.cache_read_tokens = m.cache_read_tokens.saturating_add(ev.cache_read_tokens);
        m.cache_write_tokens = m.cache_write_tokens.saturating_add(ev.cache_write_tokens);
        m.requests = m.requests.saturating_add(1);
    }

    totals.session_count = sessions_seen.len();
    totals.active_days = active_day_set.len();
    let cache_denom = totals
        .cache_read_tokens
        .saturating_add(totals.input_tokens)
        .saturating_add(totals.cache_write_tokens);
    totals.cache_hit_pct = if cache_denom > 0 {
        (totals.cache_read_tokens as f64 / cache_denom as f64) * 100.0
    } else {
        0.0
    };

    let spend_uses_cost = totals.total_cost > 0.0001;

    let mut models: Vec<ModelUsageSummary> = model_map
        .into_iter()
        .map(|(model, acc)| ModelUsageSummary {
            model: model.to_string(),
            provider: acc.provider,
            total_cost: acc.cost,
            cost_share_pct: if totals.total_cost > 0.0 {
                (acc.cost / totals.total_cost) * 100.0
            } else {
                0.0
            },
            token_share_pct: if totals.total_tokens > 0 {
                (acc.total_tokens as f64 / totals.total_tokens as f64) * 100.0
            } else {
                0.0
            },
            total_tokens: acc.total_tokens,
            input_tokens: acc.input_tokens,
            output_tokens: acc.output_tokens,
            cache_read_tokens: acc.cache_read_tokens,
            cache_write_tokens: acc.cache_write_tokens,
            requests: acc.requests,
            color_slot: 0,
        })
        .collect();

    models.sort_by(|a, b| {
        if spend_uses_cost {
            b.total_cost
                .total_cmp(&a.total_cost)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
        } else {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| b.requests.cmp(&a.requests))
        }
        .then_with(|| a.model.cmp(&b.model))
    });
    for (ix, m) in models.iter_mut().enumerate() {
        m.color_slot = ix;
    }

    // Build top-N spend chart series (up to 5 named models + "Other" when there are > 6).
    const MAX_NAMED_SERIES: usize = 5;
    let mut spend_series: Vec<SpendSeriesEntry> = Vec::new();
    let mut model_to_series: HashMap<String, usize> = HashMap::new();
    if models.len() <= MAX_NAMED_SERIES + 1 {
        for (ix, m) in models.iter().enumerate() {
            model_to_series.insert(m.model.clone(), ix);
            spend_series.push(SpendSeriesEntry {
                label: m.model.clone(),
                total_cost: m.total_cost,
                total_tokens: m.total_tokens,
                share_pct: if spend_uses_cost {
                    m.cost_share_pct
                } else {
                    m.token_share_pct
                },
                color_slot: ix,
            });
        }
    } else {
        for (ix, m) in models.iter().take(MAX_NAMED_SERIES).enumerate() {
            model_to_series.insert(m.model.clone(), ix);
            spend_series.push(SpendSeriesEntry {
                label: m.model.clone(),
                total_cost: m.total_cost,
                total_tokens: m.total_tokens,
                share_pct: if spend_uses_cost {
                    m.cost_share_pct
                } else {
                    m.token_share_pct
                },
                color_slot: ix,
            });
        }
        let other_ix = MAX_NAMED_SERIES;
        let mut other_cost = 0.0;
        let mut other_tokens = 0u64;
        for m in models.iter().skip(MAX_NAMED_SERIES) {
            model_to_series.insert(m.model.clone(), other_ix);
            other_cost += m.total_cost;
            other_tokens = other_tokens.saturating_add(m.total_tokens);
        }
        let other_share = if spend_uses_cost && totals.total_cost > 0.0 {
            (other_cost / totals.total_cost) * 100.0
        } else if totals.total_tokens > 0 {
            (other_tokens as f64 / totals.total_tokens as f64) * 100.0
        } else {
            0.0
        };
        spend_series.push(SpendSeriesEntry {
            label: "Other".to_string(),
            total_cost: other_cost,
            total_tokens: other_tokens,
            share_pct: other_share,
            color_slot: other_ix,
        });
    }

    let series_len = spend_series.len();

    // Populate contiguous calendar day map.
    let mut day_map: BTreeMap<i64, DailyUsageBucket> = BTreeMap::new();
    let total_days = (end_day - start_day + 1).clamp(1, 730);
    let clamped_start = end_day - (total_days - 1);
    for day in clamped_start..=end_day {
        let (y, m, d) = civil_from_days(day);
        let wd = weekday_short(day);
        let mon = month_short(m);
        day_map.insert(
            day,
            DailyUsageBucket {
                day_epoch: day,
                date_iso: format!("{y:04}-{m:02}-{d:02}"),
                short_label: format!("{mon} {d}"),
                tooltip_label: format!("{wd}, {mon} {d}"),
                cache_read_tokens: 0,
                input_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 0,
                total_cost: 0.0,
                requests: 0,
                model_spend: vec![0.0; series_len],
                model_tokens: vec![0; series_len],
            },
        );
    }

    for ev in &in_window {
        let Some(bucket) = day_map.get_mut(&ev.day_epoch) else {
            continue;
        };
        bucket.cache_read_tokens = bucket.cache_read_tokens.saturating_add(ev.cache_read_tokens);
        bucket.input_tokens = bucket.input_tokens.saturating_add(ev.input_tokens);
        bucket.cache_write_tokens = bucket
            .cache_write_tokens
            .saturating_add(ev.cache_write_tokens);
        bucket.output_tokens = bucket.output_tokens.saturating_add(ev.output_tokens);
        bucket.reasoning_tokens = bucket.reasoning_tokens.saturating_add(ev.reasoning_tokens);
        bucket.total_tokens = bucket.total_tokens.saturating_add(ev.total_tokens);
        bucket.total_cost += ev.cost_total;
        bucket.requests = bucket.requests.saturating_add(1);

        if let Some(&s_ix) = model_to_series.get(&ev.model) {
            bucket.model_spend[s_ix] += ev.cost_total;
            bucket.model_tokens[s_ix] = bucket.model_tokens[s_ix].saturating_add(ev.total_tokens);
        }
    }

    let days: Vec<DailyUsageBucket> = day_map.into_values().collect();
    let max_daily_tokens = days.iter().map(|d| d.total_tokens).max().unwrap_or(0);
    let max_daily_cost = days
        .iter()
        .map(|d| d.total_cost)
        .fold(0.0_f64, f64::max);

    let (token_headline, token_subtitle) = build_token_headline(&totals);
    let (spend_headline, spend_subtitle) = build_spend_headline(&models, spend_uses_cost);

    OmpUsageReport {
        range,
        project_filter: project_filter.map(str::to_string),
        days,
        totals,
        models,
        projects,
        spend_series,
        spend_uses_cost,
        token_headline,
        token_subtitle,
        spend_headline,
        spend_subtitle,
        max_daily_tokens,
        max_daily_cost,
    }
}

fn build_token_headline(totals: &UsageTotals) -> (String, String) {
    let subtitle = "Tokens per day by kind".to_string();
    let sum_kinds = totals
        .cache_read_tokens
        .saturating_add(totals.input_tokens)
        .saturating_add(totals.cache_write_tokens)
        .saturating_add(totals.output_tokens);
    if sum_kinds == 0 {
        return ("No token usage in this window".to_string(), subtitle);
    }
    let pairs = [
        (TokenKind::CacheRead, totals.cache_read_tokens),
        (TokenKind::Input, totals.input_tokens),
        (TokenKind::CacheWrite, totals.cache_write_tokens),
        (TokenKind::Output, totals.output_tokens),
    ];
    let (top_kind, top_val) = pairs
        .into_iter()
        .max_by_key(|(_, v)| *v)
        .unwrap_or((TokenKind::CacheRead, 0));
    let pct = ((top_val as f64 / sum_kinds as f64) * 100.0).round() as u64;
    (
        format!("{pct}% of tokens were {}", top_kind.headline_plural()),
        subtitle,
    )
}

fn build_spend_headline(
    models: &[ModelUsageSummary],
    spend_uses_cost: bool,
) -> (String, String) {
    let subtitle = if spend_uses_cost {
        "Share of spend per day, by model".to_string()
    } else {
        "Share of tokens per day, by model".to_string()
    };
    let Some(top) = models.first() else {
        return ("No model spend in this window".to_string(), subtitle);
    };
    let pct = if spend_uses_cost {
        top.cost_share_pct.round() as u64
    } else {
        top.token_share_pct.round() as u64
    };
    let metric = if spend_uses_cost { "spend" } else { "tokens" };
    (
        format!("{} handled {pct}% of your {metric}", top.model),
        subtitle,
    )
}

// ── Formatting & Axis Scale Helpers ──────────────────────────────────────────

/// Formats large token counts compactly (`"614M"`, `"57.1K"`, `"1.82M"`, `"2B"`, `"840"`).
pub fn format_compact_tokens(n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }
    let f = n as f64;
    if f >= 1_000_000_000.0 {
        format_scaled(f / 1_000_000_000.0, "B")
    } else if f >= 1_000_000.0 {
        format_scaled(f / 1_000_000.0, "M")
    } else if f >= 1_000.0 {
        format_scaled(f / 1_000.0, "K")
    } else {
        n.to_string()
    }
}

fn format_scaled(v: f64, suffix: &str) -> String {
    if v >= 100.0 {
        format!("{:.0}{suffix}", v)
    } else if v >= 10.0 {
        let s = format!("{:.1}", v);
        format!("{}{suffix}", s.trim_end_matches('0').trim_end_matches('.'))
    } else {
        let s = format!("{:.2}", v);
        format!("{}{suffix}", s.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// Formats USD currency concisely (`"$356.33"`, `"$0.04"`, `"$1.42K"`).
pub fn format_usd(amount: f64) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        return "$0.00".to_string();
    }
    if amount >= 10_000.0 {
        format!("${:.1}K", amount / 1_000.0)
    } else if amount >= 0.01 {
        format!("${amount:.2}")
    } else if amount >= 0.0001 {
        format!("${amount:.4}")
    } else {
        "<$0.01".to_string()
    }
}

/// Computes a clean rounded chart ceiling and 2 intermediate ticks (`[0, mid, top]`)
/// so the Y-axis displays crisp values like `0`, `100M`, `200M` or `0`, `1B`, `2B`.
pub fn nice_token_axis_ceiling(max_val: u64) -> u64 {
    if max_val == 0 {
        return 1_000;
    }
    let f = max_val as f64;
    let exp = f.log10().floor();
    let mag = 10_f64.powf(exp);
    let norm = f / mag;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 1.2 {
        1.2
    } else if norm <= 1.5 {
        1.5
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 3.0 {
        3.0
    } else if norm <= 4.0 {
        4.0
    } else if norm <= 5.0 {
        5.0
    } else if norm <= 6.0 {
        6.0
    } else if norm <= 8.0 {
        8.0
    } else {
        10.0
    };
    (nice * mag).round().max(2.0) as u64
}

pub fn nice_cost_axis_ceiling(max_val: f64) -> f64 {
    if !max_val.is_finite() || max_val <= 0.0 {
        return 1.0;
    }
    let exp = max_val.log10().floor();
    let mag = 10_f64.powf(exp);
    let norm = max_val / mag;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 4.0 {
        4.0
    } else if norm <= 5.0 {
        5.0
    } else if norm <= 8.0 {
        8.0
    } else {
        10.0
    };
    nice * mag
}

// ── Date / Calendar Math (Zero external dependencies) ────────────────────────

/// Parses an ISO-8601 timestamp string or Unix epoch number (ms or secs) to a local day epoch.
pub fn parse_timestamp_to_local_day(ts: &Value, utc_offset_secs: i64) -> Option<i64> {
    if let Some(n) = ts.as_i64() {
        let secs = if n.abs() > 100_000_000_000 {
            n / 1000
        } else {
            n
        };
        return Some((secs + utc_offset_secs).div_euclid(86_400));
    }
    let s = ts.as_str()?.trim();
    let unix_secs = parse_iso8601_unix_secs(s)?;
    Some((unix_secs + utc_offset_secs).div_euclid(86_400))
}

/// Parses ISO-8601 strings such as `"2026-12-27T03:31:11.798Z"` or `"2026-12-26T22:31:11-05:00"`.
pub fn parse_iso8601_unix_secs(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);

    if bytes.len() < 19 || (bytes[10] != b'T' && bytes[10] != b' ') {
        return Some(days * 86_400);
    }
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;

    let mut tz_offset_secs = 0i64;
    let rest = &s[19..];
    if let Some(sign_pos) = rest.find(['+', '-']) {
        let sign = if rest.as_bytes()[sign_pos] == b'+' {
            1i64
        } else {
            -1i64
        };
        let tz = &rest[sign_pos + 1..];
        let (tz_h, tz_m) = if tz.len() >= 5 && tz.as_bytes()[2] == b':' {
            (
                tz[0..2].parse::<i64>().unwrap_or(0),
                tz[3..5].parse::<i64>().unwrap_or(0),
            )
        } else if tz.len() >= 4 {
            (
                tz[0..2].parse::<i64>().unwrap_or(0),
                tz[2..4].parse::<i64>().unwrap_or(0),
            )
        } else {
            (0, 0)
        };
        tz_offset_secs = sign * (tz_h * 3600 + tz_m * 60);
    }

    Some(days * 86_400 + hour * 3600 + min * 60 + sec - tz_offset_secs)
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's days-to-civil algorithm (days since 1970-01-01 -> `(year, month, day)`).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (year as i32, m as u32, d as u32)
}

/// Short English weekday name (`"Thu"` for 1970-01-01).
pub fn weekday_short(day_epoch: i64) -> &'static str {
    const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let idx = (day_epoch + 4).rem_euclid(7) as usize;
    NAMES[idx]
}

pub fn month_short(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    NAMES.get(month.saturating_sub(1) as usize).copied().unwrap_or("Jan")
}

pub fn current_local_day_epoch(utc_offset_secs: i64) -> i64 {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (now_secs + utc_offset_secs).div_euclid(86_400)
}

/// Queries the OS local UTC offset in seconds (e.g. `-18000` for EST) once per load.
pub fn local_utc_offset_seconds() -> i64 {
    let Ok(output) = std::process::Command::new("date").arg("+%z").output() else {
        return 0;
    };
    if !output.status.success() {
        return 0;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim();
    if trimmed.len() < 5 {
        return 0;
    }
    let sign = match trimmed.as_bytes()[0] {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return 0,
    };
    let hours = trimmed[1..3].parse::<i64>().unwrap_or(0);
    let mins = trimmed[3..5].parse::<i64>().unwrap_or(0);
    sign * (hours * 3600 + mins * 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn civil_date_roundtrip_and_weekday() {
        // 1970-01-01 was Thursday (day 0)
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday_short(0), "Thu");

        // 2026-10-02 is Friday
        let oct2 = days_from_civil(2026, 10, 2);
        assert_eq!(civil_from_days(oct2), (2026, 10, 2));
        assert_eq!(weekday_short(oct2), "Fri");

        // Leap year boundary
        let feb29 = days_from_civil(2024, 2, 29);
        assert_eq!(civil_from_days(feb29), (2024, 2, 29));
        assert_eq!(civil_from_days(feb29 + 1), (2024, 3, 1));
    }

    #[test]
    fn iso8601_and_local_offset_roll_day_back() {
        // 2026-12-27T03:30:00Z in EST (-05:00) is 2026-12-26 22:30 local
        let v = Value::String("2026-12-27T03:30:00.123Z".to_string());
        let utc_day = parse_timestamp_to_local_day(&v, 0).unwrap();
        let est_day = parse_timestamp_to_local_day(&v, -5 * 3600).unwrap();
        assert_eq!(civil_from_days(utc_day), (2026, 12, 27));
        assert_eq!(civil_from_days(est_day), (2026, 12, 26));
    }

    #[test]
    fn compact_formatting_matches_volt_style() {
        assert_eq!(format_compact_tokens(0), "0");
        assert_eq!(format_compact_tokens(842), "842");
        assert_eq!(format_compact_tokens(57_100), "57.1K");
        assert_eq!(format_compact_tokens(1_820_000), "1.82M");
        assert_eq!(format_compact_tokens(614_000_000), "614M");
        assert_eq!(format_compact_tokens(2_000_000_000), "2B");
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(356.334), "$356.33");
    }

    #[test]
    fn parses_omp_session_jsonl_and_builds_volt_headlines() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("-Projects-term-emu");
        fs::create_dir_all(&proj_dir).unwrap();
        let session_path = proj_dir.join("2026-10-02T12-00-00Z_abc.jsonl");
        let mut f = File::create(&session_path).unwrap();
        writeln!(
            f,
            r#"{{"type":"session","version":3,"id":"sess-1","timestamp":"2026-10-02T12:00:00.000Z","cwd":"/Users/test/Projects/term-emu"}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"type":"message","timestamp":"2026-10-02T12:01:00.000Z","message":{{"role":"assistant","model":"claude-opus-5-5","provider":"anthropic","usage":{{"input":57100,"output":1820000,"cacheRead":614000000,"cacheWrite":6490000,"totalTokens":622367100,"cost":{{"total":90.0}}}}}}}}"#
        )
        .unwrap();
        writeln!(
            f,
            r#"{{"type":"model_usage","timestamp":"2026-10-01T12:01:00.000Z","model":"gpt-6-astra","provider":"openai-codex","usage":{{"input":100000,"output":20000,"cacheRead":400000,"cacheWrite":0,"totalTokens":520000,"cost":{{"total":10.0}}}}}}"#
        )
        .unwrap();

        let oct2 = days_from_civil(2026, 10, 2);
        let dataset = load_omp_usage_dataset_with_clock(dir.path(), 0, oct2);
        assert_eq!(dataset.scanned_files, 1);
        assert_eq!(dataset.events.len(), 2);

        let report = build_usage_report(&dataset, OmpUsageRange::Last7Days, None);
        assert_eq!(report.days.len(), 7);
        assert_eq!(report.totals.requests, 2);
        assert_eq!(report.totals.session_count, 1);
        assert_eq!(report.totals.active_days, 2);
        assert!((report.totals.total_cost - 100.0).abs() < 1e-6);
        assert_eq!(report.token_headline, "99% of tokens were cache reads");
        assert_eq!(
            report.spend_headline,
            "claude-opus-5-5 handled 90% of your spend"
        );
        assert_eq!(report.projects.len(), 1);
        assert_eq!(report.projects[0].label, "term-emu");
    }

    #[test]
    fn zero_cost_dataset_falls_back_to_token_share_headline() {
        let oct2 = days_from_civil(2026, 10, 2);
        let dataset = OmpUsageDataset {
            sessions_dir: PathBuf::from("/tmp/sessions"),
            sessions_dir_exists: true,
            scanned_files: 1,
            scan_ms: 1,
            today_day_epoch: oct2,
            events: vec![OmpUsageEvent {
                day_epoch: oct2,
                session_id: "s1".into(),
                project_key: "/repo".into(),
                project_label: "repo".into(),
                model: "local-llama".into(),
                provider: "splash".into(),
                input_tokens: 5000,
                output_tokens: 1000,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                total_tokens: 6000,
                cost_total: 0.0,
            }],
            projects: vec![("/repo".into(), "repo".into())],
        };
        let report = build_usage_report(&dataset, OmpUsageRange::Last7Days, None);
        assert!(!report.spend_uses_cost);
        assert_eq!(report.spend_headline, "local-llama handled 100% of your tokens");
        assert_eq!(report.token_headline, "83% of tokens were fresh input");
    }

    #[test]
    fn project_filter_and_other_series_rollup_work() {
        let day0 = days_from_civil(2026, 12, 20);
        let day5 = days_from_civil(2026, 12, 25);
        let mut events = Vec::new();
        for i in 0..7 {
            events.push(OmpUsageEvent {
                day_epoch: if i % 2 == 0 { day0 } else { day5 },
                session_id: format!("s-{i}"),
                project_key: if i < 6 { "/proj/a".into() } else { "/proj/b".into() },
                project_label: if i < 6 { "a".into() } else { "b".into() },
                model: format!("model-{i}"),
                provider: "prov".into(),
                input_tokens: 1_000,
                output_tokens: 500,
                cache_read_tokens: 10_000,
                cache_write_tokens: 200,
                reasoning_tokens: 0,
                total_tokens: 11_700,
                cost_total: (10 - i) as f64,
            });
        }
        let dataset = OmpUsageDataset {
            sessions_dir: PathBuf::from("/tmp/sessions"),
            sessions_dir_exists: true,
            scanned_files: 7,
            scan_ms: 2,
            today_day_epoch: day5,
            events,
            projects: vec![
                ("/proj/a".into(), "a".into()),
                ("/proj/b".into(), "b".into()),
            ],
        };

        // 7 models collapse into 5 named + "Other"
        let full = build_usage_report(&dataset, OmpUsageRange::AllTime, None);
        assert_eq!(full.spend_series.len(), 6);
        assert_eq!(full.spend_series[5].label, "Other");
        // AllTime spans at least 7 contiguous days ending at day5
        assert_eq!(full.days.len(), 7);

        // Filtering to /proj/b keeps only model-6 while projects list still shows both projects
        let filtered = build_usage_report(&dataset, OmpUsageRange::AllTime, Some("/proj/b"));
        assert_eq!(filtered.models.len(), 1);
        assert_eq!(filtered.models[0].model, "model-6");
        assert_eq!(filtered.projects.len(), 2);
    }
}
