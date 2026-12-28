//! Automatic per-turn file checkpoints, pre-discard safety backups, and per-hunk
//! agent edit Keep/Reject review math.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const MAX_CHECKPOINTS: usize = 50;
pub const MAX_CHECKPOINT_CHARS: usize = 4_000_000;
pub const MAX_DISCARD_BACKUPS: usize = 20;

const MAX_LCS_CELLS: usize = 4_000_000;
const UNIFIED_CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReviewHunk {
    pub base_start: usize,
    pub base_lines: Vec<String>,
    pub current_start: usize,
    pub current_lines: Vec<String>,
}

impl ReviewHunk {
    /// 1-based starting line number in the current text.
    pub fn line(&self) -> usize {
        self.current_start + 1
    }

    pub fn added_count(&self) -> usize {
        self.current_lines.len()
    }

    pub fn removed_count(&self) -> usize {
        self.base_lines.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEditReview {
    pub path: PathBuf,
    pub baseline: String,
    pub current: String,
    pub created: bool,
    pub deleted: bool,
    pub revision: u64,
    pub turn_idx: usize,
}

impl FileEditReview {
    pub fn hunks(&self) -> Vec<ReviewHunk> {
        compute_review_hunks(&self.baseline, &self.current)
    }

    /// Returns `(added_lines, removed_lines)` across all unreviewed hunks.
    pub fn stats(&self) -> (usize, usize) {
        let mut added = 0usize;
        let mut removed = 0usize;
        for hunk in self.hunks() {
            added += hunk.added_count();
            removed += hunk.removed_count();
        }
        (added, removed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFileSnapshot {
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCheckpoint {
    pub turn_idx: usize,
    pub created_ms: u64,
    pub label: String,
    pub files: BTreeMap<PathBuf, CheckpointFileSnapshot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCheckpointStore {
    pub session_id: String,
    pub cwd: PathBuf,
    pub reviews: BTreeMap<PathBuf, FileEditReview>,
    pub checkpoints: Vec<TurnCheckpoint>,
    pub discard_backups: Vec<TurnCheckpoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Splits text into exact line slices preserving trailing newline semantics:
/// empty text yields an empty `Vec`, while non-empty text splits on `'\n'`.
pub fn split_review_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    }
}

fn split_unified_lines(text: &str) -> (Vec<&str>, bool) {
    if text.is_empty() {
        return (Vec::new(), true);
    }
    let ends_with_newline = text.ends_with('\n');
    let stripped = text.strip_suffix('\n').unwrap_or(text);
    (stripped.split('\n').collect(), ends_with_newline)
}

fn compute_diff_ops(old_lines: &[&str], new_lines: &[&str]) -> Vec<DiffOp> {
    let old_len = old_lines.len();
    let new_len = new_lines.len();

    let mut prefix = 0usize;
    let min_len = old_len.min(new_len);
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    let max_suffix = (old_len - prefix).min(new_len - prefix);
    while suffix < max_suffix
        && old_lines[old_len - 1 - suffix] == new_lines[new_len - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_len - suffix];
    let new_mid = &new_lines[prefix..new_len - suffix];

    let mut ops = Vec::with_capacity(old_len.max(new_len));
    for i in 0..prefix {
        ops.push(DiffOp::Equal(i, i));
    }

    let n = old_mid.len();
    let m = new_mid.len();

    if n == 0 {
        for j in 0..m {
            ops.push(DiffOp::Insert(prefix + j));
        }
    } else if m == 0 {
        for i in 0..n {
            ops.push(DiffOp::Delete(prefix + i));
        }
    } else if n.saturating_mul(m) > MAX_LCS_CELLS {
        for i in 0..n {
            ops.push(DiffOp::Delete(prefix + i));
        }
        for j in 0..m {
            ops.push(DiffOp::Insert(prefix + j));
        }
    } else {
        let cols = m + 1;
        let mut dp = vec![0u32; (n + 1) * cols];
        for i in (0..n).rev() {
            let row = i * cols;
            let next_row = (i + 1) * cols;
            let old_line = old_mid[i];
            for j in (0..m).rev() {
                dp[row + j] = if old_line == new_mid[j] {
                    dp[next_row + j + 1] + 1
                } else {
                    dp[next_row + j].max(dp[row + j + 1])
                };
            }
        }

        let mut pending_deletes = Vec::new();
        let mut pending_inserts = Vec::new();
        let mut i = 0usize;
        let mut j = 0usize;

        while i < n || j < m {
            if i < n && j < m && old_mid[i] == new_mid[j] {
                for del in pending_deletes.drain(..) {
                    ops.push(DiffOp::Delete(del));
                }
                for ins in pending_inserts.drain(..) {
                    ops.push(DiffOp::Insert(ins));
                }
                ops.push(DiffOp::Equal(prefix + i, prefix + j));
                i += 1;
                j += 1;
            } else if i < n && (j == m || dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
                pending_deletes.push(prefix + i);
                i += 1;
            } else {
                pending_inserts.push(prefix + j);
                j += 1;
            }
        }

        for del in pending_deletes.drain(..) {
            ops.push(DiffOp::Delete(del));
        }
        for ins in pending_inserts.drain(..) {
            ops.push(DiffOp::Insert(ins));
        }
    }

    let old_suffix_start = old_len - suffix;
    let new_suffix_start = new_len - suffix;
    for k in 0..suffix {
        ops.push(DiffOp::Equal(old_suffix_start + k, new_suffix_start + k));
    }

    ops
}

/// Computes contiguous zero-context line diff hunks between `baseline` and `current`.
pub fn compute_review_hunks(baseline: &str, current: &str) -> Vec<ReviewHunk> {
    if baseline == current {
        return Vec::new();
    }

    let old_lines = split_review_lines(baseline);
    let new_lines = split_review_lines(current);
    let ops = compute_diff_ops(&old_lines, &new_lines);

    let mut hunks = Vec::new();
    let mut open: Option<ReviewHunk> = None;
    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;

    for op in ops {
        match op {
            DiffOp::Equal(oi, ni) => {
                if let Some(hunk) = open.take() {
                    hunks.push(hunk);
                }
                old_cursor = oi + 1;
                new_cursor = ni + 1;
            }
            DiffOp::Delete(oi) => {
                let hunk = open.get_or_insert_with(|| ReviewHunk {
                    base_start: old_cursor,
                    base_lines: Vec::new(),
                    current_start: new_cursor,
                    current_lines: Vec::new(),
                });
                hunk.base_lines.push(old_lines[oi].to_string());
                old_cursor = oi + 1;
            }
            DiffOp::Insert(ni) => {
                let hunk = open.get_or_insert_with(|| ReviewHunk {
                    base_start: old_cursor,
                    base_lines: Vec::new(),
                    current_start: new_cursor,
                    current_lines: Vec::new(),
                });
                hunk.current_lines.push(new_lines[ni].to_string());
                new_cursor = ni + 1;
            }
        }
    }

    if let Some(hunk) = open.take() {
        hunks.push(hunk);
    }

    hunks
}

fn splice_review_lines(
    text: &str,
    start: usize,
    expected: &[String],
    replacement: &[String],
) -> Option<String> {
    let lines = split_review_lines(text);
    let end = start.checked_add(expected.len())?;
    if end > lines.len() {
        return None;
    }
    for (actual, want) in lines[start..end].iter().zip(expected.iter()) {
        if *actual != want.as_str() {
            return None;
        }
    }

    let mut out = Vec::with_capacity(lines.len() - expected.len() + replacement.len());
    out.extend_from_slice(&lines[..start]);
    out.extend(replacement.iter().map(String::as_str));
    out.extend_from_slice(&lines[end..]);
    Some(out.join("\n"))
}

/// Advances `baseline` by accepting `hunk` (splicing `current_lines` in place of `base_lines`).
/// Returns `None` if `hunk` no longer matches `baseline`.
pub fn keep_review_hunk(baseline: &str, hunk: &ReviewHunk) -> Option<String> {
    splice_review_lines(
        baseline,
        hunk.base_start,
        &hunk.base_lines,
        &hunk.current_lines,
    )
}

/// Reverts `hunk` in `current` (splicing `base_lines` in place of `current_lines`).
/// Returns `None` if `hunk` no longer matches `current`.
pub fn reject_review_hunk(current: &str, hunk: &ReviewHunk) -> Option<String> {
    splice_review_lines(
        current,
        hunk.current_start,
        &hunk.current_lines,
        &hunk.base_lines,
    )
}

fn normalize_patch_path(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_string()
}

/// Emits a standard unified git diff (with 3 lines of context) directly parseable by
/// `gpui_kit::component::diff::DiffFile::parse`.
pub fn build_unified_patch_for_texts(
    rel_path: &str,
    baseline: &str,
    current: &str,
    created: bool,
    deleted: bool,
) -> String {
    if baseline == current && !created && !deleted {
        return String::new();
    }

    let path = normalize_patch_path(rel_path);
    let mut out = String::new();
    let _ = writeln!(out, "diff --git a/{path} b/{path}");
    if created {
        let _ = writeln!(out, "new file mode 100644");
        let _ = writeln!(out, "--- /dev/null");
        let _ = writeln!(out, "+++ b/{path}");
    } else if deleted {
        let _ = writeln!(out, "deleted file mode 100644");
        let _ = writeln!(out, "--- a/{path}");
        let _ = writeln!(out, "+++ /dev/null");
    } else {
        let _ = writeln!(out, "--- a/{path}");
        let _ = writeln!(out, "+++ b/{path}");
    }

    let (old_lines, old_ends_nl) = split_unified_lines(baseline);
    let (new_lines, new_ends_nl) = split_unified_lines(current);

    let mut ops = compute_diff_ops(&old_lines, &new_lines);

    // If the final lines are equal in text but differ in trailing newline presence,
    // represent that line as a delete+insert pair so `\ No newline at end of file` is emitted.
    if !old_lines.is_empty()
        && !new_lines.is_empty()
        && old_ends_nl != new_ends_nl
        && let Some(DiffOp::Equal(oi, ni)) = ops.last().copied()
        && oi + 1 == old_lines.len()
        && ni + 1 == new_lines.len()
    {
        ops.pop();
        ops.push(DiffOp::Delete(oi));
        ops.push(DiffOp::Insert(ni));
    }

    if ops.is_empty() {
        return out;
    }

    // Track (old_cursor, new_cursor) immediately before each op.
    let mut cursors = Vec::with_capacity(ops.len());
    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;
    for &op in &ops {
        cursors.push((old_cursor, new_cursor));
        match op {
            DiffOp::Equal(oi, ni) => {
                old_cursor = oi + 1;
                new_cursor = ni + 1;
            }
            DiffOp::Delete(oi) => {
                old_cursor = oi + 1;
            }
            DiffOp::Insert(ni) => {
                new_cursor = ni + 1;
            }
        }
    }

    // Build context-expanded windows around every non-Equal run and merge overlaps.
    let mut windows: Vec<(usize, usize)> = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if matches!(ops[idx], DiffOp::Equal(_, _)) {
            idx += 1;
            continue;
        }
        let change_start = idx;
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            idx += 1;
        }
        let change_end = idx;
        let win_start = change_start.saturating_sub(UNIFIED_CONTEXT_LINES);
        let win_end = (change_end + UNIFIED_CONTEXT_LINES).min(ops.len());

        if let Some(last) = windows.last_mut()
            && win_start <= last.1
        {
            last.1 = last.1.max(win_end);
        } else {
            windows.push((win_start, win_end));
        }
    }

    for (win_start, win_end) in windows {
        let (win_old_pos, win_new_pos) = cursors[win_start];
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        for &op in &ops[win_start..win_end] {
            match op {
                DiffOp::Equal(_, _) => {
                    old_count += 1;
                    new_count += 1;
                }
                DiffOp::Delete(_) => {
                    old_count += 1;
                }
                DiffOp::Insert(_) => {
                    new_count += 1;
                }
            }
        }

        let old_start = if old_count == 0 {
            win_old_pos
        } else {
            win_old_pos + 1
        };
        let new_start = if new_count == 0 {
            win_new_pos
        } else {
            win_new_pos + 1
        };

        let _ = writeln!(out, "@@ -{old_start},{old_count} +{new_start},{new_count} @@");

        for &op in &ops[win_start..win_end] {
            match op {
                DiffOp::Equal(oi, ni) => {
                    let _ = writeln!(out, " {}", old_lines[oi]);
                    if oi + 1 == old_lines.len()
                        && !old_ends_nl
                        && ni + 1 == new_lines.len()
                        && !new_ends_nl
                    {
                        let _ = writeln!(out, "\\ No newline at end of file");
                    }
                }
                DiffOp::Delete(oi) => {
                    let _ = writeln!(out, "-{}", old_lines[oi]);
                    if oi + 1 == old_lines.len() && !old_ends_nl {
                        let _ = writeln!(out, "\\ No newline at end of file");
                    }
                }
                DiffOp::Insert(ni) => {
                    let _ = writeln!(out, "+{}", new_lines[ni]);
                    if ni + 1 == new_lines.len() && !new_ends_nl {
                        let _ = writeln!(out, "\\ No newline at end of file");
                    }
                }
            }
        }
    }

    out
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sanitize_session_id(session_id: &str) -> String {
    let mut sanitized = String::with_capacity(session_id.len().min(128));
    for ch in session_id.chars().take(128) {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "session".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_disk_path(cwd: &Path, rel_path: &Path) -> PathBuf {
    if rel_path.is_absolute() {
        rel_path.to_path_buf()
    } else {
        cwd.join(rel_path)
    }
}

fn total_checkpoint_chars(checkpoints: &[TurnCheckpoint]) -> usize {
    checkpoints
        .iter()
        .map(|cp| {
            cp.files
                .values()
                .map(|snap| {
                    snap.before.as_ref().map_or(0, String::len)
                        + snap.after.as_ref().map_or(0, String::len)
                })
                .sum::<usize>()
        })
        .sum()
}

fn write_file_ensuring_parent(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create directory {}: {err}", parent.display()))?;
    }
    fs::write(path, content)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))
}

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::remove_file(path)
            .map_err(|err| format!("failed to remove {}: {err}", path.display()))?;
    }
    Ok(())
}

impl SessionCheckpointStore {
    pub fn new(session_id: impl Into<String>, cwd: PathBuf) -> Self {
        Self {
            session_id: session_id.into(),
            cwd,
            reviews: BTreeMap::new(),
            checkpoints: Vec::new(),
            discard_backups: Vec::new(),
        }
    }

    /// Resolves `~/.config/term-emu/checkpoints/<sanitized>.json`, checking `HOME` first.
    pub fn storage_path(session_id: &str) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::home_dir)?;
        let file_name = format!("{}.json", sanitize_session_id(session_id));
        Some(
            home.join(".config")
                .join("term-emu")
                .join("checkpoints")
                .join(file_name),
        )
    }

    pub fn load_or_new(session_id: &str, cwd: PathBuf) -> Self {
        if let Some(path) = Self::storage_path(session_id)
            && let Ok(bytes) = fs::read(&path)
            && let Ok(mut store) = serde_json::from_slice::<Self>(&bytes)
        {
            if store.session_id.is_empty() {
                store.session_id = session_id.to_string();
            }
            if !cwd.as_os_str().is_empty() {
                store.cwd = cwd;
            }
            return store;
        }
        Self::new(session_id, cwd)
    }

    /// Atomically persists the checkpoint store to disk via temp file + rename.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::storage_path(&self.session_id)
            .ok_or_else(|| "unable to determine checkpoint storage path".to_string())?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create checkpoint directory {}: {err}",
                    parent.display()
                )
            })?;
        }

        let payload = serde_json::to_vec(self)
            .map_err(|err| format!("failed to serialize checkpoint store: {err}"))?;

        let tmp_name = format!(
            ".{}.{}.tmp",
            sanitize_session_id(&self.session_id),
            Uuid::new_v4()
        );
        let tmp_path = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(tmp_name);

        if let Err(err) = fs::write(&tmp_path, &payload) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "failed to write temp checkpoint file {}: {err}",
                tmp_path.display()
            ));
        }

        if let Err(err) = fs::rename(&tmp_path, &path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "failed to move checkpoint file into {}: {err}",
                path.display()
            ));
        }

        Ok(())
    }

    /// Records a file edit for `turn_idx`, preserving the earliest `before` snapshot in the turn
    /// and the earliest `baseline` in the unreviewed review map.
    pub fn record_file_edit(
        &mut self,
        turn_idx: usize,
        turn_label: &str,
        rel_path: PathBuf,
        before: Option<String>,
        after: Option<String>,
    ) {
        if before == after {
            return;
        }

        if let Some(cp) = self.checkpoints.iter_mut().find(|c| c.turn_idx == turn_idx) {
            if cp.label.is_empty() && !turn_label.is_empty() {
                cp.label = turn_label.to_string();
            }
            match cp.files.get_mut(&rel_path) {
                Some(snap) => {
                    snap.after = after.clone();
                }
                None => {
                    cp.files.insert(
                        rel_path.clone(),
                        CheckpointFileSnapshot {
                            before: before.clone(),
                            after: after.clone(),
                        },
                    );
                }
            }
        } else {
            let mut files = BTreeMap::new();
            files.insert(
                rel_path.clone(),
                CheckpointFileSnapshot {
                    before: before.clone(),
                    after: after.clone(),
                },
            );
            let cp = TurnCheckpoint {
                turn_idx,
                created_ms: now_ms(),
                label: turn_label.to_string(),
                files,
            };
            let insert_pos = self
                .checkpoints
                .partition_point(|existing| existing.turn_idx < turn_idx);
            self.checkpoints.insert(insert_pos, cp);
        }

        if let Some(existing) = self.reviews.get_mut(&rel_path) {
            existing.revision = existing.revision.saturating_add(1);
            existing.turn_idx = turn_idx;
            let mut should_remove = false;
            match &after {
                Some(text) => {
                    existing.current = text.clone();
                    existing.deleted = false;
                    if existing.baseline == existing.current
                        && !existing.created
                        && !existing.deleted
                    {
                        should_remove = true;
                    }
                }
                None => {
                    if existing.created {
                        should_remove = true;
                    } else {
                        existing.current.clear();
                        existing.deleted = true;
                    }
                }
            }
            if should_remove {
                self.reviews.remove(&rel_path);
            }
        } else {
            let created = before.is_none() && after.is_some();
            let deleted = before.is_some() && after.is_none();
            let baseline = before.unwrap_or_default();
            let current = after.unwrap_or_default();
            if baseline != current || created || deleted {
                self.reviews.insert(
                    rel_path.clone(),
                    FileEditReview {
                        path: rel_path,
                        baseline,
                        current,
                        created,
                        deleted,
                        revision: 1,
                        turn_idx,
                    },
                );
            }
        }

        self.trim_checkpoints();
    }

    fn trim_checkpoints(&mut self) {
        while self.checkpoints.len() > MAX_CHECKPOINTS {
            self.checkpoints.remove(0);
        }
        while self.checkpoints.len() > 1
            && total_checkpoint_chars(&self.checkpoints) > MAX_CHECKPOINT_CHARS
        {
            self.checkpoints.remove(0);
        }
    }

    /// Appends a pre-discard safety backup for a single file (capped at `MAX_DISCARD_BACKUPS`).
    pub fn record_discard_backup(
        &mut self,
        label: &str,
        rel_path: PathBuf,
        content: Option<String>,
    ) {
        let mut files = BTreeMap::new();
        files.insert(
            rel_path,
            CheckpointFileSnapshot {
                before: content,
                after: None,
            },
        );
        self.push_discard_backup(label.to_string(), files);
    }

    fn push_discard_backup(
        &mut self,
        label: String,
        files: BTreeMap<PathBuf, CheckpointFileSnapshot>,
    ) {
        let next_idx = self.discard_backups.last().map_or(1, |b| b.turn_idx + 1);
        self.discard_backups.push(TurnCheckpoint {
            turn_idx: next_idx,
            created_ms: now_ms(),
            label,
            files,
        });
        while self.discard_backups.len() > MAX_DISCARD_BACKUPS {
            self.discard_backups.remove(0);
        }
    }

    pub fn keep_hunk(&mut self, rel_path: &Path, hunk_idx: usize) -> Result<bool, String> {
        let Some(entry) = self.reviews.get_mut(rel_path) else {
            return Ok(false);
        };
        let hunks = entry.hunks();
        let hunk = hunks.get(hunk_idx).ok_or_else(|| {
            format!(
                "hunk index {hunk_idx} out of range for {}",
                rel_path.display()
            )
        })?;
        let new_baseline = keep_review_hunk(&entry.baseline, hunk).ok_or_else(|| {
            format!(
                "hunk {hunk_idx} is stale against baseline for {}",
                rel_path.display()
            )
        })?;

        entry.baseline = new_baseline;
        entry.revision = entry.revision.saturating_add(1);
        let done = entry.baseline == entry.current;
        if done {
            self.reviews.remove(rel_path);
        }
        Ok(true)
    }

    pub fn reject_hunk(
        &mut self,
        cwd: &Path,
        rel_path: &Path,
        hunk_idx: usize,
    ) -> Result<bool, String> {
        let Some(entry) = self.reviews.get(rel_path).cloned() else {
            return Ok(false);
        };

        let disk_path = resolve_disk_path(cwd, rel_path);
        let (live_text, exists) = if disk_path.exists() {
            let text = fs::read_to_string(&disk_path)
                .map_err(|err| format!("failed to read {}: {err}", disk_path.display()))?;
            (text, true)
        } else {
            (String::new(), false)
        };

        let cached_hunks = entry.hunks();
        let hunk = cached_hunks.get(hunk_idx).ok_or_else(|| {
            format!(
                "hunk index {hunk_idx} out of range for {}",
                rel_path.display()
            )
        })?;

        let Some(reverted) = reject_review_hunk(&live_text, hunk) else {
            // Sync cached current text to live disk state without overwriting user edits.
            if let Some(existing) = self.reviews.get_mut(rel_path) {
                existing.current = live_text;
                existing.deleted = !exists && !existing.created;
                existing.revision = existing.revision.saturating_add(1);
            }
            return Err(format!(
                "file {} changed on disk; hunk {hunk_idx} is stale",
                rel_path.display()
            ));
        };

        if entry.created && entry.baseline.is_empty() && reverted.is_empty() {
            remove_file_if_exists(&disk_path)?;
            self.reviews.remove(rel_path);
            return Ok(true);
        }

        write_file_ensuring_parent(&disk_path, &reverted)?;

        if let Some(existing) = self.reviews.get_mut(rel_path) {
            existing.current = reverted;
            existing.deleted = false;
            existing.revision = existing.revision.saturating_add(1);
            if existing.baseline == existing.current {
                self.reviews.remove(rel_path);
            }
        }

        Ok(true)
    }

    pub fn keep_file(&mut self, rel_path: &Path) -> bool {
        self.reviews.remove(rel_path).is_some()
    }

    pub fn reject_file(&mut self, cwd: &Path, rel_path: &Path) -> Result<bool, String> {
        let Some(entry) = self.reviews.get(rel_path).cloned() else {
            return Ok(false);
        };
        let disk_path = resolve_disk_path(cwd, rel_path);
        if entry.created && entry.baseline.is_empty() {
            remove_file_if_exists(&disk_path)?;
        } else {
            write_file_ensuring_parent(&disk_path, &entry.baseline)?;
        }
        self.reviews.remove(rel_path);
        Ok(true)
    }

    pub fn keep_all(&mut self) -> usize {
        let count = self.reviews.len();
        self.reviews.clear();
        count
    }

    pub fn reject_all(&mut self, cwd: &Path) -> Result<usize, String> {
        let paths: Vec<PathBuf> = self.reviews.keys().cloned().collect();
        let mut count = 0usize;
        for path in paths {
            if self.reject_file(cwd, &path)? {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Returns `(file_count, added_lines, removed_lines)` across all unreviewed files.
    pub fn total_unreviewed_stats(&self) -> (usize, usize, usize) {
        let mut added = 0usize;
        let mut removed = 0usize;
        for review in self.reviews.values() {
            let (a, r) = review.stats();
            added += a;
            removed += r;
        }
        (self.reviews.len(), added, removed)
    }

    pub fn has_checkpoint_for_turn(&self, turn_idx: usize) -> bool {
        self.checkpoints
            .iter()
            .any(|cp| cp.turn_idx == turn_idx && !cp.files.is_empty())
    }

    fn collect_restore_targets(&self, target_turn_idx: usize) -> BTreeMap<PathBuf, Option<String>> {
        let mut sorted: Vec<&TurnCheckpoint> = self
            .checkpoints
            .iter()
            .filter(|cp| cp.turn_idx >= target_turn_idx)
            .collect();
        sorted.sort_by_key(|cp| cp.turn_idx);

        let mut targets: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
        for cp in sorted {
            for (path, snap) in &cp.files {
                targets
                    .entry(path.clone())
                    .or_insert_with(|| snap.before.clone());
            }
        }
        targets
    }

    /// Returns sorted `(rel_path, "Restore" | "Delete")` entries for restoring to before `target_turn_idx`.
    pub fn preview_restore_turn(&self, target_turn_idx: usize) -> Vec<(PathBuf, &'static str)> {
        self.collect_restore_targets(target_turn_idx)
            .into_iter()
            .map(|(path, before)| {
                let action = if before.is_some() {
                    "Restore"
                } else {
                    "Delete"
                };
                (path, action)
            })
            .collect()
    }

    /// Restores all files touched in turns `>= target_turn_idx` to their earliest `before` snapshot,
    /// recording a pre-restore safety backup in `discard_backups` before touching disk.
    pub fn restore_turn(
        &mut self,
        cwd: &Path,
        target_turn_idx: usize,
    ) -> Result<Vec<PathBuf>, String> {
        let targets = self.collect_restore_targets(target_turn_idx);
        if targets.is_empty() {
            return Ok(Vec::new());
        }

        let mut backup_files = BTreeMap::new();
        for (rel_path, target_before) in &targets {
            let disk_path = resolve_disk_path(cwd, rel_path);
            let live_content = if disk_path.exists() {
                fs::read_to_string(&disk_path).ok()
            } else {
                None
            };
            backup_files.insert(
                rel_path.clone(),
                CheckpointFileSnapshot {
                    before: live_content,
                    after: target_before.clone(),
                },
            );
        }
        self.push_discard_backup(
            format!("Pre-restore before turn {target_turn_idx}"),
            backup_files,
        );

        let mut restored = Vec::with_capacity(targets.len());
        for (rel_path, target_before) in &targets {
            let disk_path = resolve_disk_path(cwd, rel_path);
            match target_before {
                Some(content) => write_file_ensuring_parent(&disk_path, content)?,
                None => remove_file_if_exists(&disk_path)?,
            }
            restored.push(rel_path.clone());
        }

        self.checkpoints.retain(|cp| cp.turn_idx < target_turn_idx);

        for (rel_path, target_before) in targets {
            let mut remove_review = false;
            if let Some(review) = self.reviews.get_mut(&rel_path) {
                match target_before {
                    Some(content) => {
                        review.current = content;
                        review.deleted = false;
                        review.revision = review.revision.saturating_add(1);
                        if review.baseline == review.current && !review.created {
                            remove_review = true;
                        }
                    }
                    None => {
                        if review.created {
                            remove_review = true;
                        } else {
                            review.current.clear();
                            review.deleted = true;
                            review.revision = review.revision.saturating_add(1);
                        }
                    }
                }
            }
            if remove_review {
                self.reviews.remove(&rel_path);
            }
        }

        Ok(restored)
    }

    /// Concatenates unified git diffs for all unreviewed files (or a single `only_path`).
    pub fn to_unified_patch(&self, only_path: Option<&Path>) -> String {
        if let Some(target) = only_path {
            return match self.reviews.get(target) {
                Some(review) => build_unified_patch_for_texts(
                    &review.path.to_string_lossy(),
                    &review.baseline,
                    &review.current,
                    review.created,
                    review.deleted,
                ),
                None => String::new(),
            };
        }

        let mut out = String::new();
        for review in self.reviews.values() {
            let patch = build_unified_patch_for_texts(
                &review.path.to_string_lossy(),
                &review.baseline,
                &review.current,
                review.created,
                review.deleted,
            );
            if !patch.is_empty() {
                out.push_str(&patch);
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_and_keep_review_hunks_preserves_remaining_hunks() {
        let baseline = "line1\nline2\nline3\nline4\nline5\n";
        let current = "line1\nLINE_TWO\nline3\nLINE_FOUR\nline5\n";

        let hunks = compute_review_hunks(baseline, current);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].base_start, 1);
        assert_eq!(hunks[0].line(), 2);
        assert_eq!(hunks[0].base_lines, vec!["line2"]);
        assert_eq!(hunks[0].current_lines, vec!["LINE_TWO"]);
        assert_eq!(hunks[0].added_count(), 1);
        assert_eq!(hunks[0].removed_count(), 1);

        assert_eq!(hunks[1].base_start, 3);
        assert_eq!(hunks[1].line(), 4);
        assert_eq!(hunks[1].base_lines, vec!["line4"]);
        assert_eq!(hunks[1].current_lines, vec!["LINE_FOUR"]);

        let advanced_baseline = keep_review_hunk(baseline, &hunks[0]).expect("hunk 0 applies");
        assert_eq!(
            advanced_baseline,
            "line1\nLINE_TWO\nline3\nline4\nline5\n"
        );

        // Stale hunk 0 can no longer apply against the updated baseline.
        assert!(keep_review_hunk(&advanced_baseline, &hunks[0]).is_none());

        // Remaining hunk is still intact.
        let remaining = compute_review_hunks(&advanced_baseline, current);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0], hunks[1]);

        let final_baseline =
            keep_review_hunk(&advanced_baseline, &remaining[0]).expect("hunk 1 applies");
        assert_eq!(final_baseline, current);
        assert!(compute_review_hunks(&final_baseline, current).is_empty());
    }

    #[test]
    fn reject_review_hunk_reverts_only_target_and_deletes_created_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().to_path_buf();

        let modified_rel = PathBuf::from("src/example.rs");
        let modified_abs = cwd.join(&modified_rel);
        fs::create_dir_all(modified_abs.parent().unwrap()).unwrap();

        let baseline = "a\nb\nc\nd\ne\n".to_string();
        let edited = "a\nB\nc\nD\ne\n".to_string();
        fs::write(&modified_abs, &edited).unwrap();

        let created_rel = PathBuf::from("src/new_file.rs");
        let created_abs = cwd.join(&created_rel);
        let created_content = "pub fn fresh() {}\n".to_string();
        fs::write(&created_abs, &created_content).unwrap();

        let mut store = SessionCheckpointStore::new("test-reject", cwd.clone());
        store.record_file_edit(
            1,
            "edit two files",
            modified_rel.clone(),
            Some(baseline),
            Some(edited),
        );
        store.record_file_edit(
            1,
            "edit two files",
            created_rel.clone(),
            None,
            Some(created_content),
        );

        // Reject only hunk 0 ("B" -> "b"); hunk 1 ("D") must remain untouched on disk.
        assert!(store.reject_hunk(&cwd, &modified_rel, 0).expect("reject hunk 0"));
        assert_eq!(
            fs::read_to_string(&modified_abs).unwrap(),
            "a\nb\nc\nD\ne\n"
        );
        let remaining = store.reviews.get(&modified_rel).unwrap().hunks();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].current_lines, vec!["D"]);

        // Rejecting the single hunk of a newly created file deletes it from disk and clears its review.
        assert!(store.reject_hunk(&cwd, &created_rel, 0).expect("reject created"));
        assert!(!created_abs.exists());
        assert!(!store.reviews.contains_key(&created_rel));
    }

    #[test]
    fn restore_turn_across_three_turns_restores_before_state_and_records_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path().to_path_buf();

        let a_rel = PathBuf::from("a.txt");
        let b_rel = PathBuf::from("b.txt");
        let c_rel = PathBuf::from("sub/c.txt");

        let mut store = SessionCheckpointStore::new("test-restore", cwd.clone());

        // Turn 1: modify a.txt (v0 -> v1) and create c.txt (None -> c1).
        fs::write(cwd.join(&a_rel), "v1\n").unwrap();
        fs::create_dir_all(cwd.join("sub")).unwrap();
        fs::write(cwd.join(&c_rel), "c1\n").unwrap();
        store.record_file_edit(
            1,
            "turn 1",
            a_rel.clone(),
            Some("v0\n".to_string()),
            Some("v1\n".to_string()),
        );
        store.record_file_edit(
            1,
            "turn 1",
            c_rel.clone(),
            None,
            Some("c1\n".to_string()),
        );

        // Turn 2: modify a.txt again (v1 -> v2) and modify b.txt (b0 -> b1).
        fs::write(cwd.join(&a_rel), "v2\n").unwrap();
        fs::write(cwd.join(&b_rel), "b1\n").unwrap();
        store.record_file_edit(
            2,
            "turn 2",
            a_rel.clone(),
            Some("v1\n".to_string()),
            Some("v2\n".to_string()),
        );
        store.record_file_edit(
            2,
            "turn 2",
            b_rel.clone(),
            Some("b0\n".to_string()),
            Some("b1\n".to_string()),
        );

        // Turn 3: modify a.txt once more (v2 -> v3) and c.txt (c1 -> c2).
        fs::write(cwd.join(&a_rel), "v3\n").unwrap();
        fs::write(cwd.join(&c_rel), "c2\n").unwrap();
        store.record_file_edit(
            3,
            "turn 3",
            a_rel.clone(),
            Some("v2\n".to_string()),
            Some("v3\n".to_string()),
        );
        store.record_file_edit(
            3,
            "turn 3",
            c_rel.clone(),
            Some("c1\n".to_string()),
            Some("c2\n".to_string()),
        );

        assert!(store.has_checkpoint_for_turn(1));
        assert!(store.has_checkpoint_for_turn(2));
        assert!(store.has_checkpoint_for_turn(3));

        let preview = store.preview_restore_turn(1);
        assert_eq!(
            preview,
            vec![
                (a_rel.clone(), "Restore"),
                (b_rel.clone(), "Restore"),
                (c_rel.clone(), "Delete"),
            ]
        );

        let restored = store.restore_turn(&cwd, 1).expect("restore turn 1");
        assert_eq!(restored, vec![a_rel.clone(), b_rel.clone(), c_rel.clone()]);

        // Disk state matches pre-turn-1 snapshots.
        assert_eq!(fs::read_to_string(cwd.join(&a_rel)).unwrap(), "v0\n");
        assert_eq!(fs::read_to_string(cwd.join(&b_rel)).unwrap(), "b0\n");
        assert!(!cwd.join(&c_rel).exists());

        // Checkpoints >= 1 were dropped and reviews synced back to clean.
        assert!(store.checkpoints.is_empty());
        assert!(store.reviews.is_empty());

        // Safety backup captured live v3 / b1 / c2 contents before restoring.
        assert_eq!(store.discard_backups.len(), 1);
        let backup = &store.discard_backups[0];
        assert_eq!(
            backup.files.get(&a_rel).and_then(|s| s.before.as_deref()),
            Some("v3\n")
        );
        assert_eq!(
            backup.files.get(&b_rel).and_then(|s| s.before.as_deref()),
            Some("b1\n")
        );
        assert_eq!(
            backup.files.get(&c_rel).and_then(|s| s.before.as_deref()),
            Some("c2\n")
        );
    }

    #[test]
    fn to_unified_patch_emits_valid_headers_for_modified_created_and_deleted_files() {
        let mut store = SessionCheckpointStore::new("test-patch", PathBuf::from("/tmp/repo"));

        store.record_file_edit(
            1,
            "patch test",
            PathBuf::from("src/mod.rs"),
            Some("fn a() {}\nfn b() {}\n".to_string()),
            Some("fn a() {}\nfn b_updated() {}\n".to_string()),
        );
        store.record_file_edit(
            1,
            "patch test",
            PathBuf::from("src/added.rs"),
            None,
            Some("pub const X: usize = 1;\n".to_string()),
        );
        store.record_file_edit(
            1,
            "patch test",
            PathBuf::from("src/removed.rs"),
            Some("old_line_1\nold_line_2\n".to_string()),
            None,
        );

        let patch = store.to_unified_patch(None);

        // Modified file
        assert!(patch.contains("diff --git a/src/mod.rs b/src/mod.rs\n"));
        assert!(patch.contains("--- a/src/mod.rs\n+++ b/src/mod.rs\n"));
        assert!(patch.contains("@@ -1,2 +1,2 @@\n"));
        assert!(patch.contains(" fn a() {}\n-fn b() {}\n+fn b_updated() {}\n"));

        // Created file
        assert!(patch.contains("diff --git a/src/added.rs b/src/added.rs\n"));
        assert!(patch.contains("new file mode 100644\n--- /dev/null\n+++ b/src/added.rs\n"));
        assert!(patch.contains("@@ -0,0 +1,1 @@\n+pub const X: usize = 1;\n"));

        // Deleted file
        assert!(patch.contains("diff --git a/src/removed.rs b/src/removed.rs\n"));
        assert!(patch.contains("deleted file mode 100644\n--- a/src/removed.rs\n+++ /dev/null\n"));
        assert!(patch.contains("@@ -1,2 +0,0 @@\n-old_line_1\n-old_line_2\n"));

        // Single-file patch filter
        let single = store.to_unified_patch(Some(Path::new("src/added.rs")));
        assert!(single.contains("src/added.rs"));
        assert!(!single.contains("src/mod.rs"));
        assert!(!single.contains("src/removed.rs"));
    }
}
