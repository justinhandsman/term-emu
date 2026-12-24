//! Pure GPUI-free LGTM-inspired Git word-diff, minimap, and GitHub CLI (`gh`) PR engine.
//!
//! Integrates directly with [`crate::git_ops::DiffFile`] and [`crate::git_ops::DiffLine`]
//! so UI panes can render side-by-side split diffs with intra-line word highlights,
//! bird's-eye minimap bands, and live GitHub PR diffs/comments/reviews without blocking
//! or invoking a shell.

use crate::git_ops::{DiffFile, DiffLine, DiffLineKind, parse_unified_diff};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

/// Maximum tokens per side evaluated by the O(N*M) LCS word-diff matrix after
/// stripping common prefix and suffix tokens. Lines exceeding this cap fall back
/// to highlighting the single differing span in O(N) time.
pub const MAX_WORD_DIFF_TOKENS: usize = 512;

/// Maximum stdout bytes captured from a `gh` CLI subprocess (8 MiB).
pub const MAX_GH_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

const MAX_GH_STDERR_BYTES: usize = 64 * 1024;

// ============================================================================
// Word-Level Intra-Line Diff
// ============================================================================

/// A contiguous run of text within a diff line annotated with whether it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordDiffSegment {
    pub text: String,
    pub changed: bool,
}

/// One side (left/old or right/new) of a side-by-side [`SplitDiffRow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDiffCell {
    pub kind: DiffLineKind,
    pub line_number: Option<u32>,
    pub text: String,
    pub segments: Vec<WordDiffSegment>,
    pub source_index: usize,
}

/// An aligned side-by-side diff row produced by [`pair_split_diff_rows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDiffRow {
    pub left: Option<SplitDiffCell>,
    pub right: Option<SplitDiffCell>,
}

impl SplitDiffRow {
    /// Returns `true` when this row represents a full-width hunk header or meta line.
    pub fn is_full_width(&self) -> bool {
        self.right.is_none()
            && self
                .left
                .as_ref()
                .is_some_and(|cell| matches!(cell.kind, DiffLineKind::HunkHeader | DiffLineKind::Meta))
    }
}

/// Computes an intra-line word-level diff between `old_line` and `new_line`.
///
/// Tokenizes into word runs (alphanumeric + `_`), whitespace runs, and individual
/// punctuation/symbol characters (UTF-8 safe). Trims common prefix/suffix tokens first
/// and caps the LCS table at [`MAX_WORD_DIFF_TOKENS`] per side so huge minified lines
/// degrade cleanly in O(N) time without memory blowup.
pub fn compute_word_diff(
    old_line: &str,
    new_line: &str,
) -> (Vec<WordDiffSegment>, Vec<WordDiffSegment>) {
    if old_line == new_line {
        if old_line.is_empty() {
            return (Vec::new(), Vec::new());
        }
        return (
            vec![WordDiffSegment {
                text: old_line.to_string(),
                changed: false,
            }],
            vec![WordDiffSegment {
                text: new_line.to_string(),
                changed: false,
            }],
        );
    }

    if old_line.is_empty() {
        return (
            Vec::new(),
            vec![WordDiffSegment {
                text: new_line.to_string(),
                changed: true,
            }],
        );
    }

    if new_line.is_empty() {
        return (
            vec![WordDiffSegment {
                text: old_line.to_string(),
                changed: true,
            }],
            Vec::new(),
        );
    }

    let old_tokens = tokenize_diff_line(old_line);
    let new_tokens = tokenize_diff_line(new_line);

    // Strip common prefix tokens in O(N).
    let mut prefix = 0usize;
    let min_len = old_tokens.len().min(new_tokens.len());
    while prefix < min_len && old_tokens[prefix] == new_tokens[prefix] {
        prefix += 1;
    }

    // Strip common suffix tokens in O(N).
    let mut suffix = 0usize;
    let rem_old = old_tokens.len().saturating_sub(prefix);
    let rem_new = new_tokens.len().saturating_sub(prefix);
    let max_suffix = rem_old.min(rem_new);
    while suffix < max_suffix
        && old_tokens[old_tokens.len() - 1 - suffix] == new_tokens[new_tokens.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid_end = old_tokens.len().saturating_sub(suffix);
    let new_mid_end = new_tokens.len().saturating_sub(suffix);
    let old_mid = &old_tokens[prefix..old_mid_end];
    let new_mid = &new_tokens[prefix..new_mid_end];

    let mut old_segs: Vec<WordDiffSegment> = Vec::new();
    let mut new_segs: Vec<WordDiffSegment> = Vec::new();

    for tok in &old_tokens[..prefix] {
        push_word_segment(&mut old_segs, tok, false);
    }
    for tok in &new_tokens[..prefix] {
        push_word_segment(&mut new_segs, tok, false);
    }

    if old_mid.len() > MAX_WORD_DIFF_TOKENS || new_mid.len() > MAX_WORD_DIFF_TOKENS {
        for tok in old_mid {
            push_word_segment(&mut old_segs, tok, true);
        }
        for tok in new_mid {
            push_word_segment(&mut new_segs, tok, true);
        }
    } else if !old_mid.is_empty() || !new_mid.is_empty() {
        let (old_matched, new_matched) = compute_lcs_matches(old_mid, new_mid);
        for (tok, matched) in old_mid.iter().zip(old_matched) {
            push_word_segment(&mut old_segs, tok, !matched);
        }
        for (tok, matched) in new_mid.iter().zip(new_matched) {
            push_word_segment(&mut new_segs, tok, !matched);
        }
    }

    for tok in &old_tokens[old_mid_end..] {
        push_word_segment(&mut old_segs, tok, false);
    }
    for tok in &new_tokens[new_mid_end..] {
        push_word_segment(&mut new_segs, tok, false);
    }

    (old_segs, new_segs)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenClass {
    Word,
    Whitespace,
    Punct,
}

fn classify_char(ch: char) -> TokenClass {
    if ch.is_alphanumeric() || ch == '_' {
        TokenClass::Word
    } else if ch.is_whitespace() {
        TokenClass::Whitespace
    } else {
        TokenClass::Punct
    }
}

fn tokenize_diff_line(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut iter = line.char_indices().peekable();

    while let Some((start_byte, ch)) = iter.next() {
        let class = classify_char(ch);
        if class == TokenClass::Punct {
            let end_byte = start_byte + ch.len_utf8();
            tokens.push(&line[start_byte..end_byte]);
            continue;
        }
        let mut end_byte = start_byte + ch.len_utf8();
        while let Some(&(next_byte, next_ch)) = iter.peek() {
            if classify_char(next_ch) == class {
                end_byte = next_byte + next_ch.len_utf8();
                let _ = iter.next();
            } else {
                break;
            }
        }
        tokens.push(&line[start_byte..end_byte]);
    }

    tokens
}

fn push_word_segment(segments: &mut Vec<WordDiffSegment>, text: &str, changed: bool) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = segments.last_mut()
        && last.changed == changed
    {
        last.text.push_str(text);
        return;
    }
    segments.push(WordDiffSegment {
        text: text.to_string(),
        changed,
    });
}

fn compute_lcs_matches(old_tokens: &[&str], new_tokens: &[&str]) -> (Vec<bool>, Vec<bool>) {
    let n = old_tokens.len();
    let m = new_tokens.len();
    let mut old_matched = vec![false; n];
    let mut new_matched = vec![false; m];
    if n == 0 || m == 0 {
        return (old_matched, new_matched);
    }

    let stride = m + 1;
    let mut dp = vec![0u16; (n + 1) * stride];

    for i in (0..n).rev() {
        let row_offset = i * stride;
        let next_row_offset = (i + 1) * stride;
        for j in (0..m).rev() {
            let val = if old_tokens[i] == new_tokens[j] {
                dp[next_row_offset + j + 1].saturating_add(1)
            } else {
                dp[next_row_offset + j].max(dp[row_offset + j + 1])
            };
            dp[row_offset + j] = val;
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < n && j < m {
        if old_tokens[i] == new_tokens[j] {
            old_matched[i] = true;
            new_matched[j] = true;
            i += 1;
            j += 1;
        } else if dp[(i + 1) * stride + j] >= dp[i * stride + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }

    (old_matched, new_matched)
}

fn unchanged_segments(text: &str) -> Vec<WordDiffSegment> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![WordDiffSegment {
            text: text.to_string(),
            changed: false,
        }]
    }
}

/// Aligns unified [`DiffLine`] entries into side-by-side [`SplitDiffRow`] entries,
/// precomputing word-level intra-line diff segments whenever a contiguous block of
/// `Removed` lines is immediately followed by `Added` lines.
pub fn pair_split_diff_rows(lines: &[DiffLine]) -> Vec<SplitDiffRow> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut i = 0usize;

    while i < lines.len() {
        match lines[i].kind {
            DiffLineKind::Removed => {
                let rem_start = i;
                while i < lines.len() && lines[i].kind == DiffLineKind::Removed {
                    i += 1;
                }
                let rem_end = i;

                let add_start = i;
                while i < lines.len() && lines[i].kind == DiffLineKind::Added {
                    i += 1;
                }
                let add_end = i;

                let rem_count = rem_end - rem_start;
                let add_count = add_end - add_start;
                let max_count = rem_count.max(add_count);

                for offset in 0..max_count {
                    let rem = (offset < rem_count).then_some(rem_start + offset);
                    let add = (offset < add_count).then_some(add_start + offset);

                    match (rem, add) {
                        (Some(r_idx), Some(a_idx)) => {
                            let r_line = &lines[r_idx];
                            let a_line = &lines[a_idx];
                            let (old_segs, new_segs) =
                                compute_word_diff(&r_line.text, &a_line.text);
                            rows.push(SplitDiffRow {
                                left: Some(SplitDiffCell {
                                    kind: DiffLineKind::Removed,
                                    line_number: r_line.old_line,
                                    text: r_line.text.clone(),
                                    segments: old_segs,
                                    source_index: r_idx,
                                }),
                                right: Some(SplitDiffCell {
                                    kind: DiffLineKind::Added,
                                    line_number: a_line.new_line,
                                    text: a_line.text.clone(),
                                    segments: new_segs,
                                    source_index: a_idx,
                                }),
                            });
                        }
                        (Some(r_idx), None) => {
                            let r_line = &lines[r_idx];
                            rows.push(SplitDiffRow {
                                left: Some(SplitDiffCell {
                                    kind: DiffLineKind::Removed,
                                    line_number: r_line.old_line,
                                    text: r_line.text.clone(),
                                    segments: unchanged_segments(&r_line.text),
                                    source_index: r_idx,
                                }),
                                right: None,
                            });
                        }
                        (None, Some(a_idx)) => {
                            let a_line = &lines[a_idx];
                            rows.push(SplitDiffRow {
                                left: None,
                                right: Some(SplitDiffCell {
                                    kind: DiffLineKind::Added,
                                    line_number: a_line.new_line,
                                    text: a_line.text.clone(),
                                    segments: unchanged_segments(&a_line.text),
                                    source_index: a_idx,
                                }),
                            });
                        }
                        (None, None) => {}
                    }
                }
            }
            DiffLineKind::Added => {
                let line = &lines[i];
                rows.push(SplitDiffRow {
                    left: None,
                    right: Some(SplitDiffCell {
                        kind: DiffLineKind::Added,
                        line_number: line.new_line,
                        text: line.text.clone(),
                        segments: unchanged_segments(&line.text),
                        source_index: i,
                    }),
                });
                i += 1;
            }
            DiffLineKind::Context => {
                let line = &lines[i];
                let segs = unchanged_segments(&line.text);
                rows.push(SplitDiffRow {
                    left: Some(SplitDiffCell {
                        kind: DiffLineKind::Context,
                        line_number: line.old_line,
                        text: line.text.clone(),
                        segments: segs.clone(),
                        source_index: i,
                    }),
                    right: Some(SplitDiffCell {
                        kind: DiffLineKind::Context,
                        line_number: line.new_line,
                        text: line.text.clone(),
                        segments: segs,
                        source_index: i,
                    }),
                });
                i += 1;
            }
            DiffLineKind::HunkHeader | DiffLineKind::Meta => {
                let line = &lines[i];
                rows.push(SplitDiffRow {
                    left: Some(SplitDiffCell {
                        kind: line.kind,
                        line_number: None,
                        text: line.text.clone(),
                        segments: unchanged_segments(&line.text),
                        source_index: i,
                    }),
                    right: None,
                });
                i += 1;
            }
        }
    }

    rows
}

// ============================================================================
// Diff Minimap Model
// ============================================================================

/// Visual classification of a downsampled diff minimap band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinimapBandKind {
    Context,
    Added,
    Removed,
    Modified,
    HunkHeader,
}

/// A normalized vertical band on the diff bird's-eye minimap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinimapBand {
    pub start_fraction: f32,
    pub height_fraction: f32,
    pub kind: MinimapBandKind,
    pub line_index: usize,
}

/// Downsamples `lines` into at most `max_buckets` crisp, merged [`MinimapBand`] entries
/// tiling `[0.0, 1.0]` for bird's-eye diff navigation.
pub fn build_diff_minimap(lines: &[DiffLine], max_buckets: usize) -> Vec<MinimapBand> {
    let total = lines.len();
    if total == 0 || max_buckets == 0 {
        return Vec::new();
    }

    let bucket_count = total.min(max_buckets);
    let mut raw_bands: Vec<MinimapBand> = Vec::with_capacity(bucket_count);

    for b in 0..bucket_count {
        let start_idx = ((b as u128 * total as u128) / bucket_count as u128) as usize;
        let end_idx = ((((b as u128 + 1) * total as u128) / bucket_count as u128) as usize)
            .max(start_idx + 1)
            .min(total);

        let mut has_added = false;
        let mut has_removed = false;
        let mut has_hunk = false;
        let mut first_change_idx: Option<usize> = None;

        for (offset, line) in lines[start_idx..end_idx].iter().enumerate() {
            match line.kind {
                DiffLineKind::Added => {
                    has_added = true;
                    if first_change_idx.is_none() {
                        first_change_idx = Some(start_idx + offset);
                    }
                }
                DiffLineKind::Removed => {
                    has_removed = true;
                    if first_change_idx.is_none() {
                        first_change_idx = Some(start_idx + offset);
                    }
                }
                DiffLineKind::HunkHeader => {
                    has_hunk = true;
                }
                DiffLineKind::Context | DiffLineKind::Meta => {}
            }
        }

        let kind = if has_added && has_removed {
            MinimapBandKind::Modified
        } else if has_added {
            MinimapBandKind::Added
        } else if has_removed {
            MinimapBandKind::Removed
        } else if has_hunk {
            MinimapBandKind::HunkHeader
        } else {
            MinimapBandKind::Context
        };

        let start_fraction = b as f32 / bucket_count as f32;
        let end_fraction = (b + 1) as f32 / bucket_count as f32;
        let height_fraction = (end_fraction - start_fraction).max(0.0);
        let line_index = first_change_idx.unwrap_or(start_idx);

        if let Some(last) = raw_bands.last_mut()
            && last.kind == kind
        {
            last.height_fraction = (end_fraction - last.start_fraction).max(0.0);
        } else {
            raw_bands.push(MinimapBand {
                start_fraction,
                height_fraction,
                kind,
                line_index,
            });
        }
    }

    raw_bands
}

// ============================================================================
// GitHub CLI (`gh`) Integration
// ============================================================================

/// Summary metadata for an open GitHub pull request returned by [`list_github_prs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubPrSummary {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub is_draft: bool,
    pub head_ref: String,
    pub base_ref: String,
    pub additions: usize,
    pub deletions: usize,
    pub changed_files: usize,
    pub url: String,
    pub updated_at: String,
}

/// An inline review comment on a GitHub pull request diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubPrComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub path: String,
    pub line: Option<u32>,
    pub side: String,
    pub created_at: String,
}

/// Review verdict submitted via [`submit_github_pr_review`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GithubReviewAction {
    Approve,
    RequestChanges,
    Comment,
}

impl GithubReviewAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Approve => "Approve",
            Self::RequestChanges => "Request Changes",
            Self::Comment => "Comment",
        }
    }

    fn gh_flag(self) -> &'static str {
        match self {
            Self::Approve => "--approve",
            Self::RequestChanges => "--request-changes",
            Self::Comment => "--comment",
        }
    }
}

/// Resolves the `gh` executable across `PATH`, `/opt/homebrew/bin`, `/usr/local/bin`, and `/usr/bin`.
pub fn resolve_gh_cli_binary() -> Option<PathBuf> {
    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_os) = env::var_os("PATH") {
        candidate_dirs.extend(env::split_paths(&path_os));
    }
    for standard in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let p = PathBuf::from(standard);
        if !candidate_dirs.contains(&p) {
            candidate_dirs.push(p);
        }
    }
    for dir in candidate_dirs {
        let full = dir.join("gh");
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
}

/// Returns `true` if the GitHub CLI (`gh`) binary is available on this machine.
pub fn is_gh_cli_available() -> bool {
    resolve_gh_cli_binary().is_some()
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

fn run_gh_command(
    repo_root: &Path,
    args: &[String],
    max_output_bytes: usize,
) -> Result<String, String> {
    if !repo_root.is_dir() {
        return Err(format!(
            "Repository directory does not exist: {}",
            repo_root.display()
        ));
    }
    let Some(gh_bin) = resolve_gh_cli_binary() else {
        return Err(
            "GitHub CLI ('gh') was not found in PATH, /opt/homebrew/bin, or /usr/local/bin. \
             Install it via `brew install gh` and authenticate with `gh auth login`."
                .to_string(),
        );
    };

    let mut child = Command::new(&gh_bin)
        .current_dir(repo_root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Failed to spawn '{}': {err}", gh_bin.display()))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || -> Vec<u8> {
        let Some(mut reader) = stdout_pipe else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = max_output_bytes.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let stderr_handle = thread::spawn(move || -> String {
        let Some(mut reader) = stderr_pipe else {
            return String::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_GH_STDERR_BYTES.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let status = child
        .wait()
        .map_err(|err| format!("Failed waiting for '{}': {err}", gh_bin.display()))?;

    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let detail = if !stderr_text.trim().is_empty() {
            stderr_text.trim().to_string()
        } else {
            let stdout_str = String::from_utf8_lossy(&stdout_bytes);
            if !stdout_str.trim().is_empty() {
                stdout_str.trim().to_string()
            } else {
                format!("gh exited with status {:?}", status.code())
            }
        };
        return Err(format_actionable_gh_error(&detail));
    }

    Ok(String::from_utf8_lossy(&stdout_bytes).into_owned())
}

fn format_actionable_gh_error(detail: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("gh auth login")
        || lower.contains("not logged into")
        || lower.contains("to get started with github cli")
        || lower.contains("http 401")
    {
        return format!("GitHub CLI is not authenticated. Run `gh auth login`. ({detail})");
    }
    if lower.contains("not a git repository")
        || lower.contains("no git remotes")
        || lower.contains("none of the git remotes")
    {
        return format!("Current directory is not linked to a GitHub repository. ({detail})");
    }
    detail.to_string()
}

fn validate_pr_number(pr_number: u64) -> Result<(), String> {
    if pr_number == 0 {
        return Err("Pull request number must be greater than 0.".to_string());
    }
    Ok(())
}

fn validate_pr_file_path(path: &str) -> Result<&str, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Comment file path cannot be empty.".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("Comment file path cannot start with '-'.".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Comment file path cannot contain control characters.".to_string());
    }
    if Path::new(trimmed)
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err("Comment file path must be a relative repository path without '..'.".to_string());
    }
    Ok(trimmed)
}

fn validate_commit_sha(sha: &str) -> Result<&str, String> {
    let trimmed = sha.trim();
    if trimmed.len() < 7 || trimmed.len() > 64 {
        return Err("Commit SHA must be between 7 and 64 hexadecimal characters.".to_string());
    }
    if trimmed.starts_with('-') || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Commit SHA must contain only hexadecimal characters.".to_string());
    }
    Ok(trimmed)
}

fn validate_diff_side(side: &str) -> Result<&'static str, String> {
    let trimmed = side.trim();
    if trimmed.eq_ignore_ascii_case("RIGHT") {
        Ok("RIGHT")
    } else if trimmed.eq_ignore_ascii_case("LEFT") {
        Ok("LEFT")
    } else {
        Err(format!(
            "Invalid diff side '{trimmed}'. Expected 'RIGHT' or 'LEFT'."
        ))
    }
}

fn validate_comment_body(body: &str, allow_empty: bool) -> Result<&str, String> {
    if body.contains('\0') {
        return Err("Comment body cannot contain NUL characters.".to_string());
    }
    let trimmed = body.trim();
    if !allow_empty && trimmed.is_empty() {
        return Err("Comment body cannot be empty.".to_string());
    }
    Ok(trimmed)
}

/// Parses JSON output from `gh pr list --json ...` into [`GithubPrSummary`] records.
pub fn parse_github_pr_summaries_json(raw: &str) -> Result<Vec<GithubPrSummary>, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|err| format!("Failed to parse gh pr list JSON: {err}"))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| "Expected JSON array from `gh pr list`.".to_string())?;

    let mut prs = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(number) = obj.get("number").and_then(Value::as_u64) else {
            continue;
        };
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let author = obj
            .get("author")
            .and_then(|a| {
                a.as_str()
                    .or_else(|| a.get("login").and_then(Value::as_str))
                    .or_else(|| a.get("name").and_then(Value::as_str))
            })
            .unwrap_or("unknown")
            .trim()
            .to_string();
        let state = obj
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("OPEN")
            .trim()
            .to_string();
        let is_draft = obj
            .get("isDraft")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let head_ref = obj
            .get("headRefName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let base_ref = obj
            .get("baseRefName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let additions = obj
            .get("additions")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let deletions = obj
            .get("deletions")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let changed_files = obj
            .get("changedFiles")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let updated_at = obj
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        prs.push(GithubPrSummary {
            number,
            title,
            author,
            state,
            is_draft,
            head_ref,
            base_ref,
            additions,
            deletions,
            changed_files,
            url,
            updated_at,
        });
    }

    Ok(prs)
}

/// Parses JSON output from `gh api repos/{owner}/{repo}/pulls/<num>/comments`
/// (supporting both single JSON arrays and concatenated paginated arrays).
pub fn parse_github_pr_comments_json(raw: &str) -> Result<Vec<GithubPrComment>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut comments = Vec::new();
    let stream = serde_json::Deserializer::from_str(trimmed).into_iter::<Vec<Value>>();
    let mut parsed_any = false;

    for page in stream {
        let arr = page.map_err(|err| format!("Failed to parse gh PR comments JSON: {err}"))?;
        parsed_any = true;
        for entry in arr {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let Some(id) = obj.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let author = obj
                .get("user")
                .and_then(|u| {
                    u.as_str()
                        .or_else(|| u.get("login").and_then(Value::as_str))
                        .or_else(|| u.get("name").and_then(Value::as_str))
                })
                .or_else(|| obj.get("author").and_then(Value::as_str))
                .unwrap_or("unknown")
                .trim()
                .to_string();
            let body = obj
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let path = obj
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let line = obj
                .get("line")
                .and_then(Value::as_u64)
                .or_else(|| obj.get("original_line").and_then(Value::as_u64))
                .and_then(|n| u32::try_from(n).ok());
            let side = obj
                .get("side")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| s == "LEFT" || s == "RIGHT")
                .unwrap_or_else(|| "RIGHT".to_string());
            let created_at = obj
                .get("created_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();

            comments.push(GithubPrComment {
                id,
                author,
                body,
                path,
                line,
                side,
                created_at,
            });
        }
    }

    if !parsed_any {
        return Err("Expected JSON array from GitHub PR comments API.".to_string());
    }

    Ok(comments)
}

/// Lists up to 40 open pull requests for the repository at `repo_root` via `gh pr list`.
pub fn list_github_prs(repo_root: &Path) -> Result<Vec<GithubPrSummary>, String> {
    let args = vec![
        "pr".to_string(),
        "list".to_string(),
        "--limit".to_string(),
        "40".to_string(),
        "--state".to_string(),
        "open".to_string(),
        "--json".to_string(),
        "number,title,author,state,isDraft,headRefName,baseRefName,additions,deletions,changedFiles,url,updatedAt".to_string(),
    ];
    let stdout = run_gh_command(repo_root, &args, MAX_GH_OUTPUT_BYTES)?;
    parse_github_pr_summaries_json(&stdout)
}

/// Fetches the unified diff for pull request `pr_number` via `gh pr diff` and parses it
/// into structured [`DiffFile`] entries using [`crate::git_ops::parse_unified_diff`].
pub fn fetch_github_pr_diff(repo_root: &Path, pr_number: u64) -> Result<Vec<DiffFile>, String> {
    validate_pr_number(pr_number)?;
    let args = vec![
        "pr".to_string(),
        "diff".to_string(),
        pr_number.to_string(),
        "--color=never".to_string(),
    ];
    let stdout = run_gh_command(repo_root, &args, MAX_GH_OUTPUT_BYTES)?;
    Ok(parse_unified_diff(&stdout, &HashMap::new()))
}

/// Fetches inline review comments for pull request `pr_number` via `gh api`.
pub fn fetch_github_pr_comments(
    repo_root: &Path,
    pr_number: u64,
) -> Result<Vec<GithubPrComment>, String> {
    validate_pr_number(pr_number)?;
    let endpoint = format!("repos/{{owner}}/{{repo}}/pulls/{pr_number}/comments?per_page=100");
    let args = vec!["api".to_string(), endpoint];
    let stdout = run_gh_command(repo_root, &args, MAX_GH_OUTPUT_BYTES)?;
    parse_github_pr_comments_json(&stdout)
}

fn fetch_pr_head_sha(repo_root: &Path, pr_number: u64) -> Result<String, String> {
    let args = vec![
        "pr".to_string(),
        "view".to_string(),
        pr_number.to_string(),
        "--json".to_string(),
        "headRefOid".to_string(),
    ];
    let stdout = run_gh_command(repo_root, &args, 64 * 1024)?;
    let parsed: Value = serde_json::from_str(&stdout)
        .map_err(|err| format!("Failed to parse PR headRefOid JSON: {err}"))?;
    let sha = parsed
        .get("headRefOid")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub PR view response did not include 'headRefOid'.".to_string())?;
    Ok(validate_commit_sha(sha)?.to_string())
}

/// Posts an inline diff review comment on pull request `pr_number` via `gh api`.
///
/// If `commit_id` is `None`, automatically resolves the PR's current `headRefOid`.
pub fn post_github_pr_inline_comment(
    repo_root: &Path,
    pr_number: u64,
    commit_id: Option<&str>,
    path: &str,
    line: u32,
    side: &str,
    body: &str,
) -> Result<(), String> {
    validate_pr_number(pr_number)?;
    if line == 0 {
        return Err("Comment line number must be greater than 0.".to_string());
    }
    let clean_path = validate_pr_file_path(path)?;
    let clean_side = validate_diff_side(side)?;
    let clean_body = validate_comment_body(body, false)?;

    let resolved_sha = match commit_id {
        Some(sha) => validate_commit_sha(sha)?.to_string(),
        None => fetch_pr_head_sha(repo_root, pr_number)?,
    };

    let endpoint = format!("repos/{{owner}}/{{repo}}/pulls/{pr_number}/comments");
    let args = vec![
        "api".to_string(),
        "--method".to_string(),
        "POST".to_string(),
        endpoint,
        "-f".to_string(),
        format!("commit_id={resolved_sha}"),
        "-f".to_string(),
        format!("path={clean_path}"),
        "-F".to_string(),
        format!("line={line}"),
        "-f".to_string(),
        format!("side={clean_side}"),
        "-f".to_string(),
        format!("body={clean_body}"),
    ];

    let _ = run_gh_command(repo_root, &args, 256 * 1024)?;
    Ok(())
}

/// Submits a pull request review (`Approve`, `RequestChanges`, or `Comment`) via `gh pr review`.
pub fn submit_github_pr_review(
    repo_root: &Path,
    pr_number: u64,
    action: GithubReviewAction,
    body: &str,
) -> Result<(), String> {
    validate_pr_number(pr_number)?;
    let allow_empty = action == GithubReviewAction::Approve;
    let clean_body = validate_comment_body(body, allow_empty)?;

    let mut args = vec![
        "pr".to_string(),
        "review".to_string(),
        pr_number.to_string(),
        action.gh_flag().to_string(),
    ];
    if !clean_body.is_empty() {
        args.push(format!("--body={clean_body}"));
    }

    let _ = run_gh_command(repo_root, &args, 256 * 1024)?;
    Ok(())
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_diff_highlights_exact_changed_tokens_and_coalesces_runs() {
        let (old_segs, new_segs) = compute_word_diff(
            "let timeout_ms = 500; // old comment",
            "let timeout_ms = 1200; // new comment",
        );

        assert_eq!(
            old_segs,
            vec![
                WordDiffSegment {
                    text: "let timeout_ms = ".to_string(),
                    changed: false,
                },
                WordDiffSegment {
                    text: "500".to_string(),
                    changed: true,
                },
                WordDiffSegment {
                    text: "; // ".to_string(),
                    changed: false,
                },
                WordDiffSegment {
                    text: "old".to_string(),
                    changed: true,
                },
                WordDiffSegment {
                    text: " comment".to_string(),
                    changed: false,
                },
            ]
        );
        assert_eq!(
            new_segs,
            vec![
                WordDiffSegment {
                    text: "let timeout_ms = ".to_string(),
                    changed: false,
                },
                WordDiffSegment {
                    text: "1200".to_string(),
                    changed: true,
                },
                WordDiffSegment {
                    text: "; // ".to_string(),
                    changed: false,
                },
                WordDiffSegment {
                    text: "new".to_string(),
                    changed: true,
                },
                WordDiffSegment {
                    text: " comment".to_string(),
                    changed: false,
                },
            ]
        );
    }

    #[test]
    fn word_diff_handles_unicode_and_identical_and_empty_lines() {
        let (o1, n1) = compute_word_diff("", "");
        assert!(o1.is_empty() && n1.is_empty());

        let (o2, n2) = compute_word_diff("café 🚀 alpha", "café 🎉 alpha");
        assert_eq!(
            o2.iter().map(|s| s.text.as_str()).collect::<String>(),
            "café 🚀 alpha"
        );
        assert_eq!(
            n2.iter().map(|s| s.text.as_str()).collect::<String>(),
            "café 🎉 alpha"
        );
        assert!(o2.iter().any(|s| s.changed && s.text == "🚀"));
        assert!(n2.iter().any(|s| s.changed && s.text == "🎉"));

        let (o3, n3) = compute_word_diff("same line", "same line");
        assert_eq!(o3.len(), 1);
        assert!(!o3[0].changed);
        assert_eq!(o3, n3);
    }

    #[test]
    fn word_diff_caps_very_long_lines_safely_without_blowup() {
        let old_tokens: Vec<String> = (0..700).map(|i| format!("old_tok_{i}")).collect();
        let new_tokens: Vec<String> = (0..700).map(|i| format!("new_tok_{i}")).collect();
        let old_line = format!("prefix {} suffix", old_tokens.join(" "));
        let new_line = format!("prefix {} suffix", new_tokens.join(" "));

        let (old_segs, new_segs) = compute_word_diff(&old_line, &new_line);

        // Prefix and suffix remain unchanged; huge middle falls back to single changed span.
        assert_eq!(old_segs.len(), 3);
        assert!(!old_segs[0].changed);
        assert!(old_segs[0].text.starts_with("prefix "));
        assert!(old_segs[1].changed);
        assert!(!old_segs[2].changed);
        assert!(old_segs[2].text.ends_with(" suffix"));

        assert_eq!(new_segs.len(), 3);
        assert!(!new_segs[0].changed);
        assert!(new_segs[1].changed);
        assert!(!new_segs[2].changed);
    }

    #[test]
    fn split_diff_pairing_aligns_removed_added_blocks_with_word_highlights() {
        let lines = vec![
            DiffLine {
                kind: DiffLineKind::HunkHeader,
                old_line: None,
                new_line: None,
                text: "@@ -1,3 +1,4 @@".to_string(),
            },
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(1),
                new_line: Some(1),
                text: "fn main() {".to_string(),
            },
            DiffLine {
                kind: DiffLineKind::Removed,
                old_line: Some(2),
                new_line: None,
                text: "    let x = 1;".to_string(),
            },
            DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(2),
                text: "    let x = 42;".to_string(),
            },
            DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(3),
                text: "    println!(\"{x}\");".to_string(),
            },
            DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(3),
                new_line: Some(4),
                text: "}".to_string(),
            },
        ];

        let rows = pair_split_diff_rows(&lines);
        assert_eq!(rows.len(), 5);
        assert!(rows[0].is_full_width());
        assert!(rows[1].left.is_some() && rows[1].right.is_some());

        // Row 2 pairs line 2 removed vs line 2 added with word diffs.
        let left_mod = rows[2].left.as_ref().expect("left modified cell");
        let right_mod = rows[2].right.as_ref().expect("right modified cell");
        assert_eq!(left_mod.line_number, Some(2));
        assert_eq!(right_mod.line_number, Some(2));
        assert!(left_mod.segments.iter().any(|s| s.changed && s.text == "1"));
        assert!(right_mod.segments.iter().any(|s| s.changed && s.text == "42"));

        // Row 3 has unpaired extra added line on the right only.
        assert!(rows[3].left.is_none());
        let right_extra = rows[3].right.as_ref().expect("right added cell");
        assert_eq!(right_extra.line_number, Some(3));
    }

    #[test]
    fn diff_minimap_downsamples_and_classifies_bands() {
        assert!(build_diff_minimap(&[], 32).is_empty());

        let mut lines = Vec::new();
        lines.push(DiffLine {
            kind: DiffLineKind::HunkHeader,
            old_line: None,
            new_line: None,
            text: "@@ -1,100 +1,100 @@".to_string(),
        });
        for i in 0..40 {
            lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(i),
                new_line: Some(i),
                text: "ctx".to_string(),
            });
        }
        for i in 0..10 {
            lines.push(DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(40 + i),
                text: "added".to_string(),
            });
        }
        lines.push(DiffLine {
            kind: DiffLineKind::Removed,
            old_line: Some(50),
            new_line: None,
            text: "removed".to_string(),
        });
        lines.push(DiffLine {
            kind: DiffLineKind::Added,
            old_line: None,
            new_line: Some(50),
            text: "replaced".to_string(),
        });
        for i in 0..47 {
            lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(51 + i),
                new_line: Some(51 + i),
                text: "ctx".to_string(),
            });
        }

        let bands = build_diff_minimap(&lines, 20);
        assert!(!bands.is_empty());
        assert!(bands.len() <= 20);
        assert!(bands.iter().any(|b| b.kind == MinimapBandKind::Added));
        assert!(bands.iter().any(|b| b.kind == MinimapBandKind::Modified));
        assert!(bands.iter().any(|b| b.kind == MinimapBandKind::Context));

        // Bands tile [0.0, 1.0] smoothly.
        let total_height: f32 = bands.iter().map(|b| b.height_fraction).sum();
        assert!((total_height - 1.0).abs() < 1e-4);
    }

    #[test]
    fn parse_github_pr_summaries_and_comments_json() {
        let prs_json = r#"[
            {
                "number": 42,
                "title": "Add LGTM split diff engine",
                "author": { "login": "justin" },
                "state": "OPEN",
                "isDraft": false,
                "headRefName": "feat/lgtm-diff",
                "baseRefName": "main",
                "additions": 320,
                "deletions": 45,
                "changedFiles": 4,
                "url": "https://github.com/acme/term-emu/pull/42",
                "updatedAt": "2026-12-08T01:00:00Z"
            },
            {
                "number": 43,
                "title": "WIP: Glim viewer",
                "author": { "login": "alice" },
                "state": "OPEN",
                "isDraft": true,
                "headRefName": "feat/glim",
                "baseRefName": "main",
                "additions": 10,
                "deletions": 0,
                "changedFiles": 1,
                "url": "https://github.com/acme/term-emu/pull/43",
                "updatedAt": "2026-12-08T02:00:00Z"
            }
        ]"#;

        let prs = parse_github_pr_summaries_json(prs_json).expect("parse PRs");
        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].number, 42);
        assert_eq!(prs[0].author, "justin");
        assert!(!prs[0].is_draft);
        assert_eq!(prs[0].head_ref, "feat/lgtm-diff");
        assert_eq!(prs[0].base_ref, "main");
        assert_eq!(prs[0].additions, 320);
        assert_eq!(prs[0].deletions, 45);
        assert_eq!(prs[0].changed_files, 4);
        assert!(prs[1].is_draft);

        let comments_json = r#"[
            {
                "id": 9001,
                "user": { "login": "reviewer" },
                "body": "Consider capping LCS tokens.",
                "path": "crates/term_core/src/github_pr.rs",
                "line": 88,
                "side": "RIGHT",
                "created_at": "2026-12-08T02:15:00Z"
            }
        ]"#;

        let comments = parse_github_pr_comments_json(comments_json).expect("parse comments");
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].id, 9001);
        assert_eq!(comments[0].author, "reviewer");
        assert_eq!(comments[0].path, "crates/term_core/src/github_pr.rs");
        assert_eq!(comments[0].line, Some(88));
        assert_eq!(comments[0].side, "RIGHT");
    }

    #[test]
    fn argument_validators_reject_flag_injection_and_invalid_inputs() {
        assert!(validate_pr_number(0).is_err());
        assert!(validate_pr_number(12).is_ok());

        assert!(validate_pr_file_path("-flag").is_err());
        assert!(validate_pr_file_path("../secret").is_err());
        assert!(validate_pr_file_path("/etc/passwd").is_err());
        assert!(validate_pr_file_path("src/main.rs\n--evil").is_err());
        assert!(validate_pr_file_path("crates/term_core/src/lib.rs").is_ok());

        assert!(validate_commit_sha("-abc1234").is_err());
        assert!(validate_commit_sha("not-hex!").is_err());
        assert!(validate_commit_sha("deadbeef1234").is_ok());

        assert_eq!(validate_diff_side("right").expect("right"), "RIGHT");
        assert_eq!(validate_diff_side("LEFT").expect("left"), "LEFT");
        assert!(validate_diff_side("CENTER").is_err());

        assert!(validate_comment_body("   ", false).is_err());
        assert!(validate_comment_body("   ", true).is_ok());
        assert!(validate_comment_body("ok\0bad", true).is_err());
    }
}
