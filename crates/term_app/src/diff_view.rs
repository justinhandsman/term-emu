use crate::components::{SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{
    ControlSize, HighlightKind, Sizing as _, TextStyle, Theme as BezelTheme, Typeset as _,
};
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, SplitStyle, Status as _,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, Context, DragMoveEvent, Empty, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, StyledText, Subscription, Task, TextRun, Window, div, font, point, relative,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use term_core::git_ops::{DiffScope, collect_git_diff_scoped};
use term_core::github_pr::{
    GithubPrComment, GithubPrSummary, GithubReviewAction, MinimapBand, MinimapBandKind,
    SplitDiffCell, SplitDiffRow as CoreSplitDiffRow, WordDiffSegment, build_diff_minimap,
    fetch_github_pr_comments, fetch_github_pr_diff, is_gh_cli_available, list_github_prs,
    pair_split_diff_rows, post_github_pr_inline_comment, submit_github_pr_review,
};
use term_core::{
    DiffFile, DiffFileStatus, DiffLine, DiffLineKind, GitDiffSnapshot, PaneId, SyntaxKind,
    fuzzy_score_path, language_for_extension, tokenize_code_line,
};

const NARROW_PANE_THRESHOLD_PX: f32 = 680.0;
const HEADER_HIDE_META_THRESHOLD_PX: f32 = 960.0;
const HEADER_COMPACT_CONTROLS_THRESHOLD_PX: f32 = 600.0;
const DEFAULT_RAIL_WIDTH_PX: f32 = 228.0;
const MIN_RAIL_WIDTH_PX: f32 = 156.0;
const MAX_RAIL_WIDTH_PX: f32 = 420.0;
const SPLIT_ROW_HEIGHT_PX: f32 = 22.0;
const UNIFIED_ROW_HEIGHT_PX: f32 = 20.5;
const MINIMAP_BUCKETS: usize = 96;
const MINIMAP_RAIL_WIDTH_PX: f32 = 14.0;
const TOAST_AUTO_DISMISS_MS: u64 = 3500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DiffHeaderTier {
    /// `< 600px`: compact source/mode/scope controls, no branch/stats.
    Compact,
    /// `600px..960px`: crisp labels, no branch/stats.
    Medium,
    /// `>= 960px`: full header including branch badge and diff stats.
    #[default]
    Full,
}

impl DiffHeaderTier {
    fn from_width(width_px: f32) -> Self {
        if width_px < HEADER_COMPACT_CONTROLS_THRESHOLD_PX {
            Self::Compact
        } else if width_px < HEADER_HIDE_META_THRESHOLD_PX {
            Self::Medium
        } else {
            Self::Full
        }
    }

    fn show_meta(self) -> bool {
        matches!(self, Self::Full)
    }

    fn compact_controls(self) -> bool {
        matches!(self, Self::Compact)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ObservedDiffLayout {
    is_narrow: bool,
    header_tier: DiffHeaderTier,
}

#[derive(Debug, Clone)]
pub enum DiffViewEvent {
    FileRail(bool),
    Focused(PaneId),
    SendReviewComment { cwd: PathBuf, prompt: String },
    OpenInEditor { path: PathBuf, line: Option<usize> },
}

/// Display layout mode for the diff body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffViewMode {
    #[default]
    Unified,
    Split,
}

impl DiffViewMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unified => "Unified",
            Self::Split => "Split",
        }
    }
}

/// Data source shown in the Diff workspace: local working tree or GitHub PR review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffSourceMode {
    #[default]
    Local,
    PullRequests,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastTone {
    Success,
    Info,
    Danger,
}

#[derive(Debug, Clone)]
struct DiffToast {
    tone: ToastTone,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InlineCommentTarget {
    file_path: String,
    line_idx: usize,
    line_no: usize,
    side: &'static str,
    code_text: String,
}

#[derive(Clone, Copy)]
struct DiffRailDrag(u64);

/// Converts word-level diff segments into UTF-8-safe byte ranges for changed tokens.
pub fn word_diff_changed_ranges(
    segments: &[WordDiffSegment],
    line_len: usize,
) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut offset = 0usize;
    for seg in segments {
        let next = (offset + seg.text.len()).min(line_len);
        if seg.changed && offset < next {
            ranges.push(offset..next);
        }
        offset = next;
    }
    ranges
}

/// Steps to the previous (`delta < 0`) or next (`delta > 0`) file index with clean wrapping
/// across `indices` (used for LGTM `[` and `]` file navigation).
pub fn step_file_index_wrapped(
    indices: &[usize],
    current_file_idx: usize,
    delta: isize,
) -> Option<usize> {
    if indices.is_empty() {
        return None;
    }
    let len = indices.len();
    let pos = indices
        .iter()
        .position(|&i| i == current_file_idx)
        .unwrap_or(0);
    let step = delta.rem_euclid(len as isize) as usize;
    let next_pos = (pos + step) % len;
    Some(indices[next_pos])
}

fn normalize_rel_path(path: &str) -> &str {
    path.trim().trim_start_matches("./").trim_start_matches('/')
}

/// Inline PR comments grouped for a specific diff file: line-anchored comments keyed by
/// `DiffFile::lines` index plus file-level/outdated comments that did not map to a hunk line.
#[derive(Debug, Default)]
pub struct FilePrComments<'a> {
    pub by_line_idx: HashMap<usize, Vec<&'a GithubPrComment>>,
    pub file_level: Vec<&'a GithubPrComment>,
}

/// Groups PR inline comments against `file` by matching `path`, `side` (`LEFT`/`RIGHT`),
/// and `line` against `file.lines`.
pub fn group_pr_comments_for_file<'a>(
    file: &DiffFile,
    comments: &'a [GithubPrComment],
) -> FilePrComments<'a> {
    let target_path = normalize_rel_path(&file.path);
    let mut out = FilePrComments::default();

    for comment in comments {
        if normalize_rel_path(&comment.path) != target_path {
            continue;
        }
        let matched_idx = comment.line.and_then(|target_line| {
            let is_left = comment.side.eq_ignore_ascii_case("LEFT");
            if is_left {
                file.lines
                    .iter()
                    .position(|l| {
                        l.old_line == Some(target_line)
                            && matches!(l.kind, DiffLineKind::Removed | DiffLineKind::Context)
                    })
                    .or_else(|| file.lines.iter().position(|l| l.old_line == Some(target_line)))
            } else {
                file.lines
                    .iter()
                    .position(|l| {
                        l.new_line == Some(target_line)
                            && matches!(l.kind, DiffLineKind::Added | DiffLineKind::Context)
                    })
                    .or_else(|| file.lines.iter().position(|l| l.new_line == Some(target_line)))
            }
            .or_else(|| {
                file.lines
                    .iter()
                    .position(|l| l.new_line == Some(target_line) || l.old_line == Some(target_line))
            })
        });

        if let Some(line_idx) = matched_idx {
            out.by_line_idx.entry(line_idx).or_default().push(comment);
        } else {
            out.file_level.push(comment);
        }
    }

    out
}

fn count_pr_comments_for_path(path: &str, comments: &[GithubPrComment]) -> usize {
    let target = normalize_rel_path(path);
    comments
        .iter()
        .filter(|c| normalize_rel_path(&c.path) == target)
        .count()
}

/// Fuzzy-filters changed diff files by path using [`fuzzy_score_path`], ranked best-first.
pub fn filter_diff_files(files: &[DiffFile], query: &str) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..files.len()).collect();
    }
    let q_lower = trimmed.to_ascii_lowercase();
    let mut scored: Vec<(i32, usize)> = files
        .iter()
        .enumerate()
        .filter_map(|(idx, file)| {
            let score = fuzzy_score_path(&file.path, trimmed).or_else(|| {
                file.path
                    .to_ascii_lowercase()
                    .contains(&q_lower)
                    .then_some(1)
            });
            score.map(|s| (s, idx))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// Fuzzy-filters GitHub pull requests by `#number`, title, author, head branch, or base branch,
/// ranked best-first.
pub fn filter_github_prs(prs: &[GithubPrSummary], query: &str) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..prs.len()).collect();
    }
    let q_lower = trimmed.to_ascii_lowercase();
    let q_num = q_lower.trim_start_matches('#');

    let mut scored: Vec<(i32, usize)> = prs
        .iter()
        .enumerate()
        .filter_map(|(idx, pr)| {
            let num_str = pr.number.to_string();
            let mut best: Option<i32> = None;
            if !q_num.is_empty() && num_str == q_num {
                best = Some(10_000);
            } else if !q_num.is_empty() && num_str.contains(q_num) {
                best = Some(5_000);
            }

            let haystack = format!(
                "#{} {} {} {} {}",
                pr.number, pr.title, pr.author, pr.head_ref, pr.base_ref
            );
            if let Some(s) = fuzzy_score_path(&haystack, trimmed) {
                best = Some(best.map_or(s, |b| b.max(s)));
            }
            if pr.title.to_ascii_lowercase().contains(&q_lower)
                || pr.author.to_ascii_lowercase().contains(&q_lower)
                || pr.head_ref.to_ascii_lowercase().contains(&q_lower)
                || pr.base_ref.to_ascii_lowercase().contains(&q_lower)
            {
                best = Some(best.map_or(2_500, |b| b.max(2_500)));
            }

            best.map(|score| (score, idx))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

fn format_compact_timestamp(iso: &str) -> String {
    let trimmed = iso.trim();
    if trimmed.as_bytes().get(10) == Some(&b'T')
        && let (Some(date), Some(time)) = (trimmed.get(..10), trimmed.get(11..16))
        && date.is_ascii()
        && time.is_ascii()
    {
        format!("{date} {time}")
    } else {
        trimmed.to_string()
    }
}

fn safe_relative_diff_path(base_root: &Path, file_path: &str) -> Option<PathBuf> {
    if file_path.is_empty() || file_path.contains('\0') {
        return None;
    }
    let rel = Path::new(file_path);
    let mut has_normal = false;
    for component in rel.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
        }
    }
    if !has_normal {
        return None;
    }
    Some(base_root.join(rel))
}

/// Theme-independent syntax highlight token kind cached per diff file when the snapshot refreshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CachedHighlightKind {
    TreeSitter(HighlightKind),
    Fallback(SyntaxKind),
}

impl CachedHighlightKind {
    fn color(self, bt: &BezelTheme) -> Hsla {
        match self {
            Self::TreeSitter(kind) => bt.syntax.color(kind),
            Self::Fallback(kind) => fallback_syntax_color(kind, bt),
        }
    }
}

/// Precomputed per-file syntax highlight spans, word-level intra-line diff ranges,
/// side-by-side split rows (via `pair_split_diff_rows`), and bird's-eye minimap bands
/// so `DiffView::render` never runs tree-sitter or LCS diffing per frame.
#[derive(Debug, Clone)]
struct CachedFileRenderData {
    syntax_spans: Vec<Vec<(Range<usize>, CachedHighlightKind)>>,
    unified_word_diffs: HashMap<usize, Vec<Range<usize>>>,
    split_rows: Vec<CoreSplitDiffRow>,
    minimap_bands: Vec<MinimapBand>,
}

impl CachedFileRenderData {
    fn from_diff_file(file: &DiffFile) -> Self {
        let (ts_lang, fallback_lang) = syntax_language_for_path(&file.path);
        let syntax_spans = file
            .lines
            .iter()
            .map(|line| {
                if matches!(
                    line.kind,
                    DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context
                ) {
                    compute_cached_syntax_spans(&line.text, ts_lang, fallback_lang)
                } else {
                    Vec::new()
                }
            })
            .collect();

        let split_rows = pair_split_diff_rows(&file.lines);
        let mut unified_word_diffs = HashMap::new();
        for row in &split_rows {
            if let (Some(left), Some(right)) = (&row.left, &row.right)
                && left.kind == DiffLineKind::Removed
                && right.kind == DiffLineKind::Added
            {
                let left_ranges = word_diff_changed_ranges(&left.segments, left.text.len());
                if !left_ranges.is_empty() {
                    unified_word_diffs.insert(left.source_index, left_ranges);
                }
                let right_ranges = word_diff_changed_ranges(&right.segments, right.text.len());
                if !right_ranges.is_empty() {
                    unified_word_diffs.insert(right.source_index, right_ranges);
                }
            }
        }

        let minimap_bands = build_diff_minimap(&file.lines, MINIMAP_BUCKETS);

        Self {
            syntax_spans,
            unified_word_diffs,
            split_rows,
            minimap_bands,
        }
    }
}

/// Direct-child layout unit for Split mode so consecutive paired rows share per-side horizontal
/// scrolling while hunk headers, PR comment cards, and inline composers span full width with
/// exact child indices for `scroll_to_item`.
#[derive(Debug)]
enum SplitRenderChunk<'a> {
    HunkHeader {
        line_idx: usize,
        hunk_idx: usize,
        text: &'a str,
    },
    Meta {
        line_idx: usize,
        text: &'a str,
    },
    PairBlock {
        start_row_idx: usize,
        rows: &'a [CoreSplitDiffRow],
    },
    PrComments {
        anchor_line_idx: usize,
        comments: Vec<&'a GithubPrComment>,
    },
    InlineComposer {
        line_idx: usize,
        target_line: usize,
        side: &'static str,
    },
}

fn build_split_render_chunks<'a>(
    split_rows: &'a [CoreSplitDiffRow],
    comment_target: Option<(usize, &'static str)>,
    pr_comments_by_line: &HashMap<usize, Vec<&'a GithubPrComment>>,
) -> Vec<SplitRenderChunk<'a>> {
    let mut chunks = Vec::with_capacity(split_rows.len());
    let mut pending_pair_start: Option<usize> = None;
    let mut hunk_idx = 0usize;

    for (row_idx, row) in split_rows.iter().enumerate() {
        if row.is_full_width()
            && let Some(cell) = row.left.as_ref()
        {
            if let Some(start) = pending_pair_start.take() {
                chunks.push(SplitRenderChunk::PairBlock {
                    start_row_idx: start,
                    rows: &split_rows[start..row_idx],
                });
            }
            match cell.kind {
                DiffLineKind::HunkHeader => {
                    chunks.push(SplitRenderChunk::HunkHeader {
                        line_idx: cell.source_index,
                        hunk_idx,
                        text: cell.text.as_str(),
                    });
                    hunk_idx += 1;
                }
                _ => {
                    chunks.push(SplitRenderChunk::Meta {
                        line_idx: cell.source_index,
                        text: cell.text.as_str(),
                    });
                }
            }
            continue;
        }

        if pending_pair_start.is_none() {
            pending_pair_start = Some(row_idx);
        }

        // Gather PR comments anchored to either side of this paired row (deduplicating context lines).
        let mut row_comments: Vec<&'a GithubPrComment> = Vec::new();
        let left_src = row.left.as_ref().map(|c| c.source_index);
        let right_src = row.right.as_ref().map(|c| c.source_index);
        if let Some(l_idx) = left_src
            && let Some(list) = pr_comments_by_line.get(&l_idx)
        {
            row_comments.extend(list.iter().copied());
        }
        if let Some(r_idx) = right_src
            && Some(r_idx) != left_src
            && let Some(list) = pr_comments_by_line.get(&r_idx)
        {
            row_comments.extend(list.iter().copied());
        }

        let anchored_composer = comment_target.and_then(|(target_idx, target_side)| {
            if target_side == "LEFT" {
                row.left
                    .as_ref()
                    .filter(|s| s.source_index == target_idx)
                    .map(|s| (s.source_index, s.line_number.unwrap_or(1) as usize, "LEFT"))
                    .or_else(|| {
                        row.right
                            .as_ref()
                            .filter(|s| s.source_index == target_idx)
                            .map(|s| (s.source_index, s.line_number.unwrap_or(1) as usize, "RIGHT"))
                    })
            } else {
                row.right
                    .as_ref()
                    .filter(|s| s.source_index == target_idx)
                    .map(|s| (s.source_index, s.line_number.unwrap_or(1) as usize, "RIGHT"))
                    .or_else(|| {
                        row.left
                            .as_ref()
                            .filter(|s| s.source_index == target_idx)
                            .map(|s| (s.source_index, s.line_number.unwrap_or(1) as usize, "LEFT"))
                    })
            }
        });

        if !row_comments.is_empty() || anchored_composer.is_some() {
            if let Some(start) = pending_pair_start.take() {
                chunks.push(SplitRenderChunk::PairBlock {
                    start_row_idx: start,
                    rows: &split_rows[start..=row_idx],
                });
            }
            if !row_comments.is_empty() {
                let anchor_line_idx = right_src.or(left_src).unwrap_or(row_idx);
                chunks.push(SplitRenderChunk::PrComments {
                    anchor_line_idx,
                    comments: row_comments,
                });
            }
            if let Some((line_idx, target_line, side)) = anchored_composer {
                chunks.push(SplitRenderChunk::InlineComposer {
                    line_idx,
                    target_line,
                    side,
                });
            }
        }
    }

    if let Some(start) = pending_pair_start {
        chunks.push(SplitRenderChunk::PairBlock {
            start_row_idx: start,
            rows: &split_rows[start..],
        });
    }

    chunks
}

fn hunk_scroll_child_indices_unified(
    lines: &[DiffLine],
    comment_line_idx: Option<usize>,
    pr_comments_by_line: &HashMap<usize, Vec<&GithubPrComment>>,
    file_level_comment_count: usize,
) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut child_idx = file_level_comment_count;
    for (line_idx, line) in lines.iter().enumerate() {
        if matches!(line.kind, DiffLineKind::HunkHeader) {
            positions.push(child_idx);
            child_idx += 1;
            continue;
        }
        if matches!(line.kind, DiffLineKind::Meta) {
            child_idx += 1;
            continue;
        }
        child_idx += 1;
        if let Some(comments) = pr_comments_by_line.get(&line_idx) {
            child_idx += comments.len();
        }
        if comment_line_idx == Some(line_idx) {
            child_idx += 1;
        }
    }
    positions
}

fn hunk_scroll_child_indices_split(
    split_rows: &[CoreSplitDiffRow],
    comment_target: Option<(usize, &'static str)>,
    pr_comments_by_line: &HashMap<usize, Vec<&GithubPrComment>>,
    file_level_comment_offset: usize,
) -> Vec<usize> {
    build_split_render_chunks(split_rows, comment_target, pr_comments_by_line)
        .iter()
        .enumerate()
        .filter_map(|(child_idx, chunk)| {
            matches!(chunk, SplitRenderChunk::HunkHeader { .. })
                .then_some(child_idx + file_level_comment_offset)
        })
        .collect()
}

fn hunk_index_for_line(lines: &[DiffLine], target_line_idx: usize) -> Option<usize> {
    let mut current_hunk: Option<usize> = None;
    let mut hunk_counter = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        if matches!(line.kind, DiffLineKind::HunkHeader) {
            current_hunk = Some(hunk_counter);
            hunk_counter += 1;
        }
        if idx >= target_line_idx {
            break;
        }
    }
    current_hunk
}

fn split_chunk_index_for_line(
    split_rows: &[CoreSplitDiffRow],
    target_line_idx: usize,
    comment_target: Option<(usize, &'static str)>,
    pr_comments_by_line: &HashMap<usize, Vec<&GithubPrComment>>,
    file_level_comment_offset: usize,
) -> Option<usize> {
    let chunks = build_split_render_chunks(split_rows, comment_target, pr_comments_by_line);
    for (chunk_idx, chunk) in chunks.iter().enumerate() {
        let matched = match chunk {
            SplitRenderChunk::HunkHeader { line_idx, .. }
            | SplitRenderChunk::Meta { line_idx, .. } => *line_idx >= target_line_idx,
            SplitRenderChunk::PairBlock { rows, .. } => rows.iter().any(|r| {
                r.left
                    .as_ref()
                    .is_some_and(|c| c.source_index >= target_line_idx)
                    || r.right
                        .as_ref()
                        .is_some_and(|c| c.source_index >= target_line_idx)
            }),
            SplitRenderChunk::PrComments {
                anchor_line_idx, ..
            } => *anchor_line_idx >= target_line_idx,
            SplitRenderChunk::InlineComposer { line_idx, .. } => *line_idx >= target_line_idx,
        };
        if matched {
            return Some(chunk_idx + file_level_comment_offset);
        }
    }
    chunks
        .len()
        .checked_sub(1)
        .map(|last| last + file_level_comment_offset)
}

fn syntax_language_for_path(file_path: &str) -> (Option<&'static str>, &'static str) {
    let path = Path::new(file_path);
    let ts_lang = bezel_syntax::registry::of_path(path).map(|known| known.name());
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let fallback_lang = language_for_extension(ext.as_deref());
    (ts_lang, fallback_lang)
}

fn fallback_syntax_color(kind: SyntaxKind, bt: &BezelTheme) -> Hsla {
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

fn compute_cached_syntax_spans(
    line_text: &str,
    ts_lang: Option<&str>,
    fallback_lang: &str,
) -> Vec<(Range<usize>, CachedHighlightKind)> {
    if line_text.is_empty() {
        return Vec::new();
    }

    if let Some(lang) = ts_lang
        && let Some(spans) = bezel_syntax::highlight(line_text, lang)
        && !spans.is_empty()
    {
        return spans
            .into_iter()
            .filter_map(|(range, kind)| {
                let start = range.start.min(line_text.len());
                let end = range.end.min(line_text.len());
                (start < end
                    && line_text.is_char_boundary(start)
                    && line_text.is_char_boundary(end))
                .then_some((start..end, CachedHighlightKind::TreeSitter(kind)))
            })
            .collect();
    }

    let tokens = tokenize_code_line(line_text, fallback_lang);
    let mut out = Vec::with_capacity(tokens.len());
    let mut offset = 0usize;
    for tok in tokens {
        let len = tok.text.len();
        let end = (offset + len).min(line_text.len());
        if offset < end
            && line_text.is_char_boundary(offset)
            && line_text.is_char_boundary(end)
        {
            out.push((offset..end, CachedHighlightKind::Fallback(tok.kind)));
        }
        offset = end;
    }
    out
}

fn build_diff_text_runs(
    line_text: &str,
    cached_spans: &[(Range<usize>, CachedHighlightKind)],
    changed_ranges: &[Range<usize>],
    inline_bg: Option<Hsla>,
    bt: &BezelTheme,
) -> Vec<TextRun> {
    let mono = font(ui_font_mono(bt));
    let total = line_text.len();
    if total == 0 {
        return vec![TextRun {
            len: 0,
            font: mono,
            color: bt.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }

    let mut bounds: Vec<usize> =
        Vec::with_capacity(cached_spans.len() * 2 + changed_ranges.len() * 2 + 2);
    bounds.push(0);
    bounds.push(total);
    for (r, _) in cached_spans {
        if r.start <= total && line_text.is_char_boundary(r.start) {
            bounds.push(r.start);
        }
        if r.end <= total && line_text.is_char_boundary(r.end) {
            bounds.push(r.end);
        }
    }
    for delta in changed_ranges {
        if delta.start <= total && line_text.is_char_boundary(delta.start) {
            bounds.push(delta.start);
        }
        if delta.end <= total && line_text.is_char_boundary(delta.end) {
            bounds.push(delta.end);
        }
    }
    bounds.sort_unstable();
    bounds.dedup();

    let mut runs: Vec<TextRun> = Vec::with_capacity(bounds.len());
    for pair in bounds.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if a >= b {
            continue;
        }
        let color = cached_spans
            .iter()
            .rev()
            .find(|(r, _)| r.start <= a && r.end >= b)
            .map(|(_, kind)| kind.color(bt))
            .unwrap_or(bt.text);
        let background_color = inline_bg.filter(|_| {
            changed_ranges
                .iter()
                .any(|delta| a >= delta.start && b <= delta.end)
        });

        if let Some(last) = runs.last_mut()
            && last.color == color
            && last.background_color == background_color
        {
            last.len += b - a;
            continue;
        }

        runs.push(TextRun {
            len: b - a,
            font: mono.clone(),
            color,
            background_color,
            underline: None,
            strikethrough: None,
        });
    }

    if runs.is_empty() {
        runs.push(TextRun {
            len: total,
            font: mono,
            color: bt.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }

    runs
}

fn render_highlighted_code_cached(
    line_text: &str,
    cached_spans: &[(Range<usize>, CachedHighlightKind)],
    changed_ranges: &[Range<usize>],
    inline_bg: Option<Hsla>,
    bt: &BezelTheme,
) -> AnyElement {
    if line_text.is_empty() {
        return div().h(px(17.0)).child(" ").into_any_element();
    }
    let runs = build_diff_text_runs(line_text, cached_spans, changed_ranges, inline_bg, bt);
    StyledText::new(SharedString::from(line_text.to_string()))
        .with_runs(runs)
        .into_any_element()
}

struct CheckoutReview {
    checkout: term_core::checkout::Checkout,
    tree: Option<String>,
    confirming: bool,
    applying: bool,
    message: Option<String>,
}

pub struct DiffView {
    pub pane_id: PaneId,
    pub repo_root: PathBuf,
    pub(crate) git_preview: bool,
    review: Option<CheckoutReview>,
    source_mode: DiffSourceMode,
    scope: DiffScope,
    view_mode: DiffViewMode,
    snapshot: Option<Arc<GitDiffSnapshot>>,
    file_cache: Arc<Vec<CachedFileRenderData>>,
    selected_file_idx: usize,
    active_hunk_idx: Option<usize>,
    highlighted_line_idx: Option<usize>,
    pending_select_path: Option<String>,
    show_file_rail: bool,
    rail_width: f32,
    dragging_rail: bool,
    is_narrow: bool,
    header_tier: DiffHeaderTier,
    narrow_rail_override: Option<bool>,
    observed_layout: Rc<Cell<ObservedDiffLayout>>,
    comment_target: Option<InlineCommentTarget>,
    comment_input: Entity<TextArea>,
    file_filter_input: Entity<TextInput>,
    files_scroll: ScrollHandle,
    diff_scroll: ScrollHandle,
    pub focus_handle: FocusHandle,

    // GitHub CLI (`gh`) Pull Request Review state
    gh_available: bool,
    gh_checked: bool,
    pr_list: Vec<GithubPrSummary>,
    pr_list_loading: bool,
    pr_list_error: Option<String>,
    pr_list_generation: u64,
    selected_pr: Option<GithubPrSummary>,
    pr_files: Arc<Vec<DiffFile>>,
    pr_file_cache: Arc<Vec<CachedFileRenderData>>,
    pr_comments: Vec<GithubPrComment>,
    pr_diff_loading: bool,
    pr_diff_error: Option<String>,
    pr_generation: u64,
    pr_posting_comment: bool,
    pr_submitting_review: bool,
    pr_picker_popup: Popup<()>,
    pr_review_popup: Popup<()>,
    pr_filter_input: Entity<TextInput>,
    pr_review_input: Entity<TextArea>,
    pr_picker_scroll: ScrollHandle,

    // Toast feedback
    toast: Option<DiffToast>,
    toast_generation: u64,
    _toast_task: Option<Task<()>>,

    // Background tasks
    refresh_task: Option<Task<()>>,
    _gh_check_task: Option<Task<()>>,
    _pr_list_task: Option<Task<()>>,
    _pr_diff_task: Option<Task<()>>,
    _pr_comment_task: Option<Task<()>>,
    _pr_review_task: Option<Task<()>>,
    _auto_poll_task: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

struct InlineCommentComposerArgs<'a> {
    file_path: &'a str,
    file_idx: usize,
    line_idx: usize,
    target_line: usize,
    side: &'static str,
    pane_key: u64,
}

struct CommentGutterButtonArgs {
    btn_id: SharedString,
    row_group: SharedString,
    is_anchor: bool,
    file_path: String,
    line_idx: usize,
    target_line: usize,
    side: &'static str,
    code_text: String,
}

struct SplitSideCellCtx<'a> {
    file_path: &'a str,
    file_idx: usize,
    row_idx: usize,
    pane_key: u64,
    cached_syntax: &'a [Vec<(Range<usize>, CachedHighlightKind)>],
}

struct DiffLinesRenderCtx<'a> {
    file: &'a DiffFile,
    cached: &'a CachedFileRenderData,
    file_comments: &'a FilePrComments<'a>,
    file_idx: usize,
    pane_key: u64,
}

impl DiffView {
    pub fn new(
        pane_id: PaneId,
        repo_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let comment_input = cx.new(|cx| {
            TextArea::new(
                "Write review comment… (Enter to submit, Shift+Enter for newline)",
                cx,
            )
            .with_font_size(px(12.0))
            .submit_mode(SubmitMode::Enter)
            .min_height(px(48.0))
            .max_height(px(120.0))
        });
        let file_filter_input = cx.new(|cx| {
            TextInput::new("Fuzzy filter files…", cx).with_font_size(px(11.5))
        });
        let pr_filter_input = cx.new(|cx| {
            TextInput::new("Filter PRs by #number, title, author, branch…", cx)
                .with_font_size(px(11.5))
        });
        let pr_review_input = cx.new(|cx| {
            TextArea::new(
                "Leave a review summary… (⌘↵ to submit Comment)",
                cx,
            )
            .with_font_size(px(12.0))
            .submit_mode(SubmitMode::CmdEnter)
            .min_height(px(72.0))
            .max_height(px(160.0))
        });

        let theme_sub = cx.observe_global::<AppThemeState>(|this, cx| {
            this.show_file_rail = cx.global::<AppThemeState>().settings.diff_file_rail.unwrap_or(true);
            cx.notify();
        });
        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(DiffViewEvent::Focused(this.pane_id));
        });
        let comment_sub =
            cx.subscribe_in(&comment_input, window, |this, _, event, window, cx| match event {
                TextAreaEvent::Submit => this.submit_line_comment(window, cx),
                TextAreaEvent::Cancel => {
                    this.comment_target = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextAreaEvent::Changed => {}
                _ => {}
            });
        let filter_sub = cx.subscribe_in(
            &file_filter_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Cancel => {
                    this.file_filter_input.update(cx, |inp, cx| inp.clear(cx));
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    let indices = this.filtered_file_indices(cx);
                    if let Some(&first_idx) = indices.first() {
                        this.select_file_idx(first_idx, Some(0), window, cx);
                    }
                    window.focus(&this.focus_handle, cx);
                }
                TextInputEvent::Changed => {
                    cx.notify();
                }
                _ => {}
            },
        );
        let pr_filter_sub = cx.subscribe_in(
            &pr_filter_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Cancel => {
                    popover::close_popup(this, cx, |v| &mut v.pr_picker_popup);
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    let query = this.pr_filter_input.read(cx).value().to_string();
                    let matches = filter_github_prs(&this.pr_list, &query);
                    if let Some(&first_idx) = matches.first()
                        && let Some(pr) = this.pr_list.get(first_idx).cloned()
                    {
                        this.select_pr(pr, window, cx);
                    }
                }
                TextInputEvent::Changed => {
                    cx.notify();
                }
                _ => {}
            },
        );
        let pr_review_sub = cx.subscribe_in(
            &pr_review_input,
            window,
            |this, _, event, window, cx| match event {
                TextAreaEvent::Submit => {
                    this.submit_pr_review(GithubReviewAction::Comment, window, cx);
                }
                TextAreaEvent::Cancel => {
                    popover::close_popup(this, cx, |v| &mut v.pr_review_popup);
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextAreaEvent::Changed => {}
                _ => {}
            },
        );

        // Lightweight 3s auto-refresh for Local Changes mode that skips redraws when unchanged.
        let auto_poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(3))
                    .await;
                let res = this.update(cx, |view, cx| {
                    if view.source_mode == DiffSourceMode::Local {
                        view.refresh_if_changed(cx);
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        });

        let mut view = Self {
            pane_id,
            repo_root,
            git_preview: false,
            review: None,
            source_mode: DiffSourceMode::Local,
            scope: DiffScope::All,
            view_mode: if cx.global::<AppThemeState>().settings.diff_default_split {
                DiffViewMode::Split
            } else {
                DiffViewMode::Unified
            },
            snapshot: None,
            file_cache: Arc::new(Vec::new()),
            selected_file_idx: 0,
            active_hunk_idx: None,
            highlighted_line_idx: None,
            pending_select_path: None,
            show_file_rail: cx.global::<AppThemeState>().settings.diff_file_rail.unwrap_or(true),
            rail_width: DEFAULT_RAIL_WIDTH_PX,
            dragging_rail: false,
            is_narrow: false,
            header_tier: DiffHeaderTier::Full,
            narrow_rail_override: None,
            observed_layout: Rc::new(Cell::new(ObservedDiffLayout::default())),
            comment_target: None,
            comment_input,
            file_filter_input,
            files_scroll: ScrollHandle::new(),
            diff_scroll: ScrollHandle::new(),
            focus_handle,
            gh_available: false,
            gh_checked: false,
            pr_list: Vec::new(),
            pr_list_loading: false,
            pr_list_error: None,
            pr_list_generation: 0,
            selected_pr: None,
            pr_files: Arc::new(Vec::new()),
            pr_file_cache: Arc::new(Vec::new()),
            pr_comments: Vec::new(),
            pr_diff_loading: false,
            pr_diff_error: None,
            pr_generation: 0,
            pr_posting_comment: false,
            pr_submitting_review: false,
            pr_picker_popup: Popup::default(),
            pr_review_popup: Popup::default(),
            pr_filter_input,
            pr_review_input,
            pr_picker_scroll: ScrollHandle::new(),
            toast: None,
            toast_generation: 0,
            _toast_task: None,
            refresh_task: None,
            _gh_check_task: None,
            _pr_list_task: None,
            _pr_diff_task: None,
            _pr_comment_task: None,
            _pr_review_task: None,
            _auto_poll_task: auto_poll_task,
            _subscriptions: vec![
                theme_sub,
                focus_in_sub,
                comment_sub,
                filter_sub,
                pr_filter_sub,
                pr_review_sub,
            ],
        };
        view.refresh(cx);
        view.probe_gh_cli_async(cx);
        view
    }

    fn probe_gh_cli_async(&mut self, cx: &mut Context<Self>) {
        self._gh_check_task = Some(cx.spawn(async move |this, cx| {
            let available = cx
                .background_spawn(async move { is_gh_cli_available() })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.gh_available = available;
                view.gh_checked = true;
                cx.notify();
            });
        }));
    }

    fn show_toast(&mut self, tone: ToastTone, message: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self.toast = Some(DiffToast {
            tone,
            message: message.into(),
        });
        cx.notify();
        self._toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TOAST_AUTO_DISMISS_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_generation == generation {
                    view.toast = None;
                    cx.notify();
                }
            });
        }));
    }

    fn active_files(&self) -> &[DiffFile] {
        match self.source_mode {
            DiffSourceMode::Local => self
                .snapshot
                .as_deref()
                .map(|s| s.files.as_slice())
                .unwrap_or(&[]),
            DiffSourceMode::PullRequests => self.pr_files.as_slice(),
        }
    }

    fn active_file_cache(&self) -> &[CachedFileRenderData] {
        match self.source_mode {
            DiffSourceMode::Local => self.file_cache.as_slice(),
            DiffSourceMode::PullRequests => self.pr_file_cache.as_slice(),
        }
    }

    fn close_all_popovers(&mut self, cx: &mut Context<Self>) {
        if self.pr_picker_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.pr_picker_popup);
        }
        if self.pr_review_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.pr_review_popup);
        }
    }

    pub(crate) fn can_preview(&self) -> bool {
        self.source_mode == DiffSourceMode::Local && self.comment_target.is_none()
            && !self.review.as_ref().is_some_and(|r| r.applying)
    }

    pub(crate) fn preview(
        &mut self,
        file: Option<(String, bool)>,
        checkout: Option<term_core::checkout::Checkout>,
        cx: &mut Context<Self>,
    ) {
        if self.review.is_some() || checkout.is_some() {
            self.snapshot = None;
            self.file_cache = Arc::new(Vec::new());
            self.selected_file_idx = 0;
            self.file_filter_input.update(cx, |input, cx| input.clear(cx));
            self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
            self.review = checkout.map(|checkout| CheckoutReview {
                checkout,
                tree: None,
                confirming: false,
                applying: false,
                message: None,
            });
        }
        self.close_all_popovers(cx);
        self.scope = match &file {
            Some((_, true)) => DiffScope::Staged,
            Some((_, false)) => DiffScope::Unstaged,
            None => DiffScope::All,
        };
        self.pending_select_path = file.map(|(path, _)| path);
        self.active_hunk_idx = None;
        self.highlighted_line_idx = None;
        if let (Some(snap), Some(path)) = (&self.snapshot, &self.pending_select_path)
            && let Some(pos) = snap.files.iter().position(|f| &f.path == path)
        {
            self.selected_file_idx = pos;
            self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        }
        cx.notify();
        self.refresh(cx);
    }

    fn set_source_mode(
        &mut self,
        mode: DiffSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source_mode == mode {
            return;
        }
        self.source_mode = mode;
        self.close_all_popovers(cx);
        self.selected_file_idx = 0;
        self.active_hunk_idx = None;
        self.highlighted_line_idx = None;
        if self.comment_target.take().is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();

        match mode {
            DiffSourceMode::Local => {
                self.refresh(cx);
            }
            DiffSourceMode::PullRequests => {
                if self.pr_list.is_empty() && !self.pr_list_loading {
                    self.refresh_pr_list(cx);
                }
            }
        }
    }

    fn set_scope(&mut self, scope: DiffScope, window: &mut Window, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.pending_select_path = None;
        self.active_hunk_idx = None;
        self.highlighted_line_idx = None;
        if self.comment_target.take().is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
        self.refresh(cx);
    }

    fn set_view_mode(&mut self, mode: DiffViewMode, cx: &mut Context<Self>) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.active_hunk_idx = None;
        self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn toggle_view_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.view_mode {
            DiffViewMode::Unified => DiffViewMode::Split,
            DiffViewMode::Split => DiffViewMode::Unified,
        };
        self.set_view_mode(next, cx);
    }

    fn set_observed_layout(&mut self, layout: ObservedDiffLayout, cx: &mut Context<Self>) {
        if self.is_narrow == layout.is_narrow && self.header_tier == layout.header_tier {
            return;
        }
        if self.is_narrow != layout.is_narrow {
            self.is_narrow = layout.is_narrow;
            self.narrow_rail_override = None;
        }
        self.header_tier = layout.header_tier;
        cx.notify();
    }

    fn effective_show_rail(&self) -> bool {
        if self.is_narrow {
            self.narrow_rail_override.unwrap_or(false)
        } else {
            self.show_file_rail
        }
    }

    fn toggle_file_rail(&mut self, cx: &mut Context<Self>) {
        if self.is_narrow {
            let next = !self.effective_show_rail();
            self.narrow_rail_override = Some(next);
        } else {
            self.show_file_rail = !self.show_file_rail;
            cx.emit(DiffViewEvent::FileRail(self.show_file_rail));
        }
        cx.notify();
    }

    fn select_file_idx(
        &mut self,
        file_idx: usize,
        scroll_list_pos: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_file_idx = file_idx;
        self.pending_select_path = None;
        self.active_hunk_idx = None;
        self.highlighted_line_idx = None;
        if self.comment_target.take().is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        if let Some(pos) = scroll_list_pos {
            self.files_scroll.scroll_to_item(pos);
        }
        if self.is_narrow {
            self.narrow_rail_override = Some(false);
        }
        cx.notify();
    }

    fn open_comment_for_line(
        &mut self,
        target: InlineCommentTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.comment_target = Some(target);
        self.comment_input
            .update(cx, |inp, cx| inp.focus(window, cx));
        cx.notify();
    }

    fn submit_line_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.comment_target.clone() else {
            return;
        };
        let note = self.comment_input.read(cx).value().trim().to_string();
        if note.is_empty() {
            if self.source_mode == DiffSourceMode::PullRequests {
                self.show_toast(ToastTone::Info, "Enter a comment before posting.", cx);
            } else {
                self.comment_target = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
            }
            return;
        }

        if self.source_mode == DiffSourceMode::PullRequests {
            if self.pr_posting_comment {
                return;
            }
            let Some(pr) = self.selected_pr.clone() else {
                self.show_toast(ToastTone::Danger, "Select a pull request first.", cx);
                return;
            };
            let line_u32 = u32::try_from(target.line_no).unwrap_or(1).max(1);
            let root = self.repo_root.clone();
            let path = target.file_path.clone();
            let side = target.side;
            let generation = self.pr_generation;
            self.pr_posting_comment = true;
            cx.notify();

            self._pr_comment_task = Some(cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        post_github_pr_inline_comment(
                            &root,
                            pr.number,
                            None,
                            &path,
                            line_u32,
                            side,
                            &note,
                        )?;
                        fetch_github_pr_comments(&root, pr.number)
                    })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    view.pr_posting_comment = false;
                    match result {
                        Ok(comments) => {
                            if view.pr_generation == generation {
                                view.pr_comments = comments;
                                view.comment_target = None;
                                view.comment_input.update(cx, |i, cx| i.clear(cx));
                            }
                            view.show_toast(
                                ToastTone::Success,
                                format!("Posted comment on {}:{}", target.file_path, line_u32),
                                cx,
                            );
                        }
                        Err(err) => {
                            view.show_toast(
                                ToastTone::Danger,
                                format!("Failed to post comment: {err}"),
                                cx,
                            );
                        }
                    }
                    cx.notify();
                });
            }));
            window.focus(&self.focus_handle, cx);
            return;
        }

        self.comment_target = None;
        self.comment_input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.focus_handle, cx);
        let prompt = format!(
            "Review comment on `{}:{}`:\n```\n{}\n```\n\nFeedback: {}",
            target.file_path, target.line_no, target.code_text, note
        );
        cx.emit(DiffViewEvent::SendReviewComment {
            cwd: self.repo_root.clone(),
            prompt,
        });
        cx.notify();
    }

    fn refresh_pr_list(&mut self, cx: &mut Context<Self>) {
        self.pr_list_generation = self.pr_list_generation.wrapping_add(1);
        let generation = self.pr_list_generation;
        self.pr_list_loading = true;
        self.pr_list_error = None;
        cx.notify();

        let root = self.repo_root.clone();
        self._pr_list_task = Some(cx.spawn(async move |this, cx| {
            let (available, list_result) = cx
                .background_spawn(async move {
                    let available = is_gh_cli_available();
                    if !available {
                        return (
                            false,
                            Err(
                                "GitHub CLI (`gh`) not found. Install via `brew install gh` and run `gh auth login`."
                                    .to_string(),
                            ),
                        );
                    }
                    let res = list_github_prs(&root);
                    (true, res)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.pr_list_generation != generation {
                    return;
                }
                view.gh_available = available;
                view.gh_checked = true;
                view.pr_list_loading = false;
                match list_result {
                    Ok(prs) => {
                        view.pr_list_error = None;
                        view.pr_list = prs;
                        // Keep selected_pr metadata fresh if still in list.
                        if let Some(sel) = view.selected_pr.as_ref()
                            && let Some(updated) =
                                view.pr_list.iter().find(|p| p.number == sel.number)
                        {
                            view.selected_pr = Some(updated.clone());
                        }
                    }
                    Err(err) => {
                        view.pr_list_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn select_pr(&mut self, pr: GithubPrSummary, window: &mut Window, cx: &mut Context<Self>) {
        self.close_all_popovers(cx);
        let switching_pr = self.selected_pr.as_ref().map(|p| p.number) != Some(pr.number);
        self.selected_pr = Some(pr.clone());
        self.selected_file_idx = 0;
        self.active_hunk_idx = None;
        self.highlighted_line_idx = None;
        if switching_pr {
            self.pr_files = Arc::new(Vec::new());
            self.pr_file_cache = Arc::new(Vec::new());
            self.pr_comments.clear();
            self.pr_diff_error = None;
        }
        if self.comment_target.take().is_some() {
            window.focus(&self.focus_handle, cx);
        }
        self.diff_scroll.set_offset(point(px(0.0), px(0.0)));
        self.load_pr_diff_and_comments(pr.number, cx);
    }

    fn load_pr_diff_and_comments(&mut self, pr_number: u64, cx: &mut Context<Self>) {
        self.pr_generation = self.pr_generation.wrapping_add(1);
        let generation = self.pr_generation;
        self.pr_diff_loading = true;
        self.pr_diff_error = None;
        cx.notify();

        let root = self.repo_root.clone();
        self._pr_diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let files = fetch_github_pr_diff(&root, pr_number)?;
                    let comments = fetch_github_pr_comments(&root, pr_number).unwrap_or_default();
                    let cache: Vec<CachedFileRenderData> = files
                        .iter()
                        .map(CachedFileRenderData::from_diff_file)
                        .collect();
                    Ok::<(Vec<DiffFile>, Vec<CachedFileRenderData>, Vec<GithubPrComment>), String>((
                        files, cache, comments,
                    ))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.pr_generation != generation {
                    return;
                }
                view.pr_diff_loading = false;
                match result {
                    Ok((files, cache, comments)) => {
                        let prev_path = view
                            .pr_files
                            .get(view.selected_file_idx)
                            .map(|f| f.path.clone());
                        if let Some(prev) = prev_path
                            && let Some(pos) = files.iter().position(|f| f.path == prev)
                        {
                            view.selected_file_idx = pos;
                        } else if view.selected_file_idx >= files.len() {
                            view.selected_file_idx = 0;
                        }
                        view.pr_files = Arc::new(files);
                        view.pr_file_cache = Arc::new(cache);
                        view.pr_comments = comments;
                        view.pr_diff_error = None;
                    }
                    Err(err) => {
                        view.pr_diff_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn submit_pr_review(
        &mut self,
        action: GithubReviewAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pr_submitting_review {
            return;
        }
        let Some(pr) = self.selected_pr.clone() else {
            self.show_toast(ToastTone::Danger, "Select a pull request to review.", cx);
            return;
        };
        let body = self.pr_review_input.read(cx).value().trim().to_string();
        if action != GithubReviewAction::Approve && body.is_empty() {
            self.show_toast(
                ToastTone::Info,
                format!("Add a review summary before choosing {}.", action.label()),
                cx,
            );
            return;
        }

        let root = self.repo_root.clone();
        let generation = self.pr_generation;
        self.pr_submitting_review = true;
        cx.notify();

        self._pr_review_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    submit_github_pr_review(&root, pr.number, action, &body)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.pr_submitting_review = false;
                match result {
                    Ok(()) => {
                        if view.pr_generation == generation {
                            view.pr_review_input.update(cx, |i, cx| i.clear(cx));
                            popover::close_popup(view, cx, |v| &mut v.pr_review_popup);
                        }
                        view.show_toast(
                            ToastTone::Success,
                            format!("Submitted '{}' review on PR #{}", action.label(), pr.number),
                            cx,
                        );
                    }
                    Err(err) => {
                        view.show_toast(
                            ToastTone::Danger,
                            format!("Review failed: {err}"),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        }));
        window.focus(&self.focus_handle, cx);
    }

    fn open_selected_in_editor(&self, cx: &mut Context<Self>) {
        let Some(file) = self.active_files().get(self.selected_file_idx) else {
            return;
        };
        let base_root = match self.source_mode {
            DiffSourceMode::Local => self
                .snapshot
                .as_ref()
                .map(|s| s.repo_root.as_path())
                .unwrap_or(self.repo_root.as_path()),
            DiffSourceMode::PullRequests => self.repo_root.as_path(),
        };
        let Some(path) = safe_relative_diff_path(base_root, &file.path) else {
            return;
        };
        let line = self
            .comment_target
            .as_ref()
            .filter(|t| t.file_path == file.path)
            .map(|t| t.line_no)
            .or_else(|| {
                file.lines
                    .iter()
                    .find_map(|l| {
                        matches!(l.kind, DiffLineKind::Added)
                            .then_some(l.new_line)
                            .flatten()
                    })
                    .or_else(|| file.lines.iter().find_map(|l| l.new_line))
                    .map(|n| n as usize)
            });
        cx.emit(DiffViewEvent::OpenInEditor { path, line });
    }

    fn filtered_file_indices(&self, cx: &Context<Self>) -> Vec<usize> {
        let files = self.active_files();
        let query = self.file_filter_input.read(cx).value();
        filter_diff_files(files, query)
    }

    fn step_file(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.filtered_file_indices(cx);
        if indices.is_empty() {
            return;
        }
        let pos = indices
            .iter()
            .position(|&i| i == self.selected_file_idx)
            .unwrap_or(0);
        let next_pos = if delta >= 0 {
            (pos + delta as usize).min(indices.len() - 1)
        } else {
            pos.saturating_sub(delta.unsigned_abs())
        };
        let next_file_idx = indices[next_pos];
        if next_file_idx != self.selected_file_idx {
            self.select_file_idx(next_file_idx, Some(next_pos), window, cx);
        }
    }

    fn step_file_wrapped(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let indices = self.filtered_file_indices(cx);
        let Some(next_file_idx) = step_file_index_wrapped(&indices, self.selected_file_idx, delta)
        else {
            return;
        };
        let next_pos = indices.iter().position(|&i| i == next_file_idx);
        if next_file_idx != self.selected_file_idx {
            self.select_file_idx(next_file_idx, next_pos, window, cx);
        }
    }

    fn active_comments_slice(&self) -> &[GithubPrComment] {
        if self.source_mode == DiffSourceMode::PullRequests {
            &self.pr_comments
        } else {
            &[]
        }
    }

    fn jump_hunk(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(file) = self.active_files().get(self.selected_file_idx) else {
            return;
        };
        let file_comments = group_pr_comments_for_file(file, self.active_comments_slice());
        let file_level_offset = usize::from(!file_comments.file_level.is_empty());

        let comment_target = self
            .comment_target
            .as_ref()
            .filter(|t| t.file_path == file.path)
            .map(|t| (t.line_idx, t.side));
        let comment_line_idx = comment_target.map(|(idx, _)| idx);

        let hunk_row_positions: Vec<usize> = match self.view_mode {
            DiffViewMode::Unified => hunk_scroll_child_indices_unified(
                &file.lines,
                comment_line_idx,
                &file_comments.by_line_idx,
                file_level_offset,
            ),
            DiffViewMode::Split => {
                if let Some(cached) = self.active_file_cache().get(self.selected_file_idx) {
                    hunk_scroll_child_indices_split(
                        &cached.split_rows,
                        comment_target,
                        &file_comments.by_line_idx,
                        file_level_offset,
                    )
                } else {
                    let rows = pair_split_diff_rows(&file.lines);
                    hunk_scroll_child_indices_split(
                        &rows,
                        comment_target,
                        &file_comments.by_line_idx,
                        file_level_offset,
                    )
                }
            }
        };

        if hunk_row_positions.is_empty() {
            return;
        }

        let next_hunk = match self.active_hunk_idx {
            Some(curr) => {
                if delta >= 0 {
                    (curr + delta as usize).min(hunk_row_positions.len() - 1)
                } else {
                    curr.saturating_sub(delta.unsigned_abs())
                }
            }
            None => {
                if delta >= 0 {
                    0
                } else {
                    hunk_row_positions.len() - 1
                }
            }
        };

        let next_highlighted = file
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| matches!(l.kind, DiffLineKind::HunkHeader))
            .nth(next_hunk)
            .map(|(idx, _)| idx);

        self.active_hunk_idx = Some(next_hunk);
        self.highlighted_line_idx = next_highlighted;

        if let Some(&row_idx) = hunk_row_positions.get(next_hunk) {
            match self.view_mode {
                DiffViewMode::Unified => {
                    let cur_x = self.diff_scroll.offset().x;
                    self.diff_scroll
                        .set_offset(point(cur_x, px(-(row_idx as f32 * UNIFIED_ROW_HEIGHT_PX))));
                }
                DiffViewMode::Split => {
                    self.diff_scroll.scroll_to_item(row_idx);
                }
            }
        }
        cx.notify();
    }

    fn jump_to_line(&mut self, line_idx: usize, cx: &mut Context<Self>) {
        let Some(file) = self.active_files().get(self.selected_file_idx) else {
            return;
        };
        if file.lines.is_empty() {
            return;
        }
        let clamped_idx = line_idx.min(file.lines.len().saturating_sub(1));
        let next_active_hunk = hunk_index_for_line(&file.lines, clamped_idx);

        let file_comments = group_pr_comments_for_file(file, self.active_comments_slice());
        let file_level_offset = usize::from(!file_comments.file_level.is_empty());
        let comment_target = self
            .comment_target
            .as_ref()
            .filter(|t| t.file_path == file.path)
            .map(|t| (t.line_idx, t.side));

        let unified_target_y = if self.view_mode == DiffViewMode::Unified {
            let mut visual_rows = file_level_offset as f32 * 3.0;
            for idx in 0..clamped_idx {
                visual_rows += 1.0;
                if let Some(comments) = file_comments.by_line_idx.get(&idx) {
                    visual_rows += comments.len() as f32 * 3.0;
                }
                if comment_target.is_some_and(|(c_idx, _)| c_idx == idx) {
                    visual_rows += 5.0;
                }
            }
            Some(((visual_rows - 2.0).max(0.0)) * UNIFIED_ROW_HEIGHT_PX)
        } else {
            None
        };

        let split_target_chunk = if self.view_mode == DiffViewMode::Split {
            if let Some(cached) = self.active_file_cache().get(self.selected_file_idx) {
                split_chunk_index_for_line(
                    &cached.split_rows,
                    clamped_idx,
                    comment_target,
                    &file_comments.by_line_idx,
                    file_level_offset,
                )
            } else {
                let rows = pair_split_diff_rows(&file.lines);
                split_chunk_index_for_line(
                    &rows,
                    clamped_idx,
                    comment_target,
                    &file_comments.by_line_idx,
                    file_level_offset,
                )
            }
        } else {
            None
        };

        self.highlighted_line_idx = Some(clamped_idx);
        self.active_hunk_idx = next_active_hunk;

        if let Some(target_y) = unified_target_y {
            let cur_x = self.diff_scroll.offset().x;
            self.diff_scroll.set_offset(point(cur_x, px(-target_y)));
        } else if let Some(idx) = split_target_chunk {
            self.diff_scroll.scroll_to_item(idx);
        }
        cx.notify();
    }

    fn any_text_input_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.comment_input.read(cx).is_focused(window)
            || self.pr_review_input.read(cx).is_focused(window)
            || self
                .file_filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .pr_filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if self.pr_picker_popup.is_open() {
                popover::close_popup(self, cx, |v| &mut v.pr_picker_popup);
                window.focus(&self.focus_handle, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.pr_review_popup.is_open() {
                popover::close_popup(self, cx, |v| &mut v.pr_review_popup);
                window.focus(&self.focus_handle, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.comment_target.take().is_some() {
                window.focus(&self.focus_handle, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        // ⌘B toggles the left file-tree sidebar cleanly.
        if event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.shift
            && key.eq_ignore_ascii_case("b")
        {
            self.toggle_file_rail(cx);
            cx.stop_propagation();
            return;
        }

        if self.any_text_input_focused(window, cx) {
            return;
        }

        if event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
        {
            return;
        }

        match key {
            "[" => {
                self.step_file_wrapped(-1, window, cx);
                cx.stop_propagation();
            }
            "]" => {
                self.step_file_wrapped(1, window, cx);
                cx.stop_propagation();
            }
            "j" | "down" => {
                self.step_file(1, window, cx);
                cx.stop_propagation();
            }
            "k" | "up" => {
                self.step_file(-1, window, cx);
                cx.stop_propagation();
            }
            "n" => {
                self.jump_hunk(1, cx);
                cx.stop_propagation();
            }
            "p" => {
                self.jump_hunk(-1, cx);
                cx.stop_propagation();
            }
            "s" | "S" => {
                self.toggle_view_mode(cx);
                cx.stop_propagation();
            }
            "/" => {
                if !self.effective_show_rail() {
                    self.toggle_file_rail(cx);
                }
                self.file_filter_input
                    .update(cx, |inp, cx| inp.focus(window, cx));
                cx.stop_propagation();
            }
            "o" => {
                self.open_selected_in_editor(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub fn display_title(&self) -> SharedString {
        if let Some(review) = &self.review {
            return format!("Review: {}", review.checkout.name).into();
        }
        if self.source_mode == DiffSourceMode::PullRequests
            && let Some(pr) = &self.selected_pr
        {
            return SharedString::from(format!("PR #{} · {}", pr.number, pr.title));
        }
        let repo = self
            .repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repo");
        SharedString::from(format!("diff · {repo}"))
    }

    fn apply_review(&mut self, cx: &mut Context<Self>) {
        let Some(review) = &mut self.review else { return };
        if review.applying || review.tree.is_none() {
            return;
        }
        if !review.confirming {
            review.confirming = true;
            cx.notify();
            return;
        }
        let Some(tree) = review.tree.take() else { return };
        review.applying = true;
        review.confirming = false;
        let checkout = review.checkout.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                term_core::checkout::apply_checkout(&checkout, &tree)
            }).await;
            let _ = this.update(cx, |view, cx| {
                if let Some(review) = &mut view.review {
                    review.applying = false;
                    review.message = Some(match result {
                        Ok(()) => "Applied to the original folder as unstaged changes.".into(),
                        Err(err) => format!("Could not apply: {err:#}"),
                    });
                    cx.notify();
                }
            });
        }).detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.source_mode {
            DiffSourceMode::Local => self.spawn_refresh(true, cx),
            DiffSourceMode::PullRequests => {
                self.refresh_pr_list(cx);
                if let Some(pr) = self.selected_pr.as_ref() {
                    let num = pr.number;
                    self.load_pr_diff_and_comments(num, cx);
                }
            }
        }
    }

    fn refresh_if_changed(&mut self, cx: &mut Context<Self>) {
        // Keep the reviewed tree fixed until the user explicitly refreshes.
        if self.review.is_none() {
            self.spawn_refresh(false, cx);
        }
    }

    fn spawn_refresh(&mut self, force_notify: bool, cx: &mut Context<Self>) {
        let checkout = if let Some(review) = &mut self.review {
            if review.applying {
                return;
            }
            review.tree = None;
            review.confirming = false;
            review.message = None;
            cx.notify();
            Some(review.checkout.clone())
        } else {
            None
        };
        let root = self.repo_root.clone();
        let requested_scope = self.scope;
        let prev_snap = self.snapshot.clone();
        let prev_cache = Arc::clone(&self.file_cache);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (snap, next_cache, tree) = cx
                .background_spawn(async move {
                    let (snap, tree) = if let Some(checkout) = checkout {
                        match term_core::checkout::checkout_diff(&checkout) {
                            Ok((snap, tree)) => (snap, Some(tree)),
                            Err(err) => (GitDiffSnapshot {
                                repo_root: root,
                                branch: None,
                                files: Vec::new(),
                                total_additions: 0,
                                total_deletions: 0,
                                error: Some(format!("{err:#}")),
                            }, None),
                        }
                    } else {
                        (collect_git_diff_scoped(&root, requested_scope), None)
                    };
                    if prev_snap.as_deref() == Some(&snap) {
                        return (snap, None, tree);
                    }
                    let cache: Vec<CachedFileRenderData> = snap
                        .files
                        .iter()
                        .map(|file| {
                            if let Some(prev) = prev_snap.as_deref()
                                && let Some(prev_idx) = prev
                                    .files
                                    .iter()
                                    .position(|pf| pf.path == file.path && pf.lines == file.lines)
                                && let Some(existing) = prev_cache.get(prev_idx)
                            {
                                return existing.clone();
                            }
                            CachedFileRenderData::from_diff_file(file)
                        })
                        .collect();
                    (snap, Some(Arc::new(cache)), tree)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.scope != requested_scope {
                    return;
                }
                if let Some(review) = &mut view.review {
                    review.tree = tree;
                }

                let pending = view.pending_select_path.take();
                let unchanged = view.snapshot.as_deref() == Some(&snap);

                if unchanged && pending.is_none() && !force_notify {
                    return;
                }

                let prev_path = view
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.files.get(view.selected_file_idx))
                    .map(|f| f.path.clone());

                if view.source_mode == DiffSourceMode::Local {
                    if let Some(target_path) = pending {
                        if let Some(pos) = snap.files.iter().position(|f| f.path == target_path) {
                            view.selected_file_idx = pos;
                            view.active_hunk_idx = None;
                            view.highlighted_line_idx = None;
                            view.diff_scroll.set_offset(point(px(0.0), px(0.0)));
                        } else if view.selected_file_idx >= snap.files.len() {
                            view.selected_file_idx = 0;
                        }
                    } else if let Some(prev) = prev_path
                        && let Some(pos) = snap.files.iter().position(|f| f.path == prev)
                    {
                        view.selected_file_idx = pos;
                    } else if view.selected_file_idx >= snap.files.len() {
                        view.selected_file_idx = 0;
                    }

                    if let Some(target) = &view.comment_target {
                        let still_valid = snap
                            .files
                            .iter()
                            .find(|f| f.path == target.file_path)
                            .is_some_and(|f| target.line_idx < f.lines.len());
                        if !still_valid {
                            view.comment_target = None;
                        }
                    }
                }

                if let Some(cache) = next_cache {
                    view.file_cache = cache;
                } else if view.file_cache.len() != snap.files.len() {
                    let rebuilt = snap
                        .files
                        .iter()
                        .map(CachedFileRenderData::from_diff_file)
                        .collect();
                    view.file_cache = Arc::new(rebuilt);
                }

                view.snapshot = Some(Arc::new(snap));
                cx.notify();
            });
        }));
    }

    fn render_pr_comment_card(
        &self,
        comment: &GithubPrComment,
        card_id: SharedString,
        bt: &BezelTheme,
    ) -> AnyElement {
        let ts = format_compact_timestamp(&comment.created_at);
        let line_badge = comment.line.map(|l| {
            let side_short = if comment.side.eq_ignore_ascii_case("LEFT") {
                "OLD"
            } else {
                "NEW"
            };
            format!("{side_short} L{l}")
        });

        div()
            .id(card_id)
            .w_full()
            .max_w(px(680.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bt.surface)
            .border_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .gap(px(5.0))
            .font_family(ui_font_sans(bt))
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
                                div()
                                    .size(px(18.0))
                                    .rounded_full()
                                    .bg(bt.accent.opacity(0.16))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        bicons::icon(glyph::GitPullRequest)
                                            .size(px(10.5))
                                            .text_color(bt.accent),
                                    ),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child(format!("@{}", comment.author)),
                            )
                            .when_some(line_badge, |el, badge| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bt.ink(0.06))
                                        .font_family(ui_font_mono(bt))
                                        .text_size(px(10.0))
                                        .text_color(bt.text_muted)
                                        .child(badge),
                                )
                            }),
                    )
                    .when(!ts.is_empty(), |el| {
                        el.child(
                            div()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_faint)
                                .child(ts),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(bt.text_muted)
                    .child(comment.body.clone()),
            )
            .into_any_element()
    }

    fn render_pr_comments_block(
        &self,
        comments: &[&GithubPrComment],
        key_prefix: &str,
        bt: &BezelTheme,
    ) -> AnyElement {
        div()
            .w_full()
            .px(px(12.0))
            .py(px(5.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(comments.iter().enumerate().map(|(i, c)| {
                self.render_pr_comment_card(
                    c,
                    SharedString::from(format!("{key_prefix}-{i}-{}", c.id)),
                    bt,
                )
            }))
            .into_any_element()
    }

    fn render_inline_comment_composer(
        &self,
        args: InlineCommentComposerArgs<'_>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let InlineCommentComposerArgs {
            file_path,
            file_idx,
            line_idx,
            target_line,
            side,
            pane_key,
        } = args;
        let short_name = Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(file_path)
            .to_string();
        let hover_bg = bt.element_hover;
        let is_pr_mode = self.source_mode == DiffSourceMode::PullRequests;
        let submit_label = if is_pr_mode {
            if self.pr_posting_comment {
                "Posting…"
            } else {
                "Post Comment"
            }
        } else {
            "Send to Agent"
        };
        let header_caption = if is_pr_mode {
            format!("GitHub PR Comment · {side}")
        } else {
            "Inline Review Comment".to_string()
        };

        div()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "diff-inline-composer-{pane_key}-{file_idx}-{line_idx}"
                    )))
                    .w_full()
                    .max_w(px(680.0))
                    .p(px(10.0))
                    .rounded(px(BezelTheme::panel_radius()))
                    .bg(bt.surface)
                    .border_1()
                    .border_color(bt.border_strong)
                    .shadow(bezel::theme::content_shadows())
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .font_family(ui_font_sans(bt))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.tag(format!("{short_name}:{target_line}"))
                                            .id(SharedString::from(format!(
                                                "diff-comment-anchor-tag-{pane_key}-{file_idx}-{line_idx}"
                                            )))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.comment_target = None;
                                                window.focus(&this.focus_handle, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .child(header_caption),
                                    ),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_faint)
                                    .child("Enter to submit · Esc to cancel"),
                            ),
                    )
                    .child(div().w_full().child(self.comment_input.clone()))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .child(
                                bt.button("Cancel", ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("diff-cancel-comment", pane_key))
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.comment_target = None;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                bt.button(submit_label, ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(("diff-send-comment", pane_key))
                                    .when(self.pr_posting_comment, |b| b.opacity(0.6))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.submit_line_comment(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_comment_gutter_button(
        &self,
        args: CommentGutterButtonArgs,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let CommentGutterButtonArgs {
            btn_id,
            row_group,
            is_anchor,
            file_path,
            line_idx,
            target_line,
            side,
            code_text,
        } = args;
        let hover_bg = bt.accent.opacity(0.18);
        let accent = bt.accent;
        let muted = bt.text_muted;
        let is_pr_mode = self.source_mode == DiffSourceMode::PullRequests;

        div()
            .id(btn_id)
            .flex_none()
            .size(px(18.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(is_anchor, |el| el.bg(hover_bg))
            .when(!is_anchor, |el| {
                el.opacity(0.0)
                    .group_hover(row_group, |s| s.opacity(1.0))
                    .hover(move |s| s.bg(hover_bg))
            })
            .tooltip(move |window, cx| {
                Tooltip::text(
                    if is_pr_mode {
                        "Add GitHub PR inline comment"
                    } else {
                        "Add inline review comment"
                    },
                    window,
                    cx,
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_comment_for_line(
                    InlineCommentTarget {
                        file_path: file_path.clone(),
                        line_idx,
                        line_no: target_line,
                        side,
                        code_text: code_text.clone(),
                    },
                    window,
                    cx,
                );
            }))
            .child(
                bicons::icon(if is_pr_mode {
                    glyph::Plus
                } else {
                    glyph::MessageSquarePlus
                })
                .size(px(11.5))
                .text_color(if is_anchor { accent } else { muted }),
            )
            .into_any_element()
    }

    fn render_unified_lines(
        &self,
        ctx: &DiffLinesRenderCtx<'_>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let DiffLinesRenderCtx {
            file,
            cached,
            file_comments,
            file_idx,
            pane_key,
        } = *ctx;
        let mut line_elements: Vec<AnyElement> =
            Vec::with_capacity(file.lines.len() + file_comments.by_line_idx.len() + 2);
        let mut hunk_counter = 0usize;
        let word_alpha = if bt.appearance.is_dark() { 0.34 } else { 0.28 };

        if !file_comments.file_level.is_empty() {
            line_elements.push(self.render_pr_comments_block(
                &file_comments.file_level,
                &format!("diff-u-file-cmt-{pane_key}-{file_idx}"),
                bt,
            ));
        }

        for (global_line_idx, line) in file.lines.iter().enumerate() {
            let is_comment_anchor = self
                .comment_target
                .as_ref()
                .is_some_and(|t| t.file_path == file.path && t.line_idx == global_line_idx);
            let is_highlighted_line = self.highlighted_line_idx == Some(global_line_idx);

            let is_code_line = matches!(
                line.kind,
                DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context
            );

            if matches!(line.kind, DiffLineKind::HunkHeader) {
                let is_active_hunk = self.active_hunk_idx == Some(hunk_counter);
                hunk_counter += 1;
                line_elements.push(
                    div()
                        .id(SharedString::from(format!(
                            "diff-hunk-{pane_key}-{file_idx}-{global_line_idx}"
                        )))
                        .min_w_full()
                        .px(px(10.0))
                        .py(px(4.0))
                        .bg(bt.diff_hunk_bg)
                        .border_y_1()
                        .border_color(if is_active_hunk || is_highlighted_line {
                            bt.accent.opacity(0.55)
                        } else {
                            bt.border_faint
                        })
                        .font_family(ui_font_mono(bt))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .whitespace_nowrap()
                        .child(line.text.clone())
                        .into_any_element(),
                );
                continue;
            }

            if matches!(line.kind, DiffLineKind::Meta) {
                line_elements.push(
                    div()
                        .id(SharedString::from(format!(
                            "diff-meta-{pane_key}-{file_idx}-{global_line_idx}"
                        )))
                        .min_w_full()
                        .px(px(10.0))
                        .py(px(2.5))
                        .font_family(ui_font_mono(bt))
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .whitespace_nowrap()
                        .child(line.text.clone())
                        .into_any_element(),
                );
                continue;
            }

            let (row_bg, prefix, gutter_color, inline_wash, side) = match line.kind {
                DiffLineKind::Added => (
                    bt.diff_add.opacity(0.10),
                    "+",
                    bt.diff_add,
                    Some(bt.diff_add.opacity(word_alpha)),
                    "RIGHT",
                ),
                DiffLineKind::Removed => (
                    bt.diff_del.opacity(0.10),
                    "-",
                    bt.diff_del,
                    Some(bt.diff_del.opacity(word_alpha)),
                    "LEFT",
                ),
                _ => (gpui::transparent_black(), " ", bt.text_faint, None, "RIGHT"),
            };

            let old_num = line
                .old_line
                .map(|n| format!("{n:>4}"))
                .unwrap_or_else(|| "    ".to_string());
            let new_num = line
                .new_line
                .map(|n| format!("{n:>4}"))
                .unwrap_or_else(|| "    ".to_string());
            let target_line = if side == "LEFT" {
                line.old_line.or(line.new_line).unwrap_or(1) as usize
            } else {
                line.new_line.or(line.old_line).unwrap_or(1) as usize
            };
            let row_group: SharedString =
                format!("diff-u-grp-{pane_key}-{file_idx}-{global_line_idx}").into();

            let cached_spans = cached
                .syntax_spans
                .get(global_line_idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let changed_ranges = cached
                .unified_word_diffs
                .get(&global_line_idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let code_el = render_highlighted_code_cached(
                &line.text,
                cached_spans,
                changed_ranges,
                inline_wash,
                bt,
            );

            line_elements.push(
                div()
                    .id(SharedString::from(format!(
                        "diff-ln-{pane_key}-{file_idx}-{global_line_idx}"
                    )))
                    .group(row_group.clone())
                    .min_w_full()
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(if is_comment_anchor {
                        bt.selection.opacity(if bt.appearance.is_dark() {
                            0.24
                        } else {
                            0.42
                        })
                    } else if is_highlighted_line {
                        bt.accent.opacity(if bt.appearance.is_dark() {
                            0.18
                        } else {
                            0.14
                        })
                    } else {
                        row_bg
                    })
                    .when(is_comment_anchor || is_highlighted_line, |el| {
                        el.border_l_2().border_color(bt.accent)
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .font_family(ui_font_mono(bt))
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .when(is_code_line, |el| {
                        el.child(self.render_comment_gutter_button(
                            CommentGutterButtonArgs {
                                btn_id: SharedString::from(format!(
                                    "diff-cmt-btn-{pane_key}-{file_idx}-{global_line_idx}"
                                )),
                                row_group,
                                is_anchor: is_comment_anchor,
                                file_path: file.path.clone(),
                                line_idx: global_line_idx,
                                target_line,
                                side,
                                code_text: line.text.clone(),
                            },
                            bt,
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .text_color(bt.text_faint)
                            .whitespace_nowrap()
                            .child(old_num)
                            .child(new_num),
                    )
                    .child(
                        div()
                            .w(px(10.0))
                            .flex_shrink_0()
                            .font_weight(FontWeight::BOLD)
                            .text_color(gutter_color)
                            .child(prefix),
                    )
                    .child(div().flex_shrink_0().whitespace_nowrap().child(code_el))
                    .into_any_element(),
            );

            if let Some(comments) = file_comments.by_line_idx.get(&global_line_idx) {
                line_elements.push(self.render_pr_comments_block(
                    comments,
                    &format!("diff-u-cmt-{pane_key}-{file_idx}-{global_line_idx}"),
                    bt,
                ));
            }

            if is_comment_anchor {
                line_elements.push(self.render_inline_comment_composer(
                    InlineCommentComposerArgs {
                        file_path: &file.path,
                        file_idx,
                        line_idx: global_line_idx,
                        target_line,
                        side,
                        pane_key,
                    },
                    bt,
                    cx,
                ));
            }
        }

        line_elements
    }

    fn render_split_side_cell(
        &self,
        side: Option<&SplitDiffCell>,
        is_right: bool,
        ctx: &SplitSideCellCtx<'_>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let SplitSideCellCtx {
            file_path,
            file_idx,
            row_idx,
            pane_key,
            cached_syntax,
        } = *ctx;
        let side_key = if is_right { "r" } else { "l" };
        let diff_side = if is_right { "RIGHT" } else { "LEFT" };
        let Some(cell) = side else {
            return div()
                .min_w_full()
                .h(px(SPLIT_ROW_HEIGHT_PX))
                .px(px(6.0))
                .bg(bt.band)
                .into_any_element();
        };

        let is_comment_anchor = self.comment_target.as_ref().is_some_and(|t| {
            t.file_path == file_path && t.line_idx == cell.source_index && t.side == diff_side
        });
        let is_highlighted_line = self.highlighted_line_idx == Some(cell.source_index);
        let word_alpha = if bt.appearance.is_dark() { 0.34 } else { 0.28 };

        let (row_bg, prefix, gutter_color, inline_wash) = match cell.kind {
            DiffLineKind::Added => (
                bt.diff_add.opacity(0.10),
                "+",
                bt.diff_add,
                Some(bt.diff_add.opacity(word_alpha)),
            ),
            DiffLineKind::Removed => (
                bt.diff_del.opacity(0.10),
                "-",
                bt.diff_del,
                Some(bt.diff_del.opacity(word_alpha)),
            ),
            _ => (gpui::transparent_black(), " ", bt.text_faint, None),
        };

        let line_num = cell
            .line_number
            .map(|n| format!("{n:>4}"))
            .unwrap_or_else(|| "    ".to_string());
        let target_line = cell.line_number.unwrap_or(1) as usize;
        let cell_group: SharedString =
            format!("diff-sp-grp-{pane_key}-{file_idx}-{row_idx}-{side_key}").into();

        let cached_spans = cached_syntax
            .get(cell.source_index)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let changed_ranges = word_diff_changed_ranges(&cell.segments, cell.text.len());
        let code_el = render_highlighted_code_cached(
            &cell.text,
            cached_spans,
            &changed_ranges,
            inline_wash,
            bt,
        );

        div()
            .id(SharedString::from(format!(
                "diff-sp-cell-{pane_key}-{file_idx}-{row_idx}-{side_key}"
            )))
            .group(cell_group.clone())
            .min_w_full()
            .h(px(SPLIT_ROW_HEIGHT_PX))
            .px(px(6.0))
            .bg(if is_comment_anchor {
                bt.selection.opacity(if bt.appearance.is_dark() {
                    0.24
                } else {
                    0.42
                })
            } else if is_highlighted_line {
                bt.accent.opacity(if bt.appearance.is_dark() {
                    0.18
                } else {
                    0.14
                })
            } else {
                row_bg
            })
            .when(is_comment_anchor || is_highlighted_line, |el| {
                el.border_l_2().border_color(bt.accent)
            })
            .flex()
            .items_center()
            .gap(px(5.0))
            .font_family(ui_font_mono(bt))
            .text_size(px(12.0))
            .line_height(px(17.5))
            .child(self.render_comment_gutter_button(
                CommentGutterButtonArgs {
                    btn_id: SharedString::from(format!(
                        "diff-sp-cmt-{pane_key}-{file_idx}-{row_idx}-{side_key}"
                    )),
                    row_group: cell_group,
                    is_anchor: is_comment_anchor,
                    file_path: file_path.to_string(),
                    line_idx: cell.source_index,
                    target_line,
                    side: diff_side,
                    code_text: cell.text.clone(),
                },
                bt,
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(bt.text_faint)
                    .whitespace_nowrap()
                    .child(line_num),
            )
            .child(
                div()
                    .w(px(10.0))
                    .flex_none()
                    .font_weight(FontWeight::BOLD)
                    .text_color(gutter_color)
                    .child(prefix),
            )
            .child(div().flex_shrink_0().whitespace_nowrap().child(code_el))
            .into_any_element()
    }

    fn render_split_lines(
        &self,
        ctx: &DiffLinesRenderCtx<'_>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let DiffLinesRenderCtx {
            file,
            cached,
            file_comments,
            file_idx,
            pane_key,
        } = *ctx;
        let comment_target = self
            .comment_target
            .as_ref()
            .filter(|t| t.file_path == file.path)
            .map(|t| (t.line_idx, t.side));
        let chunks = build_split_render_chunks(
            &cached.split_rows,
            comment_target,
            &file_comments.by_line_idx,
        );
        let mut elements: Vec<AnyElement> = Vec::with_capacity(chunks.len() + 1);

        if !file_comments.file_level.is_empty() {
            elements.push(self.render_pr_comments_block(
                &file_comments.file_level,
                &format!("diff-sp-file-cmt-{pane_key}-{file_idx}"),
                bt,
            ));
        }

        for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
            match chunk {
                SplitRenderChunk::HunkHeader {
                    line_idx,
                    hunk_idx,
                    text,
                } => {
                    let is_active_hunk = self.active_hunk_idx == Some(hunk_idx);
                    let is_highlighted = self.highlighted_line_idx == Some(line_idx);
                    elements.push(
                        div()
                            .id(SharedString::from(format!(
                                "diff-sp-hunk-{pane_key}-{file_idx}-{line_idx}"
                            )))
                            .w_full()
                            .overflow_hidden()
                            .px(px(10.0))
                            .py(px(4.0))
                            .bg(bt.diff_hunk_bg)
                            .border_y_1()
                            .border_color(if is_active_hunk || is_highlighted {
                                bt.accent.opacity(0.55)
                            } else {
                                bt.border_faint
                            })
                            .font_family(ui_font_mono(bt))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .whitespace_nowrap()
                            .child(text.to_string())
                            .into_any_element(),
                    );
                }
                SplitRenderChunk::Meta { line_idx, text } => {
                    elements.push(
                        div()
                            .id(SharedString::from(format!(
                                "diff-sp-meta-{pane_key}-{file_idx}-{line_idx}"
                            )))
                            .w_full()
                            .overflow_hidden()
                            .px(px(10.0))
                            .py(px(2.5))
                            .font_family(ui_font_mono(bt))
                            .text_size(px(11.0))
                            .text_color(bt.text_faint)
                            .whitespace_nowrap()
                            .child(text.to_string())
                            .into_any_element(),
                    );
                }
                SplitRenderChunk::PairBlock {
                    start_row_idx,
                    rows,
                } => {
                    let mut left_cells = Vec::with_capacity(rows.len());
                    let mut right_cells = Vec::with_capacity(rows.len());
                    for (offset, row) in rows.iter().enumerate() {
                        let cell_ctx = SplitSideCellCtx {
                            file_path: &file.path,
                            file_idx,
                            row_idx: start_row_idx + offset,
                            pane_key,
                            cached_syntax: &cached.syntax_spans,
                        };
                        left_cells.push(self.render_split_side_cell(
                            row.left.as_ref(),
                            false,
                            &cell_ctx,
                            bt,
                            cx,
                        ));
                        right_cells.push(self.render_split_side_cell(
                            row.right.as_ref(),
                            true,
                            &cell_ctx,
                            bt,
                            cx,
                        ));
                    }

                    let left_scroll_content = div()
                        .id(SharedString::from(format!(
                            "diff-sp-l-scroll-{pane_key}-{file_idx}-{chunk_idx}"
                        )))
                        .w_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .min_w_full()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .children(left_cells),
                        );

                    let right_scroll_content = div()
                        .id(SharedString::from(format!(
                            "diff-sp-r-scroll-{pane_key}-{file_idx}-{chunk_idx}"
                        )))
                        .w_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .min_w_full()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .children(right_cells),
                        );

                    elements.push(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_stretch()
                            .child(
                                div().flex_1().min_w_0().child(scroll::Viewport::new(
                                    SharedString::from(format!(
                                        "diff-sp-l-vp-{pane_key}-{file_idx}-{chunk_idx}"
                                    )),
                                    left_scroll_content,
                                    Axis::Horizontal,
                                )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .border_l_1()
                                    .border_color(bt.border_faint)
                                    .child(scroll::Viewport::new(
                                        SharedString::from(format!(
                                            "diff-sp-r-vp-{pane_key}-{file_idx}-{chunk_idx}"
                                        )),
                                        right_scroll_content,
                                        Axis::Horizontal,
                                    )),
                            )
                            .into_any_element(),
                    );
                }
                SplitRenderChunk::PrComments {
                    anchor_line_idx,
                    comments,
                } => {
                    elements.push(self.render_pr_comments_block(
                        &comments,
                        &format!("diff-sp-cmt-{pane_key}-{file_idx}-{anchor_line_idx}"),
                        bt,
                    ));
                }
                SplitRenderChunk::InlineComposer {
                    line_idx,
                    target_line,
                    side,
                } => {
                    elements.push(self.render_inline_comment_composer(
                        InlineCommentComposerArgs {
                            file_path: &file.path,
                            file_idx,
                            line_idx,
                            target_line,
                            side,
                            pane_key,
                        },
                        bt,
                        cx,
                    ));
                }
            }
        }

        elements
    }

    fn render_minimap_rail(
        &self,
        bands: &[MinimapBand],
        file_idx: usize,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_tint = bt.accent.opacity(0.85);

        div()
            .w(px(MINIMAP_RAIL_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(bt.border_faint)
            .bg(bt.surface)
            .py(px(4.0))
            .px(px(2.0))
            .child(
                div()
                    .relative()
                    .size_full()
                    .children(bands.iter().enumerate().filter_map(|(band_idx, band)| {
                        let (color, label) = match band.kind {
                            MinimapBandKind::Added => (bt.diff_add.opacity(0.82), "Added"),
                            MinimapBandKind::Removed => (bt.diff_del.opacity(0.82), "Removed"),
                            MinimapBandKind::Modified => (bt.warning.opacity(0.86), "Modified"),
                            MinimapBandKind::HunkHeader => (bt.border_strong.opacity(0.6), "Hunk"),
                            MinimapBandKind::Context => return None,
                        };
                        let target_line_idx = band.line_index;
                        let height_frac = band.height_fraction.max(0.014);
                        let tooltip_text = format!("{label} · jump to line {}", target_line_idx + 1);

                        Some(
                            div()
                                .id(SharedString::from(format!(
                                    "diff-mm-{pane_key}-{file_idx}-{band_idx}"
                                )))
                                .absolute()
                                .left(px(0.0))
                                .right(px(0.0))
                                .top(relative(band.start_fraction.clamp(0.0, 0.99)))
                                .h(relative(height_frac.min(1.0 - band.start_fraction.clamp(0.0, 0.99))))
                                .min_h(px(3.0))
                                .rounded(px(2.0))
                                .bg(color)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_tint))
                                .tooltip(move |window, cx| {
                                    Tooltip::text(tooltip_text.clone(), window, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.jump_to_line(target_line_idx, cx);
                                })),
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_pr_picker_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let query = self.pr_filter_input.read(cx).value().to_string();
        let matched_indices = filter_github_prs(&self.pr_list, &query);
        let selected_num = self.selected_pr.as_ref().map(|p| p.number);

        let body: AnyElement = if !self.gh_available && self.gh_checked {
            div()
                .w_full()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            bicons::icon(glyph::TriangleAlert)
                                .size(px(13.0))
                                .text_color(bt.warning),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child("GitHub CLI (`gh`) not installed"),
                        ),
                )
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child("Install with `brew install gh` and authenticate using `gh auth login`, then retry."),
                )
                .child(
                    div().flex().justify_end().child(
                        bt.button("Retry", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("diff-pr-retry-gh", pane_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.refresh_pr_list(cx);
                            })),
                    ),
                )
                .into_any_element()
        } else if let Some(err) = self.pr_list_error.as_ref() {
            div()
                .w_full()
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(bt.error_strip(err.clone()).mt(px(0.0)))
                .child(
                    div().flex().justify_end().child(
                        bt.button("Retry", ButtonStyle::Secondary, None)
                            .control_size(ControlSize::Small)
                            .id(("diff-pr-retry-list", pane_key))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.refresh_pr_list(cx);
                            })),
                    ),
                )
                .into_any_element()
        } else if self.pr_list_loading && self.pr_list.is_empty() {
            div()
                .w_full()
                .py(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .text_style(TextStyle::Caption)
                .text_color(bt.text_muted)
                .child("Loading open pull requests via `gh`…")
                .into_any_element()
        } else if matched_indices.is_empty() {
            div()
                .w_full()
                .py(px(20.0))
                .px(px(12.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .child(if self.pr_list.is_empty() {
                            "No open pull requests"
                        } else {
                            "No matching pull requests"
                        }),
                )
                .into_any_element()
        } else {
            let pr_rows: Vec<AnyElement> = matched_indices
                .into_iter()
                .filter_map(|idx| self.pr_list.get(idx).cloned())
                .map(|pr| {
                    let is_selected = selected_num == Some(pr.number);
                    let pr_for_click = pr.clone();
                    popover::menu_row(bt, is_selected, None)
                        .id(SharedString::from(format!(
                            "diff-pr-opt-{pane_key}-{}",
                            pr.number
                        )))
                        .w_full()
                        .py(px(6.0))
                        .px(px(8.0))
                        .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.select_pr(pr_for_click.clone(), window, cx);
                        }))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .font_family(ui_font_mono(bt))
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(bt.accent)
                                                        .child(format!("#{}", pr.number)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_style(TextStyle::Callout)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(bt.text)
                                                        .child(pr.title.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .when(pr.is_draft, |el| {
                                                    el.child(
                                                        div()
                                                            .px(px(5.0))
                                                            .py(px(1.0))
                                                            .rounded(px(4.0))
                                                            .bg(bt.warning.opacity(0.16))
                                                            .text_size(px(9.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(bt.warning)
                                                            .child("Draft"),
                                                    )
                                                })
                                                .when(is_selected, |el| {
                                                    el.child(
                                                        bicons::icon(glyph::Check)
                                                            .size(px(12.0))
                                                            .text_color(bt.accent),
                                                    )
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_style(TextStyle::Caption)
                                                .text_color(bt.text_faint)
                                                .child(format!(
                                                    "@{} · {} → {}",
                                                    pr.author, pr.head_ref, pr.base_ref
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .font_family(ui_font_mono(bt))
                                                .text_size(px(10.0))
                                                .child(
                                                    div()
                                                        .text_color(bt.diff_add)
                                                        .child(format!("+{}", pr.additions)),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(bt.diff_del)
                                                        .child(format!("-{}", pr.deletions)),
                                                ),
                                        ),
                                ),
                        )
                        .into_any_element()
                })
                .collect();

            let list_content = div()
                .id(("diff-pr-list-scroll", pane_key))
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(pr_rows);

            div()
                .w_full()
                .h(px(260.0))
                .flex()
                .flex_col()
                .child(
                    scroll::Viewport::new(
                        SharedString::from(format!("diff-pr-list-vp-{pane_key}")),
                        list_content,
                        Axis::Vertical,
                    )
                    .fill()
                    .track_scroll(&self.pr_picker_scroll),
                )
                .into_any_element()
        };

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("diff-pr-picker-card", pane_key))
                .w(px(380.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(popover::menu_heading(bt, "Open Pull Requests"))
                        .child(
                            bt.icon_button(glyph::RefreshCw, ButtonStyle::Ghost, None)
                                .control_size(ControlSize::Small)
                                .id(("diff-pr-picker-refresh", pane_key))
                                .hover(move |s| s.bg(hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Reload pull requests", window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.refresh_pr_list(cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            bicons::icon(glyph::Search)
                                .size(px(12.0))
                                .text_color(bt.text_faint),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.pr_filter_input.clone()),
                        ),
                )
                .child(body),
            |v| &mut v.pr_picker_popup,
            cx,
        );

        popover::anchored_menu_below(
            SharedString::from(format!("diff-pr-picker-pop-{pane_key}")),
            card.into_any_element(),
            self.pr_picker_popup.closing_since(),
        )
    }

    fn render_pr_review_popover(
        &self,
        pane_key: u64,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let pr_label = self
            .selected_pr
            .as_ref()
            .map(|p| format!("Submit Review · PR #{}", p.number))
            .unwrap_or_else(|| "Submit Review".to_string());
        let busy = self.pr_submitting_review;

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("diff-pr-review-card", pane_key))
                .w(px(360.0))
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_style(TextStyle::Callout)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(pr_label),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(popover::kbd_hint(bt, "⌘↵"))
                                .child(
                                    bt.icon_button(glyph::X, ButtonStyle::Ghost, None)
                                        .control_size(ControlSize::Small)
                                        .id(("diff-pr-review-close", pane_key))
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            popover::close_popup(this, cx, |v| {
                                                &mut v.pr_review_popup
                                            });
                                            window.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(div().w_full().child(self.pr_review_input.clone()))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            bt.button(
                                if busy { "Submitting…" } else { "Approve" },
                                ButtonStyle::Prominent,
                                None,
                            )
                            .control_size(ControlSize::Small)
                            .id(("diff-pr-review-approve", pane_key))
                            .when(busy, |b| b.opacity(0.6))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.submit_pr_review(GithubReviewAction::Approve, window, cx);
                            })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bt.button("Request Changes", ButtonStyle::Destructive, None)
                                        .control_size(ControlSize::Small)
                                        .id(("diff-pr-review-changes", pane_key))
                                        .when(busy, |b| b.opacity(0.6))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.submit_pr_review(
                                                GithubReviewAction::RequestChanges,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    bt.button("Comment", ButtonStyle::Secondary, None)
                                        .control_size(ControlSize::Small)
                                        .id(("diff-pr-review-comment", pane_key))
                                        .when(busy, |b| b.opacity(0.6))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.submit_pr_review(
                                                GithubReviewAction::Comment,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                ),
            |v| &mut v.pr_review_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            SharedString::from(format!("diff-pr-review-pop-{pane_key}")),
            card.into_any_element(),
            self.pr_review_popup.closing_since(),
        )
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let show_rail = self.effective_show_rail();
        let hover_bg = bt.element_hover;
        let is_pr_mode = self.source_mode == DiffSourceMode::PullRequests;

        let active_files = self.active_files();
        let file_count = active_files.len();
        let (branch, total_add, total_del, error_msg) = if is_pr_mode {
            let (br, add, del) = match self.selected_pr.as_ref() {
                Some(pr) => (
                    Some(format!("{} → {}", pr.head_ref, pr.base_ref)),
                    pr.additions,
                    pr.deletions,
                ),
                None => (None, 0, 0),
            };
            (br, add, del, self.pr_diff_error.clone())
        } else {
            match &self.snapshot {
                Some(snap) => (
                    snap.branch.clone(),
                    snap.total_additions,
                    snap.total_deletions,
                    snap.error.clone(),
                ),
                None => (None, 0, 0, None),
            }
        };

        let repo_name = self
            .repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Diff")
            .to_string();

        let filter_query = self.file_filter_input.read(cx).value().trim().to_string();
        let filtered_indices = self.filtered_file_indices(cx);
        let active_comments = self.active_comments_slice();

        let file_rows: Vec<AnyElement> = filtered_indices
            .iter()
            .filter_map(|&idx| active_files.get(idx).map(|f| (idx, f)))
            .map(|(idx, file)| {
                let selected = idx == self.selected_file_idx;
                let status_color = match file.status {
                    DiffFileStatus::Added | DiffFileStatus::Untracked => bt.diff_add,
                    DiffFileStatus::Deleted => bt.diff_del,
                    DiffFileStatus::Renamed => bt.accent,
                    DiffFileStatus::Modified => bt.warning,
                };
                let file_name = Path::new(&file.path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&file.path)
                    .to_string();
                let parent_dir = Path::new(&file.path)
                    .parent()
                    .and_then(|p| p.to_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let comment_count = if is_pr_mode {
                    count_pr_comments_for_path(&file.path, active_comments)
                } else {
                    0
                };

                div()
                    .id(SharedString::from(format!(
                        "diff-file-row-{pane_key}-{idx}"
                    )))
                    .w_full()
                    .px(px(8.0))
                    .py(px(5.5))
                    .rounded(px(BezelTheme::control_radius()))
                    .border_1()
                    .border_color(if selected {
                        bt.selection.opacity(0.75)
                    } else {
                        gpui::transparent_black()
                    })
                    .when(selected, |el| el.bg(bt.selection.opacity(0.32)))
                    .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_file_idx(idx, None, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .bg(status_color.opacity(0.14))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(ui_font_mono(&bt))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(status_color)
                                    .child(file.status.badge()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_style(TextStyle::Callout)
                                            .font_weight(if selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if selected {
                                                bt.text
                                            } else {
                                                bt.text_muted
                                            })
                                            .truncate()
                                            .child(file_name),
                                    )
                                    .when_some(parent_dir, |el, dir| {
                                        el.child(
                                            div()
                                                .text_style(TextStyle::Caption)
                                                .text_color(bt.text_dim)
                                                .truncate()
                                                .child(dir),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .font_family(ui_font_mono(&bt))
                            .text_size(px(10.5))
                            .when(comment_count > 0, |el| {
                                el.child(
                                    div()
                                        .px(px(4.0))
                                        .py(px(0.5))
                                        .rounded(px(4.0))
                                        .bg(bt.accent.opacity(0.16))
                                        .text_color(bt.accent)
                                        .text_size(px(9.5))
                                        .child(format!("{comment_count}")),
                                )
                            })
                            .when(file.additions > 0, |el| {
                                el.child(
                                    div()
                                        .text_color(bt.diff_add)
                                        .child(format!("+{}", file.additions)),
                                )
                            })
                            .when(file.deletions > 0, |el| {
                                el.child(
                                    div()
                                        .text_color(bt.diff_del)
                                        .child(format!("-{}", file.deletions)),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect();

        let selected_file = active_files.get(self.selected_file_idx);
        let has_selected_file = selected_file.is_some();

        let pr_banner: Option<AnyElement> = if is_pr_mode
            && let Some(pr) = self.selected_pr.as_ref()
        {
            let comment_total = self.pr_comments.len();
            Some(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .bg(bt.band)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(ui_font_mono(&bt))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.accent)
                                    .child(format!("#{}", pr.number)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_style(TextStyle::Callout)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(bt.text)
                                    .child(pr.title.clone()),
                            )
                            .when(pr.is_draft, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bt.warning.opacity(0.16))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.warning)
                                        .child("Draft"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .child(format!("@{}", pr.author))
                            .when(!self.is_narrow, |el| {
                                el.child(
                                    div()
                                        .font_family(ui_font_mono(&bt))
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(format!("{} → {}", pr.head_ref, pr.base_ref)),
                                )
                            })
                            .when(comment_total > 0, |el| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bt.accent.opacity(0.14))
                                        .text_color(bt.accent)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(format!(
                                            "{comment_total} {}",
                                            if comment_total == 1 {
                                                "comment"
                                            } else {
                                                "comments"
                                            }
                                        )),
                                )
                            }),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let diff_body: AnyElement = if let Some(err) = error_msg {
            let (title, desc) = if is_pr_mode {
                (
                    "Unable to load Pull Request diff",
                    "Check your GitHub CLI authentication (`gh auth status`) and try again.",
                )
            } else {
                (
                    "Unable to read Git diff",
                    "Open a workspace inside a Git repository to inspect changes.",
                )
            };
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(bt.empty_state(
                    if is_pr_mode {
                        glyph::GitPullRequest
                    } else {
                        glyph::FileDiff
                    },
                    title,
                    desc,
                ))
                .child(div().max_w(px(520.0)).child(bt.error_strip(err).mt(px(0.0))))
                .into_any_element()
        } else if is_pr_mode && self.pr_diff_loading && !has_selected_file {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(20.0))
                .child(bt.empty_state(
                    glyph::GitPullRequest,
                    "Loading pull request diff…",
                    "Fetching changed files and inline review comments via `gh`.",
                ))
                .into_any_element()
        } else if let Some(file) = selected_file {
            let file_idx = self.selected_file_idx;
            let fallback_cache;
            let cached = match self.active_file_cache().get(file_idx) {
                Some(entry) => entry,
                None => {
                    fallback_cache = CachedFileRenderData::from_diff_file(file);
                    &fallback_cache
                }
            };
            let file_comments = group_pr_comments_for_file(file, active_comments);
            let lines_ctx = DiffLinesRenderCtx {
                file,
                cached,
                file_comments: &file_comments,
                file_idx,
                pane_key,
            };
            let line_elements = match self.view_mode {
                DiffViewMode::Unified => self.render_unified_lines(&lines_ctx, &bt, cx),
                DiffViewMode::Split => self.render_split_lines(&lines_ctx, &bt, cx),
            };

            let scroll_viewport: AnyElement = match self.view_mode {
                DiffViewMode::Unified => {
                    let unified_scroll = div()
                        .id(("diff-lines-scroll", pane_key))
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .py(px(6.0))
                        .flex()
                        .flex_row()
                        .items_start()
                        .child(
                            div()
                                .min_w_full()
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .children(line_elements),
                        );

                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            scroll::scrolls(unified_scroll, scroll::Axes::Both)
                                .track_scroll(&self.diff_scroll),
                        )
                        .child(scroll::Overlay::new(
                            SharedString::from(format!("diff-lines-vp-v-{pane_key}")),
                            &self.diff_scroll,
                            Axis::Vertical,
                        ))
                        .child(scroll::Overlay::new(
                            SharedString::from(format!("diff-lines-vp-h-{pane_key}")),
                            &self.diff_scroll,
                            Axis::Horizontal,
                        ))
                        .into_any_element()
                }
                DiffViewMode::Split => {
                    let split_scroll = div()
                        .id(("diff-lines-scroll", pane_key))
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .py(px(6.0))
                        .flex()
                        .flex_col()
                        .children(line_elements);

                    scroll::Viewport::new(
                        SharedString::from(format!("diff-lines-vp-{pane_key}")),
                        split_scroll,
                        Axis::Vertical,
                    )
                    .fill()
                    .track_scroll(&self.diff_scroll)
                    .into_any_element()
                }
            };

            let minimap_rail =
                self.render_minimap_rail(&cached.minimap_bands, file_idx, pane_key, &bt, cx);

            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .when_some(pr_banner, |el, banner| el.child(banner))
                .child(
                    div()
                        .h(px(30.0))
                        .w_full()
                        .px(px(12.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .bg(bt.surface)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .when(self.is_narrow && !show_rail, |el| {
                            el.child(
                                bt.button("Files", ButtonStyle::Secondary, None)
                                    .control_size(ControlSize::Small)
                                    .id(("diff-show-files", pane_key))
                                    .flex_none()
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Show changed files (⌘B)", window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_file_rail(cx);
                                    })),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_family(ui_font_mono(&bt))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .min_w_0()
                                        .truncate()
                                        .child(file.path.clone()),
                                )
                                .when(!self.is_narrow, |el| {
                                    el.child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_faint)
                                            .child("[/] files · n/p hunks · S split · ⌘B rail"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .font_family(ui_font_mono(&bt))
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(bt.diff_add)
                                        .child(format!("+{}", file.additions)),
                                )
                                .child(
                                    div()
                                        .text_color(bt.diff_del)
                                        .child(format!("-{}", file.deletions)),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .child(scroll_viewport),
                        )
                        .child(minimap_rail),
                )
                .into_any_element()
        } else if is_pr_mode {
            let (title, desc) = if !self.gh_available && self.gh_checked {
                (
                    "GitHub CLI (`gh`) not detected",
                    "Install `gh` (`brew install gh`) and run `gh auth login` to review GitHub pull requests inline.",
                )
            } else if let Some(err) = self.pr_list_error.as_ref() {
                ("Unable to fetch Pull Requests", err.as_str())
            } else if self.pr_list_loading {
                (
                    "Fetching open Pull Requests…",
                    "Querying GitHub via `gh pr list` in the background.",
                )
            } else if self.selected_pr.is_some() {
                (
                    "Pull Request has no changed files",
                    "This PR diff is currently empty.",
                )
            } else {
                (
                    "Select a Pull Request to review",
                    "Pick an open PR from the header menu to inspect word-level diffs, inline comments, and submit reviews.",
                )
            };

            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .px(px(20.0))
                .child(bt.empty_state(glyph::GitPullRequest, title, desc))
                .when(self.selected_pr.is_none() && self.gh_available, |el| {
                    el.child(popover::trigger_press(
                        bt.button("Browse Open PRs", ButtonStyle::Prominent, None)
                            .control_size(ControlSize::Small)
                            .id(("diff-pr-empty-open", pane_key))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                if this.pr_picker_popup.take_press_was_open() {
                                    popover::close_popup(this, cx, |v| &mut v.pr_picker_popup);
                                } else {
                                    if this.pr_review_popup.is_open() {
                                        popover::close_popup(this, cx, |v| &mut v.pr_review_popup);
                                    }
                                    if this.pr_list.is_empty() && !this.pr_list_loading {
                                        this.refresh_pr_list(cx);
                                    }
                                    this.pr_picker_popup.open(());
                                    this.pr_filter_input
                                        .update(cx, |inp, cx| inp.focus(window, cx));
                                }
                                cx.notify();
                            })),
                        |v| &mut v.pr_picker_popup,
                        cx,
                    ))
                })
                .into_any_element()
        } else {
            let (empty_title, empty_desc) = match self.scope {
                _ if self.review.is_some() && self.snapshot.is_none() => (
                    "Reading checkout…",
                    "Comparing files with their contents at creation.",
                ),
                _ if self.review.is_some() => (
                    "No changes since creation",
                    "Refresh to check for edits in this checkout.",
                ),
                DiffScope::All => (
                    "Working tree clean",
                    "Changes made by coding agents or shells appear here automatically.",
                ),
                DiffScope::Staged => (
                    "No staged changes",
                    "Stage files in the Git panel or run `git add` to inspect staged diffs.",
                ),
                DiffScope::Unstaged => (
                    "No unstaged changes",
                    "All current changes are staged or committed.",
                ),
            };
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .px(px(20.0))
                .child(bt.empty_state(glyph::Check, empty_title, empty_desc))
                .into_any_element()
        };

        let compact_header = self.header_tier.compact_controls();
        let show_header_meta = self.header_tier.show_meta();

        let source_mode_control = bt
            .toggle_group()
            .child(
                bt.toggle_group_item(
                    if show_header_meta {
                        "Local Changes"
                    } else {
                        "Local"
                    },
                    !is_pr_mode,
                )
                .id(("diff-src-local", pane_key))
                .when(compact_header, |el| el.px(px(6.0)))
                .tooltip(|window, cx| Tooltip::text("Inspect local Git working tree diff", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_source_mode(DiffSourceMode::Local, window, cx);
                })),
            )
            .child(
                bt.toggle_group_item(
                    if show_header_meta {
                        "Pull Requests"
                    } else {
                        "PRs"
                    },
                    is_pr_mode,
                )
                .id(("diff-src-prs", pane_key))
                .when(compact_header, |el| el.px(px(6.0)))
                .tooltip(|window, cx| {
                    Tooltip::text("Review GitHub Pull Requests via `gh` CLI", window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_source_mode(DiffSourceMode::PullRequests, window, cx);
                })),
            );

        let scope_control = bt
            .toggle_group()
            .child(
                bt.toggle_group_item(
                    if compact_header {
                        "All"
                    } else {
                        DiffScope::All.label()
                    },
                    self.scope == DiffScope::All,
                )
                .id(("diff-scope-all", pane_key))
                .when(compact_header, |el| el.px(px(6.0)))
                .tooltip(|window, cx| Tooltip::text("All Changes", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_scope(DiffScope::All, window, cx);
                })),
            )
            .child(
                bt.toggle_group_item(
                    if compact_header {
                        "Stg"
                    } else {
                        DiffScope::Staged.label()
                    },
                    self.scope == DiffScope::Staged,
                )
                .id(("diff-scope-staged", pane_key))
                .when(compact_header, |el| el.px(px(6.0)))
                .tooltip(|window, cx| Tooltip::text("Staged Changes", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_scope(DiffScope::Staged, window, cx);
                })),
            )
            .child(
                bt.toggle_group_item(
                    if compact_header {
                        "Unst"
                    } else {
                        DiffScope::Unstaged.label()
                    },
                    self.scope == DiffScope::Unstaged,
                )
                .id(("diff-scope-unstaged", pane_key))
                .when(compact_header, |el| el.px(px(6.0)))
                .tooltip(|window, cx| Tooltip::text("Unstaged Changes", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_scope(DiffScope::Unstaged, window, cx);
                })),
            );

        let pr_picker_open = self.pr_picker_popup.is_open();
        let pr_picker_showing = self.pr_picker_popup.get().is_some();
        let pr_trigger_label = match self.selected_pr.as_ref() {
            Some(pr) => format!("PR #{}", pr.number),
            None if self.pr_list_loading => "Loading PRs…".to_string(),
            None => "Select PR".to_string(),
        };
        let pr_picker_trigger = popover::trigger_press(
            bt.select_trigger_with(
                Some(
                    bicons::icon(glyph::GitPullRequest)
                        .size(px(12.0))
                        .text_color(if self.selected_pr.is_some() {
                            bt.accent
                        } else {
                            bt.text_muted
                        })
                        .into_any_element(),
                ),
                pr_trigger_label,
            )
            .id(("diff-pr-picker-trigger", pane_key))
            .h(px(24.0))
            .px(px(8.0))
            .py(px(0.0))
            .gap(px(5.0))
            .rounded(px(BezelTheme::control_radius()))
            .text_size(px(11.5))
            .when(pr_picker_open, |el| el.bg(bt.element_active))
            .when(!pr_picker_open, |el| el.hover(move |s| s.bg(hover_bg)))
            .tooltip(|window, cx| Tooltip::text("Switch GitHub Pull Request", window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                if this.pr_picker_popup.take_press_was_open() {
                    popover::close_popup(this, cx, |v| &mut v.pr_picker_popup);
                } else {
                    if this.pr_review_popup.is_open() {
                        popover::close_popup(this, cx, |v| &mut v.pr_review_popup);
                    }
                    if this.pr_list.is_empty() && !this.pr_list_loading {
                        this.refresh_pr_list(cx);
                    }
                    this.pr_picker_popup.open(());
                    this.pr_filter_input
                        .update(cx, |inp, cx| inp.focus(window, cx));
                }
                cx.notify();
            })),
            |v| &mut v.pr_picker_popup,
            cx,
        );
        let pr_picker_control = div()
            .relative()
            .flex_none()
            .child(pr_picker_trigger)
            .when(pr_picker_showing, |el| {
                el.child(self.render_pr_picker_popover(pane_key, &bt, cx))
            });

        let pr_review_open = self.pr_review_popup.is_open();
        let pr_review_showing = self.pr_review_popup.get().is_some();
        let pr_review_control: Option<AnyElement> = if is_pr_mode && self.selected_pr.is_some() {
            let review_trigger = popover::trigger_press(
                bt.button("Review", ButtonStyle::Prominent, None)
                    .control_size(ControlSize::Small)
                    .id(("diff-pr-review-trigger", pane_key))
                    .when(pr_review_open, |el| el.opacity(0.9))
                    .tooltip(|window, cx| Tooltip::text("Submit Pull Request Review", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        if this.pr_review_popup.take_press_was_open() {
                            popover::close_popup(this, cx, |v| &mut v.pr_review_popup);
                        } else {
                            if this.pr_picker_popup.is_open() {
                                popover::close_popup(this, cx, |v| &mut v.pr_picker_popup);
                            }
                            this.pr_review_popup.open(());
                            this.pr_review_input
                                .update(cx, |inp, cx| inp.focus(window, cx));
                        }
                        cx.notify();
                    })),
                |v| &mut v.pr_review_popup,
                cx,
            );
            Some(
                div()
                    .relative()
                    .flex_none()
                    .child(review_trigger)
                    .when(pr_review_showing, |el| {
                        el.child(self.render_pr_review_popover(pane_key, &bt, cx))
                    })
                    .into_any_element(),
            )
        } else {
            None
        };

        let mode_control = if compact_header {
            bt.toggle_group()
                .child(
                    bt.toggle_group_icon(glyph::Rows2, self.view_mode == DiffViewMode::Unified)
                        .id(("diff-mode-unified", pane_key))
                        .tooltip(|window, cx| Tooltip::text("Unified Diff (S)", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(DiffViewMode::Unified, cx);
                        })),
                )
                .child(
                    bt.toggle_group_icon(glyph::Columns2, self.view_mode == DiffViewMode::Split)
                        .id(("diff-mode-split", pane_key))
                        .tooltip(|window, cx| {
                            Tooltip::text("Side-by-Side Split Diff (S)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_view_mode(DiffViewMode::Split, cx);
                        })),
                )
        } else {
            bt.toggle_group()
                .child(
                    bt.toggle_group_item(
                        DiffViewMode::Unified.label(),
                        self.view_mode == DiffViewMode::Unified,
                    )
                    .id(("diff-mode-unified", pane_key))
                    .tooltip(|window, cx| Tooltip::text("Unified Diff (S)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_view_mode(DiffViewMode::Unified, cx);
                    })),
                )
                .child(
                    bt.toggle_group_item(
                        DiffViewMode::Split.label(),
                        self.view_mode == DiffViewMode::Split,
                    )
                    .id(("diff-mode-split", pane_key))
                    .tooltip(|window, cx| {
                        Tooltip::text("Side-by-Side Split Diff (S)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_view_mode(DiffViewMode::Split, cx);
                    })),
                )
        };

        let toolbar_actions = bt
            .control_group()
            .items_center()
            .child(
                bt.icon_button(glyph::Code, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("diff-open-editor", pane_key))
                    .when(!has_selected_file, |b| b.opacity(0.4).cursor_default())
                    .when(has_selected_file, |b| b.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| {
                        Tooltip::text("Open active file in Code Editor (o)", window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if has_selected_file {
                            this.open_selected_in_editor(cx);
                        }
                    })),
            )
            .child(
                bt.icon_button(glyph::PanelLeft, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("diff-toggle-rail", pane_key))
                    .when(show_rail, |b| b.bg(bt.element_active))
                    .when(!show_rail, |b| b.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| Tooltip::text("Toggle Files Rail (⌘B)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_file_rail(cx);
                    })),
            )
            .child(
                bt.icon_button(glyph::RefreshCw, ButtonStyle::Ghost, None)
                    .control_size(ControlSize::Small)
                    .id(("diff-refresh", pane_key))
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Refresh Diff", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh(cx);
                    })),
            );

        let header = div()
            .h(px(38.0))
            .w_full()
            .px(if compact_header { px(8.0) } else { px(12.0) })
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(if compact_header { px(6.0) } else { px(8.0) })
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(
                        bicons::icon(if is_pr_mode {
                            glyph::GitPullRequest
                        } else {
                            glyph::FileDiff
                        })
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(if is_pr_mode { bt.accent } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child(repo_name),
                    )
                    .when_some(branch.filter(|_| show_header_meta), |el, br| {
                        el.child(
                            div()
                                .flex_none()
                                .max_w(px(150.0))
                                .overflow_hidden()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.ink(0.06))
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    bicons::icon(glyph::GitBranch)
                                        .size(px(11.0))
                                        .flex_shrink_0()
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .child(br),
                                ),
                        )
                    })
                    .when(file_count > 0 && show_header_meta, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .pl(px(4.0))
                                .font_family(ui_font_mono(&bt))
                                .text_size(px(11.0))
                                .child(
                                    div()
                                        .text_color(bt.text_muted)
                                        .child(format!("{file_count}f")),
                                )
                                .child(
                                    div()
                                        .text_color(bt.diff_add)
                                        .child(format!("+{total_add}")),
                                )
                                .child(
                                    div()
                                        .text_color(bt.diff_del)
                                        .child(format!("-{total_del}")),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(if compact_header { px(4.0) } else { px(6.0) })
                    .when(self.review.is_none(), |el| el.child(source_mode_control))
                    .when(!is_pr_mode && self.review.is_none(), |el| el.child(scope_control))
                    .when(is_pr_mode, |el| el.child(pr_picker_control))
                    .when_some(pr_review_control, |el, rev| el.child(rev))
                    .child(mode_control)
                    .child(toolbar_actions),
            );

        let toast_overlay = self.toast.as_ref().map(|toast| {
            let (col, icon_glyph) = match toast.tone {
                ToastTone::Success => (bt.success, glyph::CircleCheck),
                ToastTone::Info => (bt.accent, glyph::Info),
                ToastTone::Danger => (bt.danger, glyph::TriangleAlert),
            };
            div()
                .absolute()
                .bottom(px(14.0))
                .right(px(24.0))
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(BezelTheme::panel_radius()))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(col.opacity(0.4))
                .shadow(bezel::theme::surface_shadows())
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(bicons::icon(icon_glyph).size(px(13.0)).text_color(col))
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(toast.message.clone()),
                )
        });

        let observed_layout = Rc::clone(&self.observed_layout);
        let weak_self = cx.entity().downgrade();
        let has_files = file_count > 0;
        let rail_width_px = self.rail_width.clamp(MIN_RAIL_WIDTH_PX, MAX_RAIL_WIDTH_PX);

        div()
            .size_full()
            .on_children_prepainted(move |bounds, _window, cx| {
                if let Some(first) = bounds.first() {
                    let width_px = f32::from(first.size.width);
                    let layout = ObservedDiffLayout {
                        is_narrow: width_px < NARROW_PANE_THRESHOLD_PX,
                        header_tier: DiffHeaderTier::from_width(width_px),
                    };
                    let prev = observed_layout.replace(layout);
                    if layout != prev {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |view, cx| {
                                view.set_observed_layout(layout, cx);
                            });
                        });
                    }
                }
            })
            .child(
                div()
                    .id(("diff-view", pane_key))
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(bt.bg)
                    .font_family(ui_font_sans(&bt))
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(Self::handle_key_down))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            cx.emit(DiffViewEvent::Focused(this.pane_id));
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.dragging_rail {
                                this.dragging_rail = false;
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.dragging_rail {
                                this.dragging_rail = false;
                                cx.notify();
                            }
                        }),
                    )
                    .child(header)
                    .when_some(self.review.as_ref(), |el, review| {
                        let label = if review.applying {
                            "Applying…".to_string()
                        } else if let Some(message) = &review.message {
                            message.clone()
                        } else if review.tree.is_none() && self.snapshot.as_ref().is_none_or(|s| s.error.is_none()) {
                            format!("Reading {}…", review.checkout.name)
                        } else if review.confirming {
                            format!("Apply all edits as unstaged changes to {}?", review.checkout.source.display())
                        } else {
                            format!("{} · Changes since creation", review.checkout.name)
                        };
                        el.child(div().flex().items_center().gap(px(6.0)).px(px(10.0)).py(px(6.0))
                            .border_b_1().border_color(bt.border_faint).text_size(px(12.0))
                            .child(div().flex_1().min_w_0().child(label))
                            .when(review.confirming, |row| row.child(
                                bt.button("Cancel", ButtonStyle::Ghost, None)
                                    .control_size(ControlSize::Small)
                                    .id(("checkout-cancel", pane_key))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(review) = &mut this.review {
                                            review.confirming = false;
                                            cx.notify();
                                        }
                                    }))
                            ))
                            .when(review.tree.is_some() && has_files, |row| row.child(
                                bt.button(if review.confirming { "Confirm apply" } else { "Apply…" }, ButtonStyle::Prominent, None)
                                    .control_size(ControlSize::Small)
                                    .id(("checkout-apply", pane_key))
                                    .on_click(cx.listener(|this, _, _, cx| this.apply_review(cx)))
                            )))
                    })
                    .child(
                        div()
                            .id(("diff-split-container", pane_key))
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_row()
                            .on_drag_move(cx.listener(
                                move |this, event: &DragMoveEvent<DiffRailDrag>, _, cx| {
                                    if event.drag(cx).0 != pane_key {
                                        return;
                                    }
                                    let zoom = crate::theme::app_zoom().max(0.1);
                                    let rel_x = (f32::from(event.event.position.x)
                                        - f32::from(event.bounds.origin.x))
                                        / zoom;
                                    let max_w = ((f32::from(event.bounds.size.width) / zoom) * 0.55)
                                        .clamp(MIN_RAIL_WIDTH_PX, MAX_RAIL_WIDTH_PX);
                                    this.rail_width = rel_x.clamp(MIN_RAIL_WIDTH_PX, max_w);
                                    this.dragging_rail = true;
                                    cx.notify();
                                },
                            ))
                            .when(show_rail && has_files, |el| {
                                let rail_rows_container = div()
                                    .id(("diff-files-rail-list", pane_key))
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .p(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .when(file_rows.is_empty(), |list| {
                                        list.child(bt.empty_state(
                                            glyph::Search,
                                            "No matching files",
                                            "Clear the filter to see all changed files.",
                                        ))
                                    })
                                    .children(file_rows);

                                el.child(
                                    div()
                                        .w(px(rail_width_px))
                                        .h_full()
                                        .flex_shrink_0()
                                        .bg(bt.surface)
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .w_full()
                                                .px(px(6.0))
                                                .pt(px(6.0))
                                                .pb(px(5.0))
                                                .border_b_1()
                                                .border_color(bt.border_faint)
                                                .flex()
                                                .flex_col()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .px(px(7.0))
                                                        .py(px(4.0))
                                                        .rounded(px(BezelTheme::control_radius()))
                                                        .bg(bt.input_bg)
                                                        .border_1()
                                                        .border_color(bt.border)
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(
                                                            bicons::icon(glyph::Search)
                                                                .size(px(12.0))
                                                                .text_color(bt.text_faint),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .child(
                                                                    self.file_filter_input.clone(),
                                                                ),
                                                        )
                                                        .when(filter_query.is_empty(), |box_el| {
                                                            box_el.child(popover::kbd_hint(&bt, "/"))
                                                        }),
                                                )
                                                .when(!filter_query.is_empty(), |box_el| {
                                                    box_el.child(
                                                        bt.tag(filter_query.clone())
                                                            .id((
                                                                "diff-clear-filter-tag",
                                                                pane_key,
                                                            ))
                                                            .cursor_pointer()
                                                            .hover(move |s| s.bg(hover_bg))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.file_filter_input.update(
                                                                        cx,
                                                                        |i, cx| i.clear(cx),
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            scroll::Viewport::new(
                                                SharedString::from(format!(
                                                    "diff-files-vp-{pane_key}"
                                                )),
                                                rail_rows_container,
                                                Axis::Vertical,
                                            )
                                            .fill()
                                            .track_scroll(&self.files_scroll),
                                        ),
                                )
                                .child(
                                    bt.split_handle(
                                        Axis::Horizontal,
                                        SplitStyle::Line {
                                            dragging: self.dragging_rail,
                                        },
                                    )
                                    .id(("diff-rail-resize", pane_key))
                                    .on_drag(DiffRailDrag(pane_key), |_, _, _, cx| {
                                        cx.new(|_| Empty)
                                    }),
                                )
                            })
                            .child(diff_body),
                    )
                    .when_some(toast_overlay, |el, toast| el.child(toast)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_line(
        kind: DiffLineKind,
        old_line: Option<u32>,
        new_line: Option<u32>,
        text: &str,
    ) -> DiffLine {
        DiffLine {
            kind,
            old_line,
            new_line,
            text: text.to_string(),
        }
    }

    fn mk_pr(
        number: u64,
        title: &str,
        author: &str,
        head_ref: &str,
        base_ref: &str,
        is_draft: bool,
    ) -> GithubPrSummary {
        GithubPrSummary {
            number,
            title: title.to_string(),
            author: author.to_string(),
            state: "OPEN".to_string(),
            is_draft,
            head_ref: head_ref.to_string(),
            base_ref: base_ref.to_string(),
            additions: 10,
            deletions: 4,
            changed_files: 2,
            url: format!("https://github.com/acme/repo/pull/{number}"),
            updated_at: "2026-12-08T01:00:00Z".to_string(),
        }
    }

    fn mk_comment(
        id: u64,
        path: &str,
        line: Option<u32>,
        side: &str,
        body: &str,
    ) -> GithubPrComment {
        GithubPrComment {
            id,
            author: "reviewer".to_string(),
            body: body.to_string(),
            path: path.to_string(),
            line,
            side: side.to_string(),
            created_at: "2026-12-08T02:15:00Z".to_string(),
        }
    }

    #[test]
    fn step_file_index_wraps_cleanly_for_prev_and_next_brackets() {
        let indices = vec![0, 2, 5];

        // Forward wrapping with `]`
        assert_eq!(step_file_index_wrapped(&indices, 0, 1), Some(2));
        assert_eq!(step_file_index_wrapped(&indices, 2, 1), Some(5));
        assert_eq!(step_file_index_wrapped(&indices, 5, 1), Some(0));

        // Backward wrapping with `[`
        assert_eq!(step_file_index_wrapped(&indices, 0, -1), Some(5));
        assert_eq!(step_file_index_wrapped(&indices, 5, -1), Some(2));
        assert_eq!(step_file_index_wrapped(&indices, 2, -1), Some(0));

        // Single-file list stays stable; empty list returns None.
        assert_eq!(step_file_index_wrapped(&[7], 7, 1), Some(7));
        assert_eq!(step_file_index_wrapped(&[7], 7, -1), Some(7));
        assert_eq!(step_file_index_wrapped(&[], 0, 1), None);
    }

    #[test]
    fn group_pr_comments_matches_paths_sides_and_file_level_fallbacks() {
        let file = DiffFile {
            path: "crates/term_app/src/diff_view.rs".to_string(),
            status: DiffFileStatus::Modified,
            additions: 2,
            deletions: 1,
            lines: vec![
                mk_line(DiffLineKind::HunkHeader, None, None, "@@ -10,3 +10,4 @@"),
                mk_line(DiffLineKind::Context, Some(10), Some(10), "fn render() {"),
                mk_line(DiffLineKind::Removed, Some(11), None, "    let x = 1;"),
                mk_line(DiffLineKind::Added, None, Some(11), "    let x = 2;"),
                mk_line(DiffLineKind::Added, None, Some(12), "    let y = 3;"),
            ],
        };

        let comments = vec![
            mk_comment(1, "crates/term_app/src/diff_view.rs", Some(11), "LEFT", "Why remove 1?"),
            mk_comment(2, "./crates/term_app/src/diff_view.rs", Some(11), "RIGHT", "Prefer const."),
            mk_comment(3, "crates/term_app/src/diff_view.rs", Some(12), "RIGHT", "Nice addition."),
            mk_comment(4, "crates/term_app/src/diff_view.rs", Some(99), "RIGHT", "Outdated hunk."),
            mk_comment(5, "crates/term_app/src/diff_view.rs", None, "RIGHT", "File-level note."),
            mk_comment(6, "crates/term_core/src/lib.rs", Some(11), "RIGHT", "Other file."),
        ];

        let grouped = group_pr_comments_for_file(&file, &comments);
        assert_eq!(grouped.by_line_idx.get(&2).map(|v| v.len()), Some(1));
        assert_eq!(grouped.by_line_idx[&2][0].id, 1);

        assert_eq!(grouped.by_line_idx.get(&3).map(|v| v.len()), Some(1));
        assert_eq!(grouped.by_line_idx[&3][0].id, 2);

        assert_eq!(grouped.by_line_idx.get(&4).map(|v| v.len()), Some(1));
        assert_eq!(grouped.by_line_idx[&4][0].id, 3);

        // Unmatched line 99 + line-less comment land in file_level; other file is excluded.
        assert_eq!(grouped.file_level.len(), 2);
        assert_eq!(grouped.file_level[0].id, 4);
        assert_eq!(grouped.file_level[1].id, 5);
        assert_eq!(count_pr_comments_for_path(&file.path, &comments), 5);
    }

    #[test]
    fn filter_github_prs_fuzzy_matches_number_title_author_and_branch() {
        let prs = vec![
            mk_pr(142, "Add LGTM split diff & minimap", "justin", "feat/lgtm-diff", "main", false),
            mk_pr(143, "Upgrade Glim media viewer", "alice", "feat/glim-media", "main", true),
            mk_pr(205, "Fix PTY resize race", "bob", "fix/pty-resize", "release", false),
        ];

        // Empty query preserves original order.
        assert_eq!(filter_github_prs(&prs, ""), vec![0, 1, 2]);

        // Exact PR number (with or without `#`) ranks first.
        assert_eq!(filter_github_prs(&prs, "#143")[0], 1);
        assert_eq!(filter_github_prs(&prs, "205"), vec![2]);

        // Fuzzy title match.
        assert_eq!(filter_github_prs(&prs, "lgtm"), vec![0]);

        // Author match.
        assert_eq!(filter_github_prs(&prs, "alice"), vec![1]);

        // Branch match.
        assert_eq!(filter_github_prs(&prs, "pty-res"), vec![2]);

        // Non-matching query returns empty.
        assert!(filter_github_prs(&prs, "zzzz_no_match").is_empty());
    }

    #[test]
    fn jump_hunk_indices_account_for_pr_comments_and_inline_composer() {
        let lines = vec![
            mk_line(DiffLineKind::HunkHeader, None, None, "@@ -1,2 +1,2 @@"),
            mk_line(DiffLineKind::Context, Some(1), Some(1), "fn a() {"),
            mk_line(DiffLineKind::Removed, Some(2), None, "    old_a();"),
            mk_line(DiffLineKind::Added, None, Some(2), "    new_a();"),
            mk_line(DiffLineKind::HunkHeader, None, None, "@@ -10,2 +10,2 @@"),
            mk_line(DiffLineKind::Context, Some(10), Some(10), "fn b() {"),
            mk_line(DiffLineKind::Added, None, Some(11), "    new_b();"),
        ];
        let empty_comments = HashMap::new();

        // Unified mode: without composer, hunks sit at child indices 0 and 4.
        assert_eq!(
            hunk_scroll_child_indices_unified(&lines, None, &empty_comments, 0),
            vec![0, 4]
        );
        // Opening inline composer on line 2 shifts second hunk to index 5.
        assert_eq!(
            hunk_scroll_child_indices_unified(&lines, Some(2), &empty_comments, 0),
            vec![0, 5]
        );

        // Split mode: chunks are [Hunk0(0), PairBlock(1), Hunk1(2), PairBlock(3)].
        let split_rows = pair_split_diff_rows(&lines);
        assert_eq!(
            hunk_scroll_child_indices_split(&split_rows, None, &empty_comments, 0),
            vec![0, 2]
        );
        // Composer on line 1 (first context row in Hunk0) splits the pair block.
        assert_eq!(
            hunk_scroll_child_indices_split(&split_rows, Some((1, "RIGHT")), &empty_comments, 0),
            vec![0, 4]
        );
        // Existing PR comment on line 3 inserts a PrComments chunk before Hunk1.
        let c1 = mk_comment(10, "a.rs", Some(2), "RIGHT", "Check this");
        let mut by_line = HashMap::new();
        by_line.insert(3usize, vec![&c1]);
        assert_eq!(
            hunk_scroll_child_indices_split(&split_rows, None, &by_line, 0),
            vec![0, 3]
        );
    }

    #[test]
    fn cached_file_render_data_precomputes_word_diffs_syntax_split_and_minimap() {
        let file = DiffFile {
            path: "src/example.rs".to_string(),
            status: DiffFileStatus::Modified,
            additions: 1,
            deletions: 1,
            lines: vec![
                mk_line(DiffLineKind::HunkHeader, None, None, "@@ -1,1 +1,1 @@"),
                mk_line(DiffLineKind::Removed, Some(1), None, "let timeout = 500; // old"),
                mk_line(DiffLineKind::Added, None, Some(1), "let timeout = 1200; // new"),
            ],
        };
        let cached = CachedFileRenderData::from_diff_file(&file);
        assert_eq!(cached.syntax_spans.len(), 3);
        assert!(cached.syntax_spans[0].is_empty());
        assert!(!cached.syntax_spans[1].is_empty());
        assert!(!cached.syntax_spans[2].is_empty());

        // Word-level diff highlights both changed words ("500" + "old", "1200" + "new") separately.
        let rem_ranges = cached.unified_word_diffs.get(&1).expect("removed word ranges");
        let add_ranges = cached.unified_word_diffs.get(&2).expect("added word ranges");
        assert_eq!(
            rem_ranges
                .iter()
                .map(|r| &file.lines[1].text[r.clone()])
                .collect::<Vec<_>>(),
            vec!["500", "old"]
        );
        assert_eq!(
            add_ranges
                .iter()
                .map(|r| &file.lines[2].text[r.clone()])
                .collect::<Vec<_>>(),
            vec!["1200", "new"]
        );

        assert_eq!(cached.split_rows.len(), 2);
        assert!(!cached.minimap_bands.is_empty());
    }

    #[test]
    fn diff_header_tier_breakpoints_hide_meta_and_compact_controls() {
        let compact = DiffHeaderTier::from_width(520.0);
        assert_eq!(compact, DiffHeaderTier::Compact);
        assert!(!compact.show_meta());
        assert!(compact.compact_controls());

        let medium = DiffHeaderTier::from_width(760.0);
        assert_eq!(medium, DiffHeaderTier::Medium);
        assert!(!medium.show_meta());
        assert!(!medium.compact_controls());

        let full = DiffHeaderTier::from_width(1040.0);
        assert_eq!(full, DiffHeaderTier::Full);
        assert!(full.show_meta());
        assert!(!full.compact_controls());
    }

    #[test]
    fn format_compact_timestamp_handles_valid_and_multibyte_utf8_safely() {
        assert_eq!(
            format_compact_timestamp("2026-12-08T02:15:00Z"),
            "2026-12-08 02:15"
        );
        assert_eq!(
            format_compact_timestamp("  2026-12-08T19:45:30+00:00  "),
            "2026-12-08 19:45"
        );
        // Byte index 16 splits the 2-byte UTF-8 sequence for 'é'; must never panic.
        assert_eq!(
            format_compact_timestamp("2026-12-08T12:3é"),
            "2026-12-08T12:3é"
        );
        // Non-ASCII inside the sliced range returns trimmed input intact.
        assert_eq!(
            format_compact_timestamp("2026-12-08T12éx00Z"),
            "2026-12-08T12éx00Z"
        );
        assert_eq!(format_compact_timestamp("short"), "short");
    }

    #[test]
    fn safe_relative_diff_path_rejects_traversal_and_absolute_paths() {
        let root = Path::new("/workspace/repo");

        assert_eq!(
            safe_relative_diff_path(root, "crates/term_app/src/diff_view.rs"),
            Some(root.join("crates/term_app/src/diff_view.rs"))
        );
        assert_eq!(
            safe_relative_diff_path(root, "./src/lib.rs"),
            Some(root.join("./src/lib.rs"))
        );

        assert_eq!(safe_relative_diff_path(root, "/etc/passwd"), None);
        assert_eq!(safe_relative_diff_path(root, "../secret.rs"), None);
        assert_eq!(safe_relative_diff_path(root, "src/../../secret.rs"), None);
        assert_eq!(safe_relative_diff_path(root, ""), None);
        assert_eq!(safe_relative_diff_path(root, "."), None);
        assert_eq!(safe_relative_diff_path(root, "src/bad\0file.rs"), None);
    }
}
