//! `omp`-inspired Hashline content-anchored patching engine.
//!
//! Every line returned by `read` carries a deterministic 3-char content hash (`42:k9f| ...`).
//! Edits anchor on `(line_number, hash)` so stale reads or concurrent external edits fail
//! deterministically with fresh surrounding anchors instead of silently corrupting files.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HashlineError {
    #[error("invalid anchor `{0}` (expected `LINE:HASH`, e.g. `42:k9f`)")]
    InvalidAnchor(String),
    #[error("line {line} is out of bounds (file has {total} lines)")]
    OutOfBounds { line: usize, total: usize },
    #[error("hash mismatch at line {line}: expected `{expected}`, current file has `{actual}`.\nFresh context:\n{fresh_context}")]
    HashMismatch {
        line: usize,
        expected: String,
        actual: String,
        fresh_context: String,
    },
    #[error("invalid range {start}..={end}")]
    InvalidRange { start: usize, end: usize },
    #[error("overlapping edit hunks detected")]
    OverlappingEdits,
    #[error("exact match target not found in file")]
    ExactTargetNotFound,
    #[error("exact match target matched {0} locations; provide more context or use hashline anchors")]
    ExactTargetAmbiguous(usize),
}

/// Deterministic 3-character base36 hash of a line's trimmed content (FNV-1a 32-bit).
pub fn line_hash(line: &str) -> String {
    let trimmed = line.trim();
    let mut h: u32 = 2_166_136_261;
    for b in trimmed.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16_777_619);
    }
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut val = h % (36 * 36 * 36);
    let c2 = ALPHABET[(val % 36) as usize] as char;
    val /= 36;
    let c1 = ALPHABET[(val % 36) as usize] as char;
    val /= 36;
    let c0 = ALPHABET[(val % 36) as usize] as char;
    let mut out = String::with_capacity(3);
    out.push(c0);
    out.push(c1);
    out.push(c2);
    out
}

pub fn format_lines_with_hashlines(content: &str, start_1based: usize, limit: usize) -> String {
    let lines: Vec<&str> = split_lines_preserving(content);
    let total = lines.len();
    let start_idx = start_1based.saturating_sub(1).min(total);
    let end_idx = (start_idx + limit).min(total);
    let mut out = String::new();
    for (offset, line) in lines[start_idx..end_idx].iter().enumerate() {
        let ln = start_idx + offset + 1;
        let hash = line_hash(line);
        out.push_str(&format!("{ln}:{hash}| {line}\n"));
    }
    if end_idx < total {
        out.push_str(&format!(
            "... ({} more lines; total {total} lines)\n",
            total - end_idx
        ));
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HashlineOp {
    ReplaceRange {
        start: String,
        #[serde(default)]
        end: Option<String>,
        content: String,
    },
    InsertAfter {
        anchor: String,
        content: String,
    },
    DeleteRange {
        start: String,
        #[serde(default)]
        end: Option<String>,
    },
}

fn parse_anchor(raw: &str) -> Result<(usize, String), HashlineError> {
    let trimmed = raw.trim().trim_end_matches('|');
    let (l_str, h_str) = trimmed
        .split_once(':')
        .ok_or_else(|| HashlineError::InvalidAnchor(raw.to_string()))?;
    let line: usize = l_str
        .trim()
        .parse()
        .map_err(|_| HashlineError::InvalidAnchor(raw.to_string()))?;
    let hash = h_str.trim().to_ascii_lowercase();
    if line == 0 || hash.is_empty() {
        return Err(HashlineError::InvalidAnchor(raw.to_string()));
    }
    Ok((line, hash))
}

fn verify_anchor(lines: &[&str], raw: &str) -> Result<usize, HashlineError> {
    let (line, expected) = parse_anchor(raw)?;
    if line > lines.len() {
        return Err(HashlineError::OutOfBounds {
            line,
            total: lines.len(),
        });
    }
    let actual = line_hash(lines[line - 1]);
    if actual != expected {
        let ctx_start = line.saturating_sub(3).max(1);
        let ctx_end = (line + 3).min(lines.len());
        let mut fresh = String::new();
        for ln in ctx_start..=ctx_end {
            fresh.push_str(&format!("{ln}:{}| {}\n", line_hash(lines[ln - 1]), lines[ln - 1]));
        }
        return Err(HashlineError::HashMismatch {
            line,
            expected,
            actual,
            fresh_context: fresh,
        });
    }
    Ok(line)
}

/// Atomically verifies ALL anchors against `original` and applies multi-hunk edits in reverse line order.
pub fn apply_hashline_ops(original: &str, ops: &[HashlineOp]) -> Result<String, HashlineError> {
    let uses_crlf = original.contains("\r\n");
    let had_trailing_nl = original.ends_with('\n');
    let lines_ref = split_lines_preserving(original);

    // Resolve and validate every single op first (all-or-nothing atomicity!)
    enum ResolvedOp {
        Replace { start_0: usize, end_0_excl: usize, replacement: Vec<String> },
        Insert { after_0_excl: usize, insertion: Vec<String> },
    }

    let mut resolved: Vec<(usize, usize, ResolvedOp)> = Vec::with_capacity(ops.len());
    for op in ops {
        match op {
            HashlineOp::ReplaceRange {
                start,
                end,
                content,
            } => {
                let s = verify_anchor(&lines_ref, start)?;
                let e = match end {
                    Some(ea) => verify_anchor(&lines_ref, ea)?,
                    None => s,
                };
                if e < s {
                    return Err(HashlineError::InvalidRange { start: s, end: e });
                }
                let rep = if content.is_empty() {
                    Vec::new()
                } else {
                    split_lines_preserving(content)
                        .into_iter()
                        .map(ToString::to_string)
                        .collect()
                };
                resolved.push((
                    s - 1,
                    e,
                    ResolvedOp::Replace {
                        start_0: s - 1,
                        end_0_excl: e,
                        replacement: rep,
                    },
                ));
            }
            HashlineOp::DeleteRange { start, end } => {
                let s = verify_anchor(&lines_ref, start)?;
                let e = match end {
                    Some(ea) => verify_anchor(&lines_ref, ea)?,
                    None => s,
                };
                if e < s {
                    return Err(HashlineError::InvalidRange { start: s, end: e });
                }
                resolved.push((
                    s - 1,
                    e,
                    ResolvedOp::Replace {
                        start_0: s - 1,
                        end_0_excl: e,
                        replacement: Vec::new(),
                    },
                ));
            }
            HashlineOp::InsertAfter { anchor, content } => {
                let a = verify_anchor(&lines_ref, anchor)?;
                let ins = split_lines_preserving(content)
                    .into_iter()
                    .map(ToString::to_string)
                    .collect();
                resolved.push((
                    a,
                    a,
                    ResolvedOp::Insert {
                        after_0_excl: a,
                        insertion: ins,
                    },
                ));
            }
        }
    }

    // Check overlaps after sorting ascending by start
    resolved.sort_by_key(|(s, e, _)| (*s, *e));
    for pair in resolved.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(HashlineError::OverlappingEdits);
        }
    }

    // Apply from bottom to top so earlier indices remain valid
    let mut lines: Vec<String> = lines_ref.into_iter().map(ToString::to_string).collect();
    for (_, _, op) in resolved.into_iter().rev() {
        match op {
            ResolvedOp::Replace {
                start_0,
                end_0_excl,
                replacement,
            } => {
                lines.splice(start_0..end_0_excl, replacement);
            }
            ResolvedOp::Insert {
                after_0_excl,
                insertion,
            } => {
                lines.splice(after_0_excl..after_0_excl, insertion);
            }
        }
    }

    let sep = if uses_crlf { "\r\n" } else { "\n" };
    let mut out = lines.join(sep);
    if had_trailing_nl && !out.is_empty() {
        out.push_str(sep);
    }
    Ok(out)
}

/// Exact-match string replacement fallback when caller supplies `old_text` / `new_text`.
pub fn apply_exact_replace(
    original: &str,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<String, HashlineError> {
    let matches = original.matches(old_text).count();
    if matches == 0 {
        return Err(HashlineError::ExactTargetNotFound);
    }
    if matches > 1 && !replace_all {
        return Err(HashlineError::ExactTargetAmbiguous(matches));
    }
    if replace_all {
        Ok(original.replace(old_text, new_text))
    } else {
        Ok(original.replacen(old_text, new_text, 1))
    }
}

fn split_lines_preserving(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let stripped = s.strip_suffix("\r\n").or_else(|| s.strip_suffix('\n')).unwrap_or(s);
    stripped
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}
