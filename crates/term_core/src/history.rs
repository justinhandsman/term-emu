use crate::activity::now_unix_ms;
use crate::agent::{AgentBackend, PlanStep, ToolCallStatus, TranscriptItem};
use anyhow::{Context, Result, anyhow, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
pub use uuid::Uuid;

static HISTORY_IO_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

const MAX_HISTORY_FILE_BYTES: u64 = 32 * 1024 * 1024;
const DAY_MS: u64 = 86_400_000;
const AUTO_TITLE_MAX_CHARS: usize = 52;

/// Chronological and priority grouping for persisted Coding Agent sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionBucket {
    Pinned,
    Today,
    Yesterday,
    Older,
}

impl SessionBucket {
    pub const ALL: &'static [Self] = &[Self::Pinned, Self::Today, Self::Yesterday, Self::Older];

    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Older => "Older",
        }
    }
}

/// Persistent snapshot of a Coding Agent session transcript stored on disk as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionHistoryEntry {
    pub id: String,
    pub title: String,
    pub backend: AgentBackend,
    /// Provider and model ID, absent in older snapshots.
    #[serde(default)]
    pub model: Option<(String, String)>,
    pub cwd: PathBuf,
    #[serde(default)]
    pub turn_count: u32,
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub updated_ms: u64,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub items: Vec<TranscriptItem>,
    #[serde(default)]
    pub plan_steps: Vec<PlanStep>,
}

impl SessionHistoryEntry {
    /// Freeze unfinished calls on a history snapshot, not the live transcript. A restored
    /// snapshot has no running process to finish them. Keep any output received so far.
    pub fn mark_interrupted_tools(&mut self) {
        for item in &mut self.items {
            if let TranscriptItem::ToolCall {
                status,
                output,
                started_ms,
                duration_ms,
                ..
            } = item
                && *status == ToolCallStatus::Running
            {
                *status = ToolCallStatus::Failed;
                duration_ms.get_or_insert(self.updated_ms.saturating_sub(*started_ms));
                let text = output.get_or_insert_with(String::new);
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str("[Interrupted before completion]");
            }
        }
    }
}

// Claim `items` before flattening so serde skips the entire payload instead of buffering
// it as flattened fields or constructing and then dropping a Vec<TranscriptItem>.
#[derive(Deserialize)]
struct HistorySummary {
    #[serde(default, rename = "items")]
    _items: serde::de::IgnoredAny,
    #[serde(flatten)]
    entry: SessionHistoryEntry,
}

/// Default directory where Coding Agent session history files are persisted:
/// `~/.config/term-emu/history/`.
pub fn history_dir() -> PathBuf {
    dirs::home_dir()
        .map(|home| home.join(".config").join("term-emu").join("history"))
        .or_else(|| dirs::config_dir().map(|d| d.join("term-emu").join("history")))
        .unwrap_or_else(|| PathBuf::from(".term-emu/history"))
}

fn sanitize_session_id(id: &str) -> Result<String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("session id cannot be empty"));
    }
    let sanitized: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.trim_matches('_').is_empty() {
        return Err(anyhow!("session id '{}' contains no valid characters", id));
    }
    Ok(sanitized)
}

fn session_file_path(dir: &Path, id: &str) -> Result<PathBuf> {
    let safe = sanitize_session_id(id)?;
    Ok(dir.join(format!("{safe}.json")))
}

fn read_history_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let meta = fs::metadata(path)?;
    ensure!(
        meta.is_file() && (1..=MAX_HISTORY_FILE_BYTES).contains(&meta.len()),
        "invalid history file size at {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)?
        .take(MAX_HISTORY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_HISTORY_FILE_BYTES,
        "history file too large"
    );
    serde_json::from_slice(&bytes)
        .with_context(|| format!("failed to parse session history {}", path.display()))
}

fn read_summary(path: &Path) -> Result<SessionHistoryEntry> {
    Ok(read_history_file::<HistorySummary>(path)?.entry)
}

fn read_snapshot(path: &Path) -> Result<SessionHistoryEntry> {
    let mut entry: SessionHistoryEntry = read_history_file(path)?;
    // Older versions could write a running call without a terminal status.
    entry.mark_interrupted_tools();
    Ok(entry)
}

/// Saves a full snapshot atomically. Older snapshots leave the existing file untouched.
pub fn save_session_history(dir: &Path, entry: &SessionHistoryEntry) -> Result<PathBuf> {
    store_snapshot(dir, Cow::Borrowed(entry), false)
}

/// Like [`save_session_history`], but retains `pinned` and `archived` from disk so an
/// asynchronous transcript update cannot undo a newer user action.
pub fn upsert_session_history(dir: &Path, entry: SessionHistoryEntry) -> Result<PathBuf> {
    store_snapshot(dir, Cow::Owned(entry), true)
}

fn store_snapshot(
    dir: &Path,
    mut entry: Cow<'_, SessionHistoryEntry>,
    preserve_flags: bool,
) -> Result<PathBuf> {
    let _guard = HISTORY_IO_LOCK.lock();
    let path = if let Some(path) = locate_session_file(dir, &entry.id) {
        let existing = read_summary(&path)?;
        ensure!(existing.id == entry.id, "session filename collision");
        if (existing.updated_ms, existing.turn_count) > (entry.updated_ms, entry.turn_count) {
            return Ok(path);
        }
        if preserve_flags {
            entry.to_mut().pinned = existing.pinned;
            entry.to_mut().archived = existing.archived;
        }
        path
    } else {
        session_file_path(dir, &entry.id)?
    };
    if entry.items.iter().any(|item| {
        matches!(
            item,
            TranscriptItem::ToolCall {
                status: ToolCallStatus::Running,
                ..
            }
        )
    }) {
        entry.to_mut().mark_interrupted_tools();
    }
    fs::create_dir_all(dir)
        .with_context(|| format!("failed to create history directory {}", dir.display()))?;
    write_snapshot(path, &entry)
}

fn write_snapshot(path: PathBuf, entry: &SessionHistoryEntry) -> Result<PathBuf> {
    let json = serde_json::to_vec(entry).context("failed to serialize session history entry")?;
    ensure!(
        json.len() as u64 <= MAX_HISTORY_FILE_BYTES,
        "session history exceeds {MAX_HISTORY_FILE_BYTES} bytes"
    );
    let tmp_path = path.with_file_name(format!(".{}.tmp", Uuid::new_v4()));
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write temp history file {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to move session history file into place at {}",
                path.display()
            )
        });
    }
    Ok(path)
}

/// Lists all valid persisted session history entries in `dir`, sorted pinned-first and newest-first.
pub fn list_session_history(dir: &Path) -> Vec<SessionHistoryEntry> {
    list_history(dir, read_snapshot)
}

/// Lists history in the same order as [`list_session_history`] without deserializing
/// transcript items. `items` is empty; call [`load_session_history`] before resuming or saving.
pub fn list_session_history_summaries(dir: &Path) -> Vec<SessionHistoryEntry> {
    list_history(dir, read_summary)
}

fn list_history(
    dir: &Path,
    read: fn(&Path) -> Result<SessionHistoryEntry>,
) -> Vec<SessionHistoryEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(parsed) = read(&path) {
            sessions.push(parsed);
        }
    }
    sessions.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_ms.cmp(&a.updated_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    sessions
}

/// Loads a single persisted session history entry by `id` from `dir`, preferring an O(1)
/// direct filename lookup before falling back to scanning `dir`.
pub fn load_session_history(dir: &Path, id: &str) -> Option<SessionHistoryEntry> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = locate_session_file(dir, trimmed)?;
    read_snapshot(&path).ok()
}

fn locate_session_file(dir: &Path, id: &str) -> Option<PathBuf> {
    if let Ok(direct) = session_file_path(dir, id)
        && direct.is_file()
    {
        return Some(direct);
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(parsed) = read_summary(&path)
            && parsed.id == id
        {
            return Some(path);
        }
    }
    None
}

/// Toggles the `pinned` flag for session `id` in `dir`, returning the updated `pinned` state.
pub fn toggle_pin_session(dir: &Path, id: &str) -> Result<bool> {
    let _guard = HISTORY_IO_LOCK.lock();
    let path = locate_session_file(dir, id)
        .ok_or_else(|| anyhow!("session '{}' not found in {}", id, dir.display()))?;
    let mut entry = read_snapshot(&path)?;
    entry.pinned = !entry.pinned;
    write_snapshot(path, &entry)?;
    Ok(entry.pinned)
}

/// Removes the persisted session history file for `id` from `dir`.
pub fn delete_session_history(dir: &Path, id: &str) -> Result<()> {
    let _guard = HISTORY_IO_LOCK.lock();
    if let Some(path) = locate_session_file(dir, id) {
        fs::remove_file(&path)
            .with_context(|| format!("failed to delete session history {}", path.display()))?;
    }
    Ok(())
}

/// Classifies a session entry into `Pinned`, `Today`, `Yesterday`, or `Older` relative to `now_ms`.
pub fn classify_session_bucket(entry: &SessionHistoryEntry, now_ms: u64) -> SessionBucket {
    if entry.pinned {
        return SessionBucket::Pinned;
    }
    let age_ms = now_ms.saturating_sub(entry.updated_ms);
    if age_ms < DAY_MS {
        SessionBucket::Today
    } else if age_ms < 2 * DAY_MS {
        SessionBucket::Yesterday
    } else {
        SessionBucket::Older
    }
}

/// Derives a concise session title from the first non-empty `TranscriptItem::UserPrompt`,
/// collapsing whitespace and truncating to at most 52 characters.
pub fn auto_title_from_items(items: &[TranscriptItem]) -> String {
    for item in items {
        if let TranscriptItem::UserPrompt {
            text, attachments, ..
        } = item
        {
            let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !collapsed.is_empty() {
                return truncate_chars_with_ellipsis(&collapsed, AUTO_TITLE_MAX_CHARS);
            }
            if !attachments.is_empty() {
                let label = if attachments.len() == 1 {
                    let name = attachments[0].file_name.trim();
                    if name.is_empty() {
                        "Attached Screenshot".to_string()
                    } else {
                        format!("Screenshot: {name}")
                    }
                } else {
                    format!("{} Screenshots", attachments.len())
                };
                return truncate_chars_with_ellipsis(&label, AUTO_TITLE_MAX_CHARS);
            }
        }
    }
    "Untitled Session".to_string()
}

/// Deterministic, purely local summary extracted from a Coding Agent transcript.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadRecap {
    pub goal: String,
    pub turn_count: usize,
    pub files_touched: Vec<String>,
    pub tool_calls_total: usize,
    pub tool_calls_failed: usize,
    pub key_takeaways: Vec<String>,
}

/// Aggregated local usage statistics computed from persisted `SessionHistoryEntry` records.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalAgentAnalytics {
    pub total_sessions: usize,
    pub total_turns: usize,
    pub total_cost_usd: f64,
    pub by_backend: Vec<(AgentBackend, usize)>,
    /// Session counts per day over the last 7 days, ordered oldest (`[0]`, 6 days ago)
    /// to newest (`[6]`, today).
    pub daily_counts_7d: [usize; 7],
}

const RECAP_GOAL_MAX_CHARS: usize = 160;
const RECAP_TAKEAWAY_MAX_CHARS: usize = 180;
const RECAP_MAX_FILES: usize = 32;
const RECAP_MAX_TAKEAWAYS: usize = 3;
const EXPORT_SLUG_MAX_CHARS: usize = 48;

fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn push_unique_file_path(out: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    if out.len() >= RECAP_MAX_FILES {
        return;
    }
    let cleaned = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '[' | ']'))
        .trim();
    if cleaned.is_empty()
        || cleaned.len() > 260
        || cleaned == "/dev/null"
        || cleaned.contains('\n')
        || cleaned.contains('\r')
        || cleaned.starts_with("http://")
        || cleaned.starts_with("https://")
    {
        return;
    }
    let normalized = cleaned
        .strip_prefix("./")
        .unwrap_or(cleaned)
        .to_string();
    if normalized.is_empty() || normalized == "." || normalized == ".." {
        return;
    }
    if seen.insert(normalized.clone()) {
        out.push(normalized);
    }
}

fn looks_like_file_path(token: &str) -> bool {
    let trimmed = token.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    if trimmed.is_empty()
        || trimmed.len() > 260
        || trimmed.contains(char::is_whitespace)
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with('-')
    {
        return false;
    }
    if trimmed.contains('/') {
        return trimmed
            .rsplit('/')
            .next()
            .is_some_and(|seg| !seg.is_empty() && seg != "." && seg != "..");
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.') {
        return !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 10
            && ext.chars().all(|c| c.is_ascii_alphanumeric());
    }
    false
}

fn collect_paths_from_json(value: &Value, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    const PATH_KEYS: &[&str] = &[
        "path",
        "file_path",
        "filepath",
        "target_file",
        "TargetFile",
        "absolute_path",
        "AbsolutePath",
        "file",
        "filename",
        "old_path",
        "new_path",
        "paths",
        "files",
    ];

    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if PATH_KEYS.iter().any(|key| key.eq_ignore_ascii_case(k)) {
                    match v {
                        Value::String(s) => {
                            if looks_like_file_path(s) {
                                push_unique_file_path(out, seen, s);
                            }
                        }
                        Value::Array(arr) => {
                            for entry in arr {
                                if let Value::String(s) = entry
                                    && looks_like_file_path(s)
                                {
                                    push_unique_file_path(out, seen, s);
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    match v {
                        Value::String(s) => collect_paths_from_diff_text(s, out, seen),
                        Value::Object(_) | Value::Array(_) => {
                            collect_paths_from_json(v, out, seen)
                        }
                        _ => {}
                    }
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                match item {
                    Value::String(s) => collect_paths_from_diff_text(s, out, seen),
                    Value::Object(_) | Value::Array(_) => {
                        collect_paths_from_json(item, out, seen)
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn collect_paths_from_diff_text(text: &str, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("+++ b/") {
            push_unique_file_path(out, seen, rest);
        } else if let Some(rest) = trimmed.strip_prefix("--- a/") {
            push_unique_file_path(out, seen, rest);
        } else if let Some(rest) = trimmed.strip_prefix("diff --git ") {
            for part in rest.split_whitespace() {
                if let Some(p) = part.strip_prefix("b/").or_else(|| part.strip_prefix("a/")) {
                    push_unique_file_path(out, seen, p);
                }
            }
        } else if let Some(rest) = trimmed
            .strip_prefix("*** Update File: ")
            .or_else(|| trimmed.strip_prefix("*** Add File: "))
            .or_else(|| trimmed.strip_prefix("*** Delete File: "))
        {
            push_unique_file_path(out, seen, rest);
        }
    }
}

fn extract_concise_takeaways(text: &str, limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut takeaways = Vec::new();
    let mut in_fence = false;
    let mut paragraph_buf: Vec<String> = Vec::new();

    let flush_paragraph = |buf: &mut Vec<String>, out: &mut Vec<String>| {
        if buf.is_empty() || out.len() >= limit {
            buf.clear();
            return;
        }
        let joined = collapse_whitespace(&buf.join(" "));
        buf.clear();
        if joined.is_empty() {
            return;
        }
        let candidate = truncate_chars_with_ellipsis(&joined, RECAP_TAKEAWAY_MAX_CHARS);
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            flush_paragraph(&mut paragraph_buf, &mut takeaways);
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph_buf, &mut takeaways);
            if takeaways.len() >= limit {
                break;
            }
            continue;
        }
        // Skip markdown table dividers or horizontal rules
        if trimmed
            .chars()
            .all(|c| matches!(c, '-' | '_' | '*' | '=' | '|' | ':' | ' '))
        {
            continue;
        }

        // Bullet or numbered list items become standalone concise takeaways
        let list_body = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
            .or_else(|| {
                let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
                if digits > 0 {
                    let after_digits = trimmed.get(digits..)?;
                    after_digits
                        .strip_prefix(". ")
                        .or_else(|| after_digits.strip_prefix(") "))
                } else {
                    None
                }
            });

        if let Some(body) = list_body {
            flush_paragraph(&mut paragraph_buf, &mut takeaways);
            if takeaways.len() >= limit {
                break;
            }
            let cleaned = collapse_whitespace(body);
            if !cleaned.is_empty() {
                let candidate = truncate_chars_with_ellipsis(&cleaned, RECAP_TAKEAWAY_MAX_CHARS);
                if !takeaways.contains(&candidate) {
                    takeaways.push(candidate);
                }
            }
            if takeaways.len() >= limit {
                break;
            }
            continue;
        }

        let heading_stripped = trimmed.trim_start_matches('#').trim();
        if !heading_stripped.is_empty() {
            paragraph_buf.push(heading_stripped.to_string());
        }
    }
    flush_paragraph(&mut paragraph_buf, &mut takeaways);
    takeaways
}

/// Extracts a fast, deterministic local summary (`ThreadRecap`) from a Coding Agent transcript
/// with zero network or external API calls.
pub fn build_thread_recap(items: &[TranscriptItem]) -> ThreadRecap {
    let mut goal = String::new();
    let mut turn_count = 0usize;
    let mut files_touched = Vec::new();
    let mut seen_files = HashSet::new();
    let mut tool_calls_total = 0usize;
    let mut tool_calls_failed = 0usize;
    let mut assistant_messages: Vec<&str> = Vec::new();

    for item in items {
        match item {
            TranscriptItem::UserPrompt { text, .. } => {
                turn_count += 1;
                if goal.is_empty() {
                    let collapsed = collapse_whitespace(text);
                    if !collapsed.is_empty() {
                        goal = truncate_chars_with_ellipsis(&collapsed, RECAP_GOAL_MAX_CHARS);
                    }
                }
            }
            TranscriptItem::ToolCall {
                summary,
                input,
                output,
                status,
                ..
            } => {
                tool_calls_total += 1;
                if matches!(status, ToolCallStatus::Failed) {
                    tool_calls_failed += 1;
                }
                if let Ok(json_val) = serde_json::from_str::<Value>(input) {
                    collect_paths_from_json(&json_val, &mut files_touched, &mut seen_files);
                }
                collect_paths_from_diff_text(input, &mut files_touched, &mut seen_files);
                if let Some(out) = output {
                    collect_paths_from_diff_text(out, &mut files_touched, &mut seen_files);
                }
                for token in summary.split_whitespace() {
                    if looks_like_file_path(token) {
                        push_unique_file_path(&mut files_touched, &mut seen_files, token);
                    }
                }
            }
            TranscriptItem::AssistantText { text, .. } => {
                if !text.trim().is_empty() {
                    assistant_messages.push(text.as_str());
                }
            }
            TranscriptItem::Thinking { .. }
            | TranscriptItem::SystemNotice { .. }
            | TranscriptItem::IrcMessage { .. } => {}
        }
    }

    let mut key_takeaways = Vec::new();
    if assistant_messages.len() == 1 {
        key_takeaways = extract_concise_takeaways(assistant_messages[0], RECAP_MAX_TAKEAWAYS);
    } else if !assistant_messages.is_empty() {
        let start = assistant_messages.len().saturating_sub(RECAP_MAX_TAKEAWAYS);
        for msg in &assistant_messages[start..] {
            if let Some(point) = extract_concise_takeaways(msg, 1).into_iter().next()
                && !key_takeaways.contains(&point)
            {
                key_takeaways.push(point);
            }
        }
    }

    ThreadRecap {
        goal,
        turn_count,
        files_touched,
        tool_calls_total,
        tool_calls_failed,
        key_takeaways,
    }
}

fn safe_code_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            if current > max_run {
                max_run = current;
            }
        } else {
            current = 0;
        }
    }
    "`".repeat((max_run + 1).max(3))
}

fn escape_html_summary(text: &str) -> String {
    collapse_whitespace(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Formats a Coding Agent transcript into clean, portable Markdown with collapsed `<details>`
/// blocks for tool calls, diffs, and reasoning traces.
pub fn format_transcript_markdown(
    title: &str,
    backend: AgentBackend,
    items: &[TranscriptItem],
) -> String {
    let effective_title = if title.trim().is_empty() {
        auto_title_from_items(items)
    } else {
        collapse_whitespace(title)
    };
    let recap = build_thread_recap(items);

    let mut md = String::new();
    md.push_str(&format!("# {effective_title}\n\n"));
    md.push_str(&format!(
        "> **Backend:** {} · **Turns:** {} · **Tool Calls:** {}",
        backend.display_name(),
        recap.turn_count,
        recap.tool_calls_total
    ));
    if !recap.files_touched.is_empty() {
        md.push_str(&format!(" · **Files:** {}", recap.files_touched.len()));
    }
    md.push_str("\n\n");

    for item in items {
        match item {
            TranscriptItem::UserPrompt {
                text, attachments, ..
            } => {
                md.push_str("## User\n\n");
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    md.push_str(trimmed);
                    md.push_str("\n\n");
                }
                for att in attachments {
                    md.push_str(&format!("- Attached image: `{}`\n", att.path.display()));
                }
                if !attachments.is_empty() {
                    md.push('\n');
                }
            }
            TranscriptItem::AssistantText { text, .. } => {
                let body = text.trim();
                if !body.is_empty() {
                    md.push_str("## Assistant\n\n");
                    md.push_str(body);
                    md.push_str("\n\n");
                }
            }
            TranscriptItem::Thinking {
                text, duration_ms, ..
            } => {
                let body = text.trim();
                if body.is_empty() {
                    continue;
                }
                let dur_suffix = duration_ms
                    .map(|ms| format!(" ({:.1}s)", ms as f64 / 1000.0))
                    .unwrap_or_default();
                md.push_str(&format!(
                    "<details>\n<summary>Thinking{dur_suffix}</summary>\n\n{body}\n\n</details>\n\n"
                ));
            }
            TranscriptItem::ToolCall {
                name,
                summary,
                input,
                output,
                status,
                duration_ms,
                ..
            } => {
                let status_label = match status {
                    ToolCallStatus::Running => "running",
                    ToolCallStatus::Succeeded => "ok",
                    ToolCallStatus::Failed => "failed",
                };
                let dur_suffix = duration_ms
                    .map(|ms| format!(" · {:.1}s", ms as f64 / 1000.0))
                    .unwrap_or_default();
                let safe_name = escape_html_summary(name);
                let safe_summary = escape_html_summary(summary);
                let heading = if safe_summary.is_empty() {
                    format!("Tool: {safe_name} [{status_label}{dur_suffix}]")
                } else {
                    format!("Tool: {safe_name} — {safe_summary} [{status_label}{dur_suffix}]")
                };

                md.push_str(&format!("<details>\n<summary>{heading}</summary>\n\n"));
                if !input.trim().is_empty() {
                    let fence = safe_code_fence(input);
                    md.push_str(&format!("**Input**\n{fence}\n{}\n{fence}\n\n", input.trim()));
                }
                if let Some(out) = output.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    let fence = safe_code_fence(out);
                    md.push_str(&format!("**Output**\n{fence}\n{out}\n{fence}\n\n"));
                }
                md.push_str("</details>\n\n");
            }
            TranscriptItem::SystemNotice { text, is_error, .. } => {
                let body = collapse_whitespace(text);
                if !body.is_empty() {
                    let label = if *is_error { "Error" } else { "Notice" };
                    md.push_str(&format!("> **{label}:** {body}\n\n"));
                }
            }
            TranscriptItem::IrcMessage { from, to, body, .. } => {
                let body = collapse_whitespace(body);
                if !body.is_empty() {
                    let route = match to {
                        Some(t) => format!("{from} → {t}"),
                        None => from.clone(),
                    };
                    md.push_str(&format!("> **IRC {route}:** {body}\n\n"));
                }
            }
        }
    }

    md
}

fn sanitize_export_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if slug.len() >= EXPORT_SLUG_MAX_CHARS {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "session".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Exports a transcript as Markdown atomically to
/// `<project_root>/.term-emu/exports/<safe-slug>-<ts>.md`, enforcing safe slug sanitization and
/// directory containment.
pub fn export_transcript_markdown(
    project_root: &Path,
    title: &str,
    backend: AgentBackend,
    items: &[TranscriptItem],
) -> Result<PathBuf> {
    if project_root.as_os_str().is_empty() {
        return Err(anyhow!("project_root cannot be empty"));
    }

    let effective_title = if title.trim().is_empty() {
        auto_title_from_items(items)
    } else {
        title.to_string()
    };
    let slug = sanitize_export_slug(&effective_title);
    if slug.contains('/') || slug.contains('\\') || slug.contains("..") || slug.contains('\0') {
        return Err(anyhow!("sanitized export slug is invalid"));
    }

    let exports_dir = project_root.join(".term-emu").join("exports");
    fs::create_dir_all(&exports_dir)
        .with_context(|| format!("failed to create exports dir {}", exports_dir.display()))?;
    let canonical_exports = fs::canonicalize(&exports_dir).with_context(|| {
        format!(
            "failed to canonicalize exports dir {}",
            exports_dir.display()
        )
    })?;

    let ts = now_unix_ms();
    let mut file_name = format!("{slug}-{ts}.md");
    let mut target_path = canonical_exports.join(&file_name);
    if target_path.exists() {
        let suffix = Uuid::new_v4().simple().to_string();
        let short = suffix.get(..8).unwrap_or("dup");
        file_name = format!("{slug}-{ts}-{short}.md");
        target_path = canonical_exports.join(&file_name);
    }

    if target_path.parent() != Some(canonical_exports.as_path())
        || !target_path.starts_with(&canonical_exports)
    {
        return Err(anyhow!(
            "export target path {} escaped exports directory {}",
            target_path.display(),
            canonical_exports.display()
        ));
    }

    let markdown = format_transcript_markdown(&effective_title, backend, items);
    let tmp_path = canonical_exports.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    fs::write(&tmp_path, markdown)
        .with_context(|| format!("failed to write temp export file {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, &target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "failed to finalize markdown export at {}",
                target_path.display()
            )
        });
    }

    Ok(target_path)
}

/// Computes real local usage analytics across non-archived `SessionHistoryEntry` records.
pub fn compute_local_analytics(
    entries: &[SessionHistoryEntry],
    now_ms: u64,
) -> LocalAgentAnalytics {
    let mut total_sessions = 0usize;
    let mut total_turns = 0usize;
    let mut total_cost_usd = 0.0f64;
    let mut backend_counts: HashMap<AgentBackend, usize> = HashMap::new();
    let mut daily_counts_7d = [0usize; 7];

    for entry in entries {
        if entry.archived {
            continue;
        }
        total_sessions = total_sessions.saturating_add(1);
        total_turns = total_turns.saturating_add(entry.turn_count as usize);
        if let Some(cost) = entry.total_cost_usd
            && cost.is_finite()
            && cost > 0.0
        {
            total_cost_usd += cost;
        }
        *backend_counts.entry(entry.backend).or_insert(0) += 1;

        if entry.updated_ms > 0 {
            let age_ms = now_ms.saturating_sub(entry.updated_ms);
            let days_ago = (age_ms / DAY_MS) as usize;
            if days_ago < 7 {
                let idx = 6 - days_ago;
                daily_counts_7d[idx] = daily_counts_7d[idx].saturating_add(1);
            }
        }
    }

    let mut by_backend: Vec<(AgentBackend, usize)> = backend_counts.into_iter().collect();
    by_backend.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.binary_name().cmp(b.0.binary_name()))
    });

    LocalAgentAnalytics {
        total_sessions,
        total_turns,
        total_cost_usd,
        by_backend,
        daily_counts_7d,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<TranscriptItem> {
        vec![
            TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Implement café recap & export helpers for the agent view".to_string(),
                timestamp_ms: 1_000,
                attachments: Vec::new(),
            },
            TranscriptItem::Thinking {
                id: Uuid::new_v4(),
                text: "Planning recap extraction and markdown formatting.".to_string(),
                collapsed: true,
                started_ms: 1_100,
                duration_ms: Some(1_250),
            },
            TranscriptItem::ToolCall {
                id: Uuid::new_v4(),
                call_id: Some("c1".to_string()),
                name: "edit_file".to_string(),
                summary: "crates/term_core/src/history.rs".to_string(),
                input: r#"{"file_path":"crates/term_core/src/history.rs","patch":"+++ b/crates/term_app/src/agent_view.rs"}"#.to_string(),
                output: Some("```rust\nfn ok() {}\n```".to_string()),
                status: ToolCallStatus::Succeeded,
                collapsed: true,
                started_ms: 1_200,
                duration_ms: Some(450),
            },
            TranscriptItem::ToolCall {
                id: Uuid::new_v4(),
                call_id: Some("c2".to_string()),
                name: "bash".to_string(),
                summary: "cargo test crates/term_core/src/history.rs".to_string(),
                input: r#"{"command":"cargo test"}"#.to_string(),
                output: Some("test failed".to_string()),
                status: ToolCallStatus::Failed,
                collapsed: true,
                started_ms: 1_700,
                duration_ms: Some(800),
            },
            TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: "Added local recap & export helpers:\n- Extracted deduplicated touched files safely\n- Exported Markdown atomically with safe slugs\n```rust\nlet x = 1;\n```\n- Computed 7-day local analytics".to_string(),
            },
            TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Double check UTF-8 truncation".to_string(),
                timestamp_ms: 3_000,
                attachments: Vec::new(),
            },
            TranscriptItem::AssistantText {
                id: Uuid::new_v4(),
                text: "Verified all truncation uses char boundaries so multibyte emojis 🚀 never panic.".to_string(),
            },
        ]
    }

    #[test]
    fn build_thread_recap_extracts_goal_files_tools_and_takeaways() {
        let items = sample_items();
        let recap = build_thread_recap(&items);

        assert_eq!(
            recap.goal,
            "Implement café recap & export helpers for the agent view"
        );
        assert_eq!(recap.turn_count, 2);
        assert_eq!(recap.tool_calls_total, 2);
        assert_eq!(recap.tool_calls_failed, 1);
        assert_eq!(
            recap.files_touched,
            vec![
                "crates/term_core/src/history.rs".to_string(),
                "crates/term_app/src/agent_view.rs".to_string(),
            ]
        );
        assert_eq!(recap.key_takeaways.len(), 2);
        assert!(recap.key_takeaways[0].contains("Added local recap"));
        assert!(recap.key_takeaways[1].contains("🚀"));

        // Empty transcript yields clean default recap
        let empty = build_thread_recap(&[]);
        assert!(empty.goal.is_empty());
        assert_eq!(empty.turn_count, 0);
        assert!(empty.files_touched.is_empty());
        assert!(empty.key_takeaways.is_empty());

        // Multibyte UTF-8 long goal truncates safely without panicking
        let long_utf8 = "🚀✨".repeat(120);
        let utf8_recap = build_thread_recap(&[TranscriptItem::UserPrompt {
            id: Uuid::new_v4(),
            text: long_utf8,
            timestamp_ms: 1,
            attachments: Vec::new(),
        }]);
        assert!(utf8_recap.goal.ends_with('…'));
        assert!(utf8_recap.goal.chars().count() <= RECAP_GOAL_MAX_CHARS);
    }

    #[test]
    fn format_and_export_transcript_markdown_writes_atomically_and_sanitizes_slug() {
        let items = sample_items();
        let md = format_transcript_markdown("My Export", AgentBackend::Emu, &items);
        assert!(md.starts_with("# My Export\n\n"));
        assert!(md.contains("**Backend:** Emu"));
        assert!(md.contains("## User\n\nImplement café recap"));
        assert!(md.contains("## Assistant\n\nAdded local recap"));
        assert!(md.contains("<details>\n<summary>Thinking (1.2s)</summary>") || md.contains("<details>\n<summary>Thinking (1.3s)</summary>"));
        assert!(md.contains("<details>\n<summary>Tool: edit_file"));
        // Output containing triple backticks gets wrapped in a 4-backtick fence
        assert!(md.contains("````\n```rust"));

        let temp_root =
            std::env::temp_dir().join(format!("term-emu-export-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&temp_root).expect("create temp project root");

        // Attempt path traversal title -> must be sanitized and stay inside .term-emu/exports
        let exported = export_transcript_markdown(
            &temp_root,
            "../../etc/passwd :: Café Session!",
            AgentBackend::Emu,
            &items,
        )
        .expect("export markdown");

        let canonical_exports = fs::canonicalize(temp_root.join(".term-emu").join("exports"))
            .expect("canonical exports dir");
        assert!(exported.starts_with(&canonical_exports));
        assert!(exported.is_file());
        let file_name = exported
            .file_name()
            .and_then(|n| n.to_str())
            .expect("utf-8 filename");
        assert!(file_name.starts_with("etc-passwd-caf-session-"));
        assert!(file_name.ends_with(".md"));

        let disk_content = fs::read_to_string(&exported).expect("read exported md");
        assert!(disk_content.contains("# ../../etc/passwd :: Café Session!"));

        // Ensure no temporary files remain
        let leftover_tmps = fs::read_dir(&canonical_exports)
            .expect("read exports dir")
            .flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    == Some("tmp")
            })
            .count();
        assert_eq!(leftover_tmps, 0);

        let _ = fs::remove_dir_all(&temp_root);
    }

    #[test]
    fn compute_local_analytics_aggregates_totals_backends_and_7d_sparkline() {
        let now_ms: u64 = 20 * DAY_MS + 12_000;
        let make_entry = |id: &str,
                          backend: AgentBackend,
                          turns: u32,
                          cost: Option<f64>,
                          days_ago: u64,
                          archived: bool| SessionHistoryEntry {
            id: id.to_string(),
            title: id.to_string(),
            backend,
            model: None,
            cwd: PathBuf::from("/tmp"),
            turn_count: turns,
            total_cost_usd: cost,
            pinned: false,
            archived,
            updated_ms: now_ms.saturating_sub(days_ago * DAY_MS + 1_000),
            preview: String::new(),
            items: Vec::new(),
            plan_steps: Vec::new(),
        };

        let entries = vec![
            make_entry("s1", AgentBackend::Emu, 3, Some(0.12), 0, false),
            make_entry("s2", AgentBackend::Emu, 2, Some(0.08), 0, false),
            make_entry("s3", AgentBackend::Emu, 5, Some(0.50), 1, false),
            make_entry("s4", AgentBackend::Emu, 1, Some(f64::NAN), 6, false),
            // Older than 7d: counted in totals/backends, omitted from 7d sparkline
            make_entry("s5", AgentBackend::Emu, 4, Some(0.30), 10, false),
            // Archived: excluded from active analytics
            make_entry("s6", AgentBackend::Emu, 9, Some(9.99), 0, true),
        ];

        let stats = compute_local_analytics(&entries, now_ms);
        assert_eq!(stats.total_sessions, 5);
        assert_eq!(stats.total_turns, 15);
        assert!((stats.total_cost_usd - 1.00).abs() < 1e-6);
        assert_eq!(stats.daily_counts_7d, [1, 0, 0, 0, 0, 1, 2]);
        assert_eq!(stats.by_backend, vec![(AgentBackend::Emu, 5)]);
    }

    fn sample_entry() -> SessionHistoryEntry {
        use crate::agent::PlanStepStatus;

        SessionHistoryEntry {
            id: "sess-with-todos".to_string(),
            title: "Ship feature".to_string(),
            backend: AgentBackend::Emu,
            model: Some(("provider".into(), "model-id".into())),
            cwd: PathBuf::from("/tmp/repo"),
            turn_count: 2,
            total_cost_usd: Some(0.15),
            pinned: false,
            archived: false,
            updated_ms: 1_750_000_000_000,
            preview: "Working".to_string(),
            items: vec![TranscriptItem::UserPrompt {
                id: Uuid::new_v4(),
                text: "Ship feature".to_string(),
                timestamp_ms: 1,
                attachments: Vec::new(),
            }],
            plan_steps: vec![PlanStep {
                id: "task-1".to_string(),
                label: "Write tests".to_string(),
                status: PlanStepStatus::InProgress,
            }],
        }
    }

    #[test]
    fn summaries_skip_transcripts_and_keep_metadata_and_sort_order() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let entry = sample_entry();
        save_session_history(dir, &entry).unwrap();
        // Even an unknown item variant must not be deserialized when listing summaries.
        fs::write(
            dir.join("older.json"),
            r#"{"id":"older","title":"Old","backend":"emu","cwd":"/tmp","pinned":true,"items":[{"kind":"future_item"}]}"#,
        )
        .unwrap();
        let summaries = list_session_history_summaries(dir);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, "older");
        assert!(summaries[0].items.is_empty());
        assert_eq!(summaries[0].model, None);
        assert_eq!(load_session_history(dir, &entry.id).unwrap(), entry);
        assert_eq!(list_session_history(dir), vec![entry.clone()]);
        let mut expected = entry;
        expected.items.clear();
        assert_eq!(summaries[1], expected);
    }

    #[test]
    fn delayed_snapshots_cannot_replace_newer_history_or_undo_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut saved = sample_entry();
        saved.pinned = true;
        saved.archived = true;
        let path = save_session_history(dir, &saved).unwrap();
        let mut update = sample_entry();
        update.title = "Other snapshot".into();
        update.updated_ms -= 1;
        assert_eq!(upsert_session_history(dir, update.clone()).unwrap(), path);
        assert_eq!(load_session_history(dir, &saved.id).unwrap(), saved);
        update.updated_ms = saved.updated_ms;
        update.turn_count -= 1;
        save_session_history(dir, &update).unwrap();
        assert_eq!(load_session_history(dir, &saved.id).unwrap(), saved);
        update.turn_count += 2;
        upsert_session_history(dir, update).unwrap();
        let latest = load_session_history(dir, &saved.id).unwrap();
        assert_eq!(latest.turn_count, saved.turn_count + 1);
        assert!(latest.pinned && latest.archived);
    }

    #[test]
    fn interrupted_snapshot_preserves_partial_output_and_leaves_live_tools_running() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut live = sample_entry();
        live.items = sample_items();
        live.items.push(TranscriptItem::ToolCall {
            id: Uuid::new_v4(),
            call_id: None,
            name: "read".into(),
            summary: String::new(),
            input: String::new(),
            output: Some("partial".into()),
            status: ToolCallStatus::Running,
            collapsed: false,
            started_ms: live.updated_ms - 42,
            duration_ms: None,
        });
        let path = save_session_history(dir, &live).unwrap();
        let stored: SessionHistoryEntry = read_history_file(&path).unwrap();
        assert_eq!(
            stored.items[..live.items.len() - 1],
            live.items[..live.items.len() - 1]
        );
        assert!(matches!(
            stored.items.last(),
            Some(TranscriptItem::ToolCall {
                status: ToolCallStatus::Failed,
                duration_ms: Some(42),
                output: Some(text),
                ..
            }) if text == "partial\n[Interrupted before completion]"
        ));
        assert!(matches!(
            live.items.last(),
            Some(TranscriptItem::ToolCall {
                status: ToolCallStatus::Running,
                ..
            })
        ));
        assert_eq!(load_session_history(dir, &live.id).unwrap(), stored);
        // Legacy snapshots may have a running tool on disk; normalize on read too.
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        assert_eq!(load_session_history(dir, &live.id).unwrap(), stored);
        upsert_session_history(dir, live).unwrap();
        assert_eq!(
            read_history_file::<SessionHistoryEntry>(&path).unwrap(),
            stored
        );
    }

    #[test]
    fn oversized_history_is_neither_published_nor_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let entry = sample_entry();
        let path = save_session_history(dir, &entry).unwrap();
        let mut large = entry.clone();
        large.preview = "x".repeat(MAX_HISTORY_FILE_BYTES as usize);
        assert!(upsert_session_history(dir, large).is_err());
        assert_eq!(load_session_history(dir, &entry.id).unwrap(), entry);
        // Valid JSON, just over the read limit even though its metadata is small.
        let mut oversized = fs::read(&path).unwrap();
        oversized.resize(MAX_HISTORY_FILE_BYTES as usize + 1, b' ');
        fs::write(path, oversized).unwrap();
        assert!(load_session_history(dir, &entry.id).is_none());
        assert!(list_session_history(dir).is_empty());
        assert!(list_session_history_summaries(dir).is_empty());
        assert!(toggle_pin_session(dir, &entry.id).is_err());
        assert!(upsert_session_history(dir, entry).is_err());
    }

    #[test]
    fn load_session_history_roundtrips_plan_steps_and_handles_legacy_and_missing_ids() {
        use crate::agent::PlanStepStatus;

        let temp_root = std::env::temp_dir().join(format!("termemu-hist-load-{}", Uuid::new_v4()));
        let entry = sample_entry();
        save_session_history(&temp_root, &entry).expect("save session");
        let loaded = load_session_history(&temp_root, "sess-with-todos").expect("load session");
        assert_eq!(loaded.model, entry.model);
        assert_eq!(loaded.plan_steps.len(), 1);
        assert_eq!(loaded.plan_steps[0].label, "Write tests");
        assert_eq!(loaded.plan_steps[0].status, PlanStepStatus::InProgress);
        assert_eq!(loaded.items.len(), 1);

        // Missing or blank IDs return None without panicking.
        assert!(load_session_history(&temp_root, "does-not-exist").is_none());
        assert!(load_session_history(&temp_root, "   ").is_none());

        // Legacy JSON without `plan_steps` deserializes cleanly with empty plan_steps.
        let legacy_path = temp_root.join("legacy-sess.json");
        fs::write(
            &legacy_path,
            r#"{"id":"legacy-sess","title":"Old","backend":"emu","cwd":"/tmp","items":[]}"#,
        )
        .unwrap();
        let legacy = load_session_history(&temp_root, "legacy-sess").expect("load legacy");
        assert!(legacy.plan_steps.is_empty());
        assert_eq!(legacy.model, None);

        let _ = fs::remove_dir_all(&temp_root);
    }
}
