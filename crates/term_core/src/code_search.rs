use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};

/// A single search match returned by project-wide search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSearchMatch {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub line_number: usize,
    pub column: usize,
    pub line_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub whole_word: bool,
    pub max_matches: usize,
}

/// Typed search report carrying matches, truncation status, and searched file count.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectSearchReport {
    pub matches: Vec<ProjectSearchMatch>,
    pub truncated: bool,
    pub files_searched: usize,
}

/// Center-sliced, UTF-8 safe line snippet split around the first matched substring.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MatchSnippet {
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// Runs fast project-wide search using `rg` when installed, falling back seamlessly to a
/// pure-Rust recursive searcher so search always works in every environment.
pub fn search_project_files(
    root: &Path,
    query: &str,
    glob_filter: Option<&str>,
    options: SearchOptions,
) -> Vec<ProjectSearchMatch> {
    search_project_files_checked(root, query, glob_filter, options)
        .map(|report| report.matches)
        .unwrap_or_default()
}

/// Checked project-wide search returning a typed [`ProjectSearchReport`] with
/// explicit truncation metadata and regex compilation errors instead of failing silently.
pub fn search_project_files_checked(
    root: &Path,
    query: &str,
    glob_filter: Option<&str>,
    options: SearchOptions,
) -> Result<ProjectSearchReport, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(ProjectSearchReport::default());
    }
    let limit = if options.max_matches == 0 {
        250
    } else {
        options.max_matches
    };

    match try_ripgrep_search(root, trimmed, glob_filter, options, limit) {
        RgAttempt::Completed(report) => Ok(report),
        RgAttempt::Error(err) => Err(err),
        RgAttempt::Unavailable => fallback_rust_search(root, trimmed, glob_filter, options, limit),
    }
}

enum RgAttempt {
    Completed(ProjectSearchReport),
    Error(String),
    Unavailable,
}

fn try_ripgrep_search(
    root: &Path,
    query: &str,
    glob_filter: Option<&str>,
    options: SearchOptions,
    limit: usize,
) -> RgAttempt {
    let per_file_cap = limit.saturating_add(1).max(64).to_string();
    let mut cmd = Command::new("rg");
    cmd.args([
        "--no-config",
        "--no-require-git",
        "--vimgrep",
        // A larger limit must extend the same prefix even in multi-file searches.
        "--sort",
        "path",
        "--no-heading",
        "--color",
        "never",
        "--max-count",
        &per_file_cap,
        "--glob",
        "!.git",
        "--glob",
        "!target",
        "--glob",
        "!node_modules",
    ]);
    if !options.case_sensitive {
        cmd.arg("--ignore-case");
    }
    if !options.use_regex {
        cmd.arg("--fixed-strings");
    }
    if options.whole_word {
        cmd.arg("--word-regexp");
    }
    if let Some(glob_raw) = glob_filter.map(str::trim).filter(|g| !g.is_empty()) {
        for pattern in glob_raw.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            cmd.arg("--glob").arg(pattern);
        }
    }
    cmd.arg("--").arg(query).arg(".");
    cmd.current_dir(root);

    // --max-count applies per file. Stop at the global limit rather than buffering
    // the entire project's output on every keystroke or page expansion.
    let Ok(mut child) = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else {
        return RgAttempt::Unavailable;
    };
    let stdout = BufReader::new(child.stdout.take().expect("piped rg stdout"));
    let mut stderr = child.stderr.take().expect("piped rg stderr");
    let diagnostics = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.by_ref().take(8192).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        bytes
    });

    let mut results = Vec::new();
    let mut matched_files = HashSet::new();
    let mut truncated = false;

    for bytes in stdout.split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&bytes);
        // Format: path:line:col:text
        let mut parts = line.splitn(4, ':');
        let Some(raw_path) = parts.next() else {
            continue;
        };
        let Some(line_s) = parts.next() else {
            continue;
        };
        let Some(col_s) = parts.next() else {
            continue;
        };
        let text = parts.next().unwrap_or("");
        if results.len() >= limit {
            truncated = true;
            break;
        }
        let rel_path = raw_path
            .strip_prefix("./")
            .unwrap_or(raw_path)
            .to_string();
        let line_number = line_s.parse::<usize>().unwrap_or(1);
        let column = col_s.parse::<usize>().unwrap_or(1);
        matched_files.insert(rel_path.clone());
        let line_text = bound_line_around_byte(text.trim_end(), column.saturating_sub(1), 4096);
        results.push(ProjectSearchMatch {
            abs_path: root.join(&rel_path),
            rel_path,
            line_number,
            column,
            line_text,
        });
    }

    if truncated {
        let _ = child.kill();
    }
    let status = child.wait();
    let diagnostics = diagnostics.join().unwrap_or_default();
    if !truncated && status.is_ok_and(|s| s.code() == Some(2)) {
        let stderr = String::from_utf8_lossy(&diagnostics);
        let is_pattern_error = stderr.contains("regex parse error")
            || stderr.contains("unrecognized escape")
            || stderr.contains("glob");
        if results.is_empty() || is_pattern_error {
            return RgAttempt::Error(simplify_rg_error(&stderr));
        }
    }

    RgAttempt::Completed(ProjectSearchReport {
        matches: results,
        truncated,
        files_searched: matched_files.len(),
    })
}

fn simplify_rg_error(stderr: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        return "Invalid search pattern".to_string();
    }
    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if let Some(error_line) = lines.iter().find(|l| l.starts_with("error:")) {
        return format!("Invalid regex: {}", error_line.trim_start_matches("error:").trim());
    }
    lines.into_iter().take(2).collect::<Vec<_>>().join(" — ")
}

fn fallback_rust_search(
    root: &Path,
    query: &str,
    glob_filter: Option<&str>,
    options: SearchOptions,
    limit: usize,
) -> Result<ProjectSearchReport, String> {
    let compiled_regex = if options.use_regex {
        Some(MiniRegex::compile(query, options.case_sensitive)?)
    } else {
        None
    };

    let files = index_project_files(root, 4000);
    let glob_patterns: Vec<String> = glob_filter
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| p.to_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut matches = Vec::new();
    let mut truncated = false;
    let mut files_searched = 0usize;

    'outer: for rel in files {
        if !glob_patterns.is_empty() && !matches_any_glob(&rel, &glob_patterns) {
            continue;
        }
        let abs = root.join(&rel);
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        if meta.len() > 512 * 1024 {
            continue;
        }
        let Ok(bytes) = fs::read(&abs) else {
            continue;
        };
        if bytes.iter().take(512).any(|&b| b == 0) {
            continue;
        }
        let Ok(content) = String::from_utf8(bytes) else {
            continue;
        };
        files_searched += 1;

        for (idx, line) in content.lines().enumerate() {
            let found = if options.whole_word {
                find_whole_word_match(line, query, options.case_sensitive, compiled_regex.as_ref())
                    .map(|(start, _end)| start)
            } else if let Some(re) = &compiled_regex {
                re.find(line).map(|(start, _end)| start)
            } else {
                find_literal_match(line, query, options.case_sensitive).map(|(start, _end)| start)
            };

            if let Some(byte_col) = found {
                if matches.len() >= limit {
                    truncated = true;
                    break 'outer;
                }
                let line_text = bound_line_around_byte(line.trim_end(), byte_col, 4096);
                matches.push(ProjectSearchMatch {
                    rel_path: rel.clone(),
                    abs_path: abs.clone(),
                    line_number: idx + 1,
                    column: byte_col + 1,
                    line_text,
                });
            }
        }
    }

    Ok(ProjectSearchReport {
        matches,
        truncated,
        files_searched,
    })
}

fn matches_any_glob(rel_path: &str, patterns: &[String]) -> bool {
    let lower_path = rel_path.to_lowercase();
    let file_name = Path::new(&lower_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&lower_path);

    patterns.iter().any(|pat| {
        if pat.contains('*') || pat.contains('?') {
            wildcard_match(pat, &lower_path) || wildcard_match(pat, file_name)
        } else {
            lower_path.contains(pat.as_str())
        }
    })
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn bound_line_around_byte(line: &str, byte_offset: usize, max_bytes: usize) -> String {
    if line.len() <= max_bytes {
        return line.to_string();
    }
    let clamped = floor_char_boundary(line, byte_offset.min(line.len()));
    let half = (max_bytes / 2).max(128);
    let start = floor_char_boundary(line, clamped.saturating_sub(half));
    let end = ceil_char_boundary(line, clamped.saturating_add(half).min(line.len()));
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&line[start..end]);
    if end < line.len() {
        out.push('…');
    }
    out
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn find_literal_match(line: &str, query: &str, case_sensitive: bool) -> Option<(usize, usize)> {
    if query.is_empty() {
        return None;
    }
    if case_sensitive {
        return line.find(query).map(|start| (start, start + query.len()));
    }
    if line.is_ascii() && query.is_ascii() {
        let lower_line = line.to_ascii_lowercase();
        let lower_query = query.to_ascii_lowercase();
        return lower_line
            .find(&lower_query)
            .map(|start| (start, start + query.len()));
    }

    // Unicode-safe case-insensitive search preserving exact byte boundaries in `line`.
    let needle: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle.is_empty() {
        return None;
    }
    let char_offsets: Vec<(usize, char)> = line.char_indices().collect();
    for start_idx in 0..char_offsets.len() {
        let mut matched_needle = 0usize;
        let mut cursor = start_idx;
        let mut ok = true;
        while matched_needle < needle.len() {
            let Some(&(_, ch)) = char_offsets.get(cursor) else {
                ok = false;
                break;
            };
            let mut lower_chars = ch.to_lowercase();
            let mut all_eq = true;
            for lc in lower_chars.by_ref() {
                if needle.get(matched_needle) != Some(&lc) {
                    all_eq = false;
                    break;
                }
                matched_needle += 1;
            }
            if !all_eq {
                ok = false;
                break;
            }
            cursor += 1;
        }
        if ok && matched_needle == needle.len() {
            let start_byte = char_offsets[start_idx].0;
            let end_byte = char_offsets
                .get(cursor)
                .map(|&(b, _)| b)
                .unwrap_or(line.len());
            return Some((start_byte, end_byte));
        }
    }
    None
}

fn find_literal_match_from(
    line: &str,
    start_byte: usize,
    query: &str,
    case_sensitive: bool,
) -> Option<(usize, usize)> {
    if query.is_empty() || start_byte >= line.len() {
        return None;
    }
    let start_byte = ceil_char_boundary(line, start_byte);
    let slice = line.get(start_byte..)?;
    find_literal_match(slice, query, case_sensitive)
        .map(|(start, end)| (start_byte + start, start_byte + end))
}

fn has_word_boundaries(text: &str, start: usize, end: usize) -> bool {
    if start >= end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
    {
        return false;
    }
    let Some(matched) = text.get(start..end) else {
        return false;
    };
    let first_is_word = matched.chars().next().is_some_and(is_word_char);
    let last_is_word = matched.chars().next_back().is_some_and(is_word_char);
    let prev_is_word = text
        .get(..start)
        .and_then(|s| s.chars().next_back())
        .is_some_and(is_word_char);
    let next_is_word = text
        .get(end..)
        .and_then(|s| s.chars().next())
        .is_some_and(is_word_char);
    (!first_is_word || !prev_is_word) && (!last_is_word || !next_is_word)
}

fn find_whole_word_match(
    line: &str,
    query: &str,
    case_sensitive: bool,
    compiled_regex: Option<&MiniRegex>,
) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    while offset <= line.len() {
        let (start, end) = if let Some(re) = compiled_regex {
            re.find_from(line, offset)?
        } else {
            find_literal_match_from(line, offset, query, case_sensitive)?
        };
        if has_word_boundaries(line, start, end) {
            return Some((start, end));
        }
        let ch = line.get(start..)?.chars().next()?;
        offset = start.saturating_add(ch.len_utf8());
    }
    None
}

enum SnippetMatcher {
    None,
    Literal { query: String, case_sensitive: bool },
    Regex(MiniRegex),
}

/// Reusable snippet extractor that compiles any regex pattern once across a batch of matches.
pub struct SnippetExtractor {
    matcher: SnippetMatcher,
}

impl SnippetExtractor {
    pub fn new(query: &str, case_sensitive: bool, use_regex: bool) -> Self {
        let trimmed_query = query.trim();
        let matcher = if trimmed_query.is_empty() {
            SnippetMatcher::None
        } else if use_regex {
            match MiniRegex::compile(trimmed_query, case_sensitive) {
                Ok(re) => SnippetMatcher::Regex(re),
                Err(_) => SnippetMatcher::None,
            }
        } else {
            SnippetMatcher::Literal {
                query: trimmed_query.to_string(),
                case_sensitive,
            }
        };
        Self { matcher }
    }

    /// Finds the first match byte range `(start, end)` in `text` starting at or after
    /// `start_byte`, operating on the untrimmed full line so anchors (`^`, `$`, `\b`) keep
    /// their exact full-line context.
    pub fn find_from(&self, text: &str, start_byte: usize) -> Option<(usize, usize)> {
        if start_byte > text.len() {
            return None;
        }
        match &self.matcher {
            SnippetMatcher::None => None,
            SnippetMatcher::Regex(re) => re.find_from(text, start_byte),
            SnippetMatcher::Literal {
                query,
                case_sensitive,
            } => find_literal_match_from(text, start_byte, query, *case_sensitive),
        }
    }

    /// Finds all non-overlapping match byte ranges in `text` without trimming or altering
    /// full-line anchor context.
    pub fn find_all_in(&self, text: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        while offset <= text.len() {
            let Some((start, end)) = self.find_from(text, offset) else {
                break;
            };
            out.push((start, end));
            if end > start {
                offset = end;
            } else {
                let Some(ch) = text.get(start..).and_then(|s| s.chars().next()) else {
                    break;
                };
                offset = start.saturating_add(ch.len_utf8());
            }
        }
        out
    }

    pub fn extract(&self, line_text: &str, max_chars: usize) -> MatchSnippet {
        let budget = max_chars.max(16);
        let leading_ws = line_text.len().saturating_sub(line_text.trim_start().len());
        let trimmed = line_text.trim();
        if trimmed.is_empty() {
            return MatchSnippet::default();
        }

        let match_span = self.find_from(line_text, 0).map(|(raw_start, raw_end)| {
            let adj_start = raw_start.saturating_sub(leading_ws).min(trimmed.len());
            let adj_end = raw_end
                .saturating_sub(leading_ws)
                .min(trimmed.len())
                .max(adj_start);
            (adj_start, adj_end)
        });

        let Some((m_start, m_end)) = match_span else {
            let total_chars = trimmed.chars().count();
            let truncated_str = if total_chars > budget {
                let cut: String = trimmed.chars().take(budget.saturating_sub(1)).collect();
                format!("{cut}…")
            } else {
                trimmed.to_string()
            };
            return MatchSnippet {
                before: truncated_str,
                matched: String::new(),
                after: String::new(),
            };
        };

        let m_start = floor_char_boundary(trimmed, m_start);
        let m_end = ceil_char_boundary(trimmed, m_end).max(m_start);

        let before_full = trimmed.get(..m_start).unwrap_or("");
        let matched_full = trimmed.get(m_start..m_end).unwrap_or("");
        let after_full = trimmed.get(m_end..).unwrap_or("");

        let before_chars: Vec<char> = before_full.chars().collect();
        let matched_chars: Vec<char> = matched_full.chars().collect();
        let after_chars: Vec<char> = after_full.chars().collect();

        let total_chars = before_chars.len() + matched_chars.len() + after_chars.len();
        if total_chars <= budget {
            return MatchSnippet {
                before: before_full.to_string(),
                matched: matched_full.to_string(),
                after: after_full.to_string(),
            };
        }

        // Center-slice around the match while preserving the match itself (capped if enormous).
        let match_display: String = if matched_chars.len() > budget.saturating_sub(4) {
            let keep = budget.saturating_sub(5).max(8);
            let mut s: String = matched_chars.iter().take(keep).collect();
            s.push('…');
            s
        } else {
            matched_full.to_string()
        };

        let match_display_len = match_display.chars().count();
        let remaining = budget.saturating_sub(match_display_len);
        let desired_before = (remaining * 2) / 5;
        let desired_after = remaining.saturating_sub(desired_before);

        let take_before = before_chars.len().min(desired_before);
        let leftover_before = desired_before.saturating_sub(take_before);
        let take_after = after_chars.len().min(desired_after + leftover_before);
        let leftover_after = (desired_after + leftover_before).saturating_sub(take_after);
        let final_before = before_chars.len().min(take_before + leftover_after);

        let cut_leading = final_before < before_chars.len();
        let cut_trailing = take_after < after_chars.len();

        let before = if cut_leading {
            let keep = final_before.saturating_sub(1);
            let start_idx = before_chars.len().saturating_sub(keep);
            let tail: String = before_chars[start_idx..].iter().collect();
            format!("…{tail}")
        } else {
            before_full.to_string()
        };

        let after = if cut_trailing {
            let keep = take_after.saturating_sub(1);
            let head: String = after_chars.iter().take(keep).collect();
            format!("{head}…")
        } else {
            after_full.to_string()
        };

        MatchSnippet {
            before,
            matched: match_display,
            after,
        }
    }
}

/// Extracts a center-sliced, UTF-8 char-boundary-safe snippet around the match in `line_text`
/// so long or minified lines display context immediately surrounding the matched substring.
pub fn extract_match_snippet(
    line_text: &str,
    query: &str,
    case_sensitive: bool,
    use_regex: bool,
    max_chars: usize,
) -> MatchSnippet {
    SnippetExtractor::new(query, case_sensitive, use_regex).extract(line_text, max_chars)
}

// ---------------------------------------------------------------------------
// Zero-dependency linear-time Thompson NFA regex engine for fallback & snippet
// matching (supports `.`, `^`, `$`, `\b`, `\B`, `|`, `(...)`, `(?:...)`,
// `(?i)`, `[...]`, `[^...]`, `\d\w\s`, `*`, `+`, `?`, `{n,m}`, lazy quantifiers).
// ---------------------------------------------------------------------------

const MAX_REGEX_INSTS: usize = 4096;
const MAX_REGEX_REPEAT: usize = 512;
const MAX_REGEX_DEPTH: usize = 64;
const MAX_EMIT_STEPS: usize = 8192;

#[derive(Debug, Clone)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Digit,
    NotDigit,
    Word,
    NotWord,
    Space,
    NotSpace,
}

#[derive(Debug, Clone)]
enum Atom {
    Any,
    Literal(char),
    Class { negated: bool, items: Vec<ClassItem> },
}

impl Atom {
    fn matches(&self, ch: char, case_insensitive: bool) -> bool {
        match self {
            Atom::Any => ch != '\n',
            Atom::Literal(expected) => chars_eq(ch, *expected, case_insensitive),
            Atom::Class { negated, items } => {
                let hit = items.iter().any(|item| match item {
                    ClassItem::Char(c) => chars_eq(ch, *c, case_insensitive),
                    ClassItem::Range(lo, hi) => {
                        if case_insensitive {
                            let c_low = ch.to_ascii_lowercase();
                            let lo_low = lo.to_ascii_lowercase();
                            let hi_low = hi.to_ascii_lowercase();
                            (c_low >= lo_low && c_low <= hi_low) || (ch >= *lo && ch <= *hi)
                        } else {
                            ch >= *lo && ch <= *hi
                        }
                    }
                    ClassItem::Digit => ch.is_ascii_digit(),
                    ClassItem::NotDigit => !ch.is_ascii_digit(),
                    ClassItem::Word => is_word_char(ch),
                    ClassItem::NotWord => !is_word_char(ch),
                    ClassItem::Space => ch.is_whitespace(),
                    ClassItem::NotSpace => !ch.is_whitespace(),
                });
                if *negated { !hit } else { hit }
            }
        }
    }
}

fn chars_eq(a: char, b: char, case_insensitive: bool) -> bool {
    if !case_insensitive {
        return a == b;
    }
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a.to_lowercase().eq(b.to_lowercase())
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[derive(Debug, Clone, Copy)]
enum AssertKind {
    Start,
    End,
    WordBoundary,
    NotWordBoundary,
}

#[derive(Debug, Clone)]
enum RegexAst {
    Empty,
    Atom { atom: Atom, case_insensitive: bool },
    Assert(AssertKind),
    Concat(Vec<RegexAst>),
    Alt(Vec<RegexAst>),
    Repeat {
        inner: Box<RegexAst>,
        min: usize,
        max: Option<usize>,
        greedy: bool,
    },
}

struct RegexParser {
    chars: Vec<char>,
    pos: usize,
    case_insensitive: bool,
    depth: usize,
}

impl RegexParser {
    fn new(pattern: &str, case_sensitive: bool) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            case_insensitive: !case_sensitive,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        Some(ch)
    }

    fn parse(mut self) -> Result<RegexAst, String> {
        let ast = self.parse_alt()?;
        if let Some(ch) = self.peek() {
            if ch == ')' {
                return Err("Invalid regex: unmatched closing ')'".to_string());
            }
            return Err(format!("Invalid regex: unexpected character '{ch}'"));
        }
        Ok(ast)
    }

    fn parse_alt(&mut self) -> Result<RegexAst, String> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(RegexAst::Empty))
        } else {
            Ok(RegexAst::Alt(branches))
        }
    }

    fn parse_concat(&mut self) -> Result<RegexAst, String> {
        let mut items = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == ')' || ch == '|' {
                break;
            }
            let item = self.parse_quantified()?;
            if !matches!(item, RegexAst::Empty) {
                items.push(item);
            }
        }
        match items.len() {
            0 => Ok(RegexAst::Empty),
            1 => Ok(items.pop().unwrap_or(RegexAst::Empty)),
            _ => Ok(RegexAst::Concat(items)),
        }
    }

    fn parse_quantified(&mut self) -> Result<RegexAst, String> {
        let atom = self.parse_primary()?;
        let Some(ch) = self.peek() else {
            return Ok(atom);
        };
        let (min, max) = match ch {
            '*' => {
                self.pos += 1;
                (0, None)
            }
            '+' => {
                self.pos += 1;
                (1, None)
            }
            '?' => {
                self.pos += 1;
                (0, Some(1))
            }
            '{' => self.parse_brace_quantifier()?,
            _ => return Ok(atom),
        };
        if matches!(atom, RegexAst::Empty | RegexAst::Assert(_)) {
            return Err("Invalid regex: quantifier has nothing to repeat".to_string());
        }
        let greedy = if self.peek() == Some('?') {
            self.pos += 1;
            false
        } else {
            true
        };
        if matches!(self.peek(), Some('*' | '+' | '?')) {
            return Err("Invalid regex: nested quantifier without group".to_string());
        }
        Ok(RegexAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    fn parse_brace_quantifier(&mut self) -> Result<(usize, Option<usize>), String> {
        // Current char is '{'
        self.pos += 1;
        let min = self.parse_uint().ok_or_else(|| {
            "Invalid regex: expected number inside '{...}' quantifier".to_string()
        })?;
        let max = if self.peek() == Some(',') {
            self.pos += 1;
            if self.peek() == Some('}') {
                None
            } else {
                let hi = self.parse_uint().ok_or_else(|| {
                    "Invalid regex: invalid upper bound inside '{...}' quantifier".to_string()
                })?;
                if hi < min {
                    return Err(format!(
                        "Invalid regex: repetition range '{{{min},{hi}}}' has min > max"
                    ));
                }
                Some(hi)
            }
        } else {
            Some(min)
        };
        if self.next_char() != Some('}') {
            return Err("Invalid regex: unclosed '{' quantifier".to_string());
        }
        if min > MAX_REGEX_REPEAT || max.is_some_and(|m| m > MAX_REGEX_REPEAT) {
            return Err(format!(
                "Invalid regex: repetition count exceeds maximum ({MAX_REGEX_REPEAT})"
            ));
        }
        Ok((min, max))
    }

    fn parse_uint(&mut self) -> Option<usize> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        let digits: String = self.chars[start..self.pos].iter().collect();
        digits.parse::<usize>().ok()
    }

    fn parse_primary(&mut self) -> Result<RegexAst, String> {
        let Some(ch) = self.next_char() else {
            return Ok(RegexAst::Empty);
        };
        match ch {
            '*' | '+' | '?' | '{' => Err(format!(
                "Invalid regex: quantifier '{ch}' has nothing to repeat"
            )),
            '.' => Ok(RegexAst::Atom {
                atom: Atom::Any,
                case_insensitive: self.case_insensitive,
            }),
            '^' => Ok(RegexAst::Assert(AssertKind::Start)),
            '$' => Ok(RegexAst::Assert(AssertKind::End)),
            '(' => self.parse_group(),
            '[' => self.parse_char_class(),
            '\\' => self.parse_escape(),
            other => Ok(RegexAst::Atom {
                atom: Atom::Literal(other),
                case_insensitive: self.case_insensitive,
            }),
        }
    }

    fn parse_group(&mut self) -> Result<RegexAst, String> {
        if self.depth >= MAX_REGEX_DEPTH {
            return Err("Regex nesting depth limit exceeded".to_string());
        }
        self.depth += 1;
        let result = self.parse_group_inner();
        self.depth -= 1;
        result
    }

    fn parse_group_inner(&mut self) -> Result<RegexAst, String> {
        let saved_ci = self.case_insensitive;
        if self.peek() == Some('?') {
            self.pos += 1;
            match self.peek() {
                Some(':') => {
                    self.pos += 1;
                }
                Some('i') | Some('-') => {
                    let mut setting = true;
                    while let Some(flag) = self.peek() {
                        match flag {
                            '-' => {
                                setting = false;
                                self.pos += 1;
                            }
                            'i' => {
                                self.case_insensitive = setting;
                                self.pos += 1;
                            }
                            ':' => {
                                self.pos += 1;
                                let inner = self.parse_alt()?;
                                if self.next_char() != Some(')') {
                                    return Err("Invalid regex: unclosed group '('".to_string());
                                }
                                self.case_insensitive = saved_ci;
                                return Ok(inner);
                            }
                            ')' => {
                                self.pos += 1;
                                // Inline flag like `(?i)` applies to subsequent expressions in scope.
                                return Ok(RegexAst::Empty);
                            }
                            other => {
                                return Err(format!(
                                    "Invalid regex: unsupported group flag '(?{other}'"
                                ));
                            }
                        }
                    }
                    return Err("Invalid regex: unclosed flag group '(?'".to_string());
                }
                Some(other) => {
                    return Err(format!("Invalid regex: unsupported group syntax '(?{other}'"));
                }
                None => return Err("Invalid regex: unclosed group '(?'".to_string()),
            }
        }
        let inner = self.parse_alt()?;
        if self.next_char() != Some(')') {
            return Err("Invalid regex: unclosed group '('".to_string());
        }
        self.case_insensitive = saved_ci;
        Ok(inner)
    }

    fn parse_escape(&mut self) -> Result<RegexAst, String> {
        let Some(ch) = self.next_char() else {
            return Err("Invalid regex: trailing escape '\\'".to_string());
        };
        let ci = self.case_insensitive;
        let single_class = |item: ClassItem| RegexAst::Atom {
            atom: Atom::Class {
                negated: false,
                items: vec![item],
            },
            case_insensitive: ci,
        };
        Ok(match ch {
            'd' => single_class(ClassItem::Digit),
            'D' => single_class(ClassItem::NotDigit),
            'w' => single_class(ClassItem::Word),
            'W' => single_class(ClassItem::NotWord),
            's' => single_class(ClassItem::Space),
            'S' => single_class(ClassItem::NotSpace),
            'b' => RegexAst::Assert(AssertKind::WordBoundary),
            'B' => RegexAst::Assert(AssertKind::NotWordBoundary),
            't' => RegexAst::Atom {
                atom: Atom::Literal('\t'),
                case_insensitive: ci,
            },
            'n' => RegexAst::Atom {
                atom: Atom::Literal('\n'),
                case_insensitive: ci,
            },
            'r' => RegexAst::Atom {
                atom: Atom::Literal('\r'),
                case_insensitive: ci,
            },
            other => RegexAst::Atom {
                atom: Atom::Literal(other),
                case_insensitive: ci,
            },
        })
    }

    fn parse_char_class(&mut self) -> Result<RegexAst, String> {
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        let mut closed = false;

        while let Some(ch) = self.next_char() {
            if ch == ']' && !items.is_empty() {
                closed = true;
                break;
            }
            if ch == ']' && items.is_empty() {
                return Err("Invalid regex: empty character class '[]'".to_string());
            }
            let item = if ch == '\\' {
                self.parse_class_escape()?
            } else {
                ClassItem::Char(ch)
            };

            // Check for character range like `a-z`
            if let ClassItem::Char(start_c) = item
                && self.peek() == Some('-')
                && self.chars.get(self.pos + 1).copied().is_some_and(|c| c != ']')
            {
                self.pos += 1; // consume '-'
                let Some(end_raw) = self.next_char() else {
                    return Err("Invalid regex: unclosed character class '['".to_string());
                };
                let end_item = if end_raw == '\\' {
                    self.parse_class_escape()?
                } else {
                    ClassItem::Char(end_raw)
                };
                if let ClassItem::Char(end_c) = end_item {
                    if end_c < start_c {
                        return Err(format!(
                            "Invalid regex: reversed character range '{start_c}-{end_c}'"
                        ));
                    }
                    items.push(ClassItem::Range(start_c, end_c));
                } else {
                    return Err("Invalid regex: invalid character class range".to_string());
                }
            } else {
                items.push(item);
            }
        }

        if !closed {
            return Err("Invalid regex: unclosed character class '['".to_string());
        }
        Ok(RegexAst::Atom {
            atom: Atom::Class { negated, items },
            case_insensitive: self.case_insensitive,
        })
    }

    fn parse_class_escape(&mut self) -> Result<ClassItem, String> {
        let Some(ch) = self.next_char() else {
            return Err("Invalid regex: trailing escape '\\' in character class".to_string());
        };
        Ok(match ch {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NotDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NotWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NotSpace,
            't' => ClassItem::Char('\t'),
            'n' => ClassItem::Char('\n'),
            'r' => ClassItem::Char('\r'),
            other => ClassItem::Char(other),
        })
    }
}

#[derive(Debug, Clone)]
enum Inst {
    Match,
    Atom {
        atom: Atom,
        case_insensitive: bool,
        next: usize,
    },
    Assert {
        kind: AssertKind,
        next: usize,
    },
    Jmp(usize),
    Split(usize, usize),
}

struct MiniRegex {
    insts: Vec<Inst>,
}

impl MiniRegex {
    fn compile(pattern: &str, case_sensitive: bool) -> Result<Self, String> {
        let ast = RegexParser::new(pattern, case_sensitive).parse()?;
        let mut insts = Vec::new();
        let mut steps = 0usize;
        Self::emit(&ast, &mut insts, &mut steps)?;
        insts.push(Inst::Match);
        if insts.len() > MAX_REGEX_INSTS {
            return Err("Invalid regex: pattern is too complex".to_string());
        }
        Ok(Self { insts })
    }

    fn emit(ast: &RegexAst, out: &mut Vec<Inst>, steps: &mut usize) -> Result<(), String> {
        *steps = steps.saturating_add(1);
        if *steps > MAX_EMIT_STEPS || out.len() > MAX_REGEX_INSTS {
            return Err("Invalid regex: pattern is too complex".to_string());
        }
        match ast {
            RegexAst::Empty => {}
            RegexAst::Atom {
                atom,
                case_insensitive,
            } => {
                let next = out.len() + 1;
                out.push(Inst::Atom {
                    atom: atom.clone(),
                    case_insensitive: *case_insensitive,
                    next,
                });
            }
            RegexAst::Assert(kind) => {
                let next = out.len() + 1;
                out.push(Inst::Assert { kind: *kind, next });
            }
            RegexAst::Concat(items) => {
                for item in items {
                    Self::emit(item, out, steps)?;
                }
            }
            RegexAst::Alt(branches) => {
                if branches.is_empty() {
                    return Ok(());
                }
                let mut end_jmps = Vec::new();
                for (i, branch) in branches.iter().enumerate() {
                    if i + 1 < branches.len() {
                        let split_idx = out.len();
                        out.push(Inst::Split(split_idx + 1, 0));
                        Self::emit(branch, out, steps)?;
                        let jmp_idx = out.len();
                        out.push(Inst::Jmp(0));
                        end_jmps.push(jmp_idx);
                        let next_branch = out.len();
                        if let Some(Inst::Split(_, second)) = out.get_mut(split_idx) {
                            *second = next_branch;
                        }
                    } else {
                        Self::emit(branch, out, steps)?;
                    }
                }
                let end = out.len();
                for jmp_idx in end_jmps {
                    if let Some(Inst::Jmp(target)) = out.get_mut(jmp_idx) {
                        *target = end;
                    }
                }
            }
            RegexAst::Repeat {
                inner,
                min,
                max,
                greedy,
            } => {
                for _ in 0..*min {
                    Self::emit(inner, out, steps)?;
                }
                match max {
                    Some(max_n) => {
                        let optional = max_n.saturating_sub(*min);
                        for _ in 0..optional {
                            let split_idx = out.len();
                            out.push(Inst::Split(0, 0));
                            let body_start = out.len();
                            Self::emit(inner, out, steps)?;
                            let after = out.len();
                            if let Some(Inst::Split(a, b)) = out.get_mut(split_idx) {
                                if *greedy {
                                    *a = body_start;
                                    *b = after;
                                } else {
                                    *a = after;
                                    *b = body_start;
                                }
                            }
                        }
                    }
                    None => {
                        let split_idx = out.len();
                        out.push(Inst::Split(0, 0));
                        let body_start = out.len();
                        Self::emit(inner, out, steps)?;
                        out.push(Inst::Jmp(split_idx));
                        let after = out.len();
                        if let Some(Inst::Split(a, b)) = out.get_mut(split_idx) {
                            if *greedy {
                                *a = body_start;
                                *b = after;
                            } else {
                                *a = after;
                                *b = body_start;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Single-pass O(N * M) PikeVM leftmost-first matcher tracking `(pc, start_pos)` threads
    /// in strict priority order so active states are deduplicated per step without outer restarts.
    fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.find_from(text, 0)
    }

    /// Finds the leftmost-first match whose start byte is `>= start_byte` while evaluating
    /// anchors (`^`, `$`, `\b`, `\B`) against the full, unsliced `text`.
    fn find_from(&self, text: &str, start_byte: usize) -> Option<(usize, usize)> {
        if start_byte > text.len() {
            return None;
        }
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let n = chars.len();
        let min_start_pos = chars.partition_point(|&(b, _)| b < start_byte);
        let inst_count = self.insts.len();
        let mut seen_gen = vec![0u32; inst_count];
        let mut cur_gen = 1u32;
        let mut current: Vec<(usize, usize)> = Vec::new();
        let mut next_states: Vec<(usize, usize)> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut best_match: Option<(usize, usize)> = None;

        for pos in min_start_pos..=n {
            // Only spawn a new match attempt at `pos` while no earlier-starting match exists.
            if best_match.is_none() {
                self.add_state(
                    0,
                    pos,
                    pos,
                    &chars,
                    &mut current,
                    &mut seen_gen,
                    cur_gen,
                    &mut stack,
                );
            }
            if current.is_empty() {
                if best_match.is_some() {
                    break;
                }
                continue;
            }

            next_states.clear();
            let mut next_gen = cur_gen.wrapping_add(1);
            if next_gen == 0 {
                seen_gen.fill(0);
                next_gen = 1;
            }

            let ch_opt = chars.get(pos).map(|&(_, c)| c);
            for &(pc, start_pos) in &current {
                match self.insts.get(pc) {
                    Some(Inst::Match) => {
                        best_match = Some((start_pos, pos));
                        // Leftmost-first priority: discard all lower-priority threads at this step.
                        break;
                    }
                    Some(Inst::Atom {
                        atom,
                        case_insensitive,
                        next,
                    }) => {
                        if let Some(ch) = ch_opt
                            && atom.matches(ch, *case_insensitive)
                        {
                            self.add_state(
                                *next,
                                start_pos,
                                pos + 1,
                                &chars,
                                &mut next_states,
                                &mut seen_gen,
                                next_gen,
                                &mut stack,
                            );
                        }
                    }
                    _ => {}
                }
            }

            if pos == n || (best_match.is_some() && next_states.is_empty()) {
                break;
            }
            std::mem::swap(&mut current, &mut next_states);
            cur_gen = next_gen;
        }

        best_match.map(|(start_pos, end_pos)| {
            let start_byte = chars.get(start_pos).map(|&(b, _)| b).unwrap_or(text.len());
            let end_byte = chars.get(end_pos).map(|&(b, _)| b).unwrap_or(text.len());
            (start_byte, end_byte)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn add_state(
        &self,
        pc: usize,
        start_pos: usize,
        char_pos: usize,
        chars: &[(usize, char)],
        list: &mut Vec<(usize, usize)>,
        seen_gen: &mut [u32],
        gen_id: u32,
        stack: &mut Vec<usize>,
    ) {
        stack.clear();
        stack.push(pc);
        while let Some(state) = stack.pop() {
            let Some(slot) = seen_gen.get_mut(state) else {
                continue;
            };
            if *slot == gen_id {
                continue;
            }
            *slot = gen_id;
            match self.insts.get(state) {
                Some(Inst::Jmp(target)) => stack.push(*target),
                Some(Inst::Split(a, b)) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Some(Inst::Assert { kind, next }) => {
                    if Self::eval_assert(*kind, char_pos, chars) {
                        stack.push(*next);
                    }
                }
                Some(Inst::Atom { .. } | Inst::Match) => list.push((state, start_pos)),
                None => {}
            }
        }
    }

    fn eval_assert(kind: AssertKind, char_pos: usize, chars: &[(usize, char)]) -> bool {
        match kind {
            AssertKind::Start => char_pos == 0,
            AssertKind::End => char_pos == chars.len(),
            AssertKind::WordBoundary | AssertKind::NotWordBoundary => {
                let left_word = char_pos
                    .checked_sub(1)
                    .and_then(|i| chars.get(i))
                    .is_some_and(|&(_, c)| is_word_char(c));
                let right_word = chars
                    .get(char_pos)
                    .is_some_and(|&(_, c)| is_word_char(c));
                let is_boundary = left_word != right_word;
                if matches!(kind, AssertKind::WordBoundary) {
                    is_boundary
                } else {
                    !is_boundary
                }
            }
        }
    }
}

/// Index workspace paths for Quick Open and `@file` completions. Prefer rg's
/// project ignore handling, retaining a bounded filesystem fallback without rg.
pub fn index_project_files(root: &Path, max_files: usize) -> Vec<String> {
    if max_files == 0 {
        return Vec::new();
    }
    if let Ok(mut child) = Command::new("rg")
        .current_dir(root)
        .args([
            "--no-config",
            "--files",
            "--null",
            "--hidden",
            "--no-require-git",
            "--sort",
            "path",
            "--glob",
            "!{.git,.worktrees,target,node_modules,dist,build,.next,__pycache__}",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        let stdout = child.stdout.take().expect("piped rg stdout");
        let files: Vec<_> = BufReader::new(stdout)
            .split(0)
            .map_while(Result::ok)
            .filter_map(|bytes| String::from_utf8(bytes).ok())
            .take(max_files)
            .collect();
        if files.len() == max_files {
            let _ = child.kill();
        }
        let status = child.wait();
        if !files.is_empty() || status.is_ok_and(|s| matches!(s.code(), Some(0 | 1))) {
            return files;
        }
    }

    let mut out = Vec::new();
    fn walk(base: &Path, dir: &Path, depth: usize, max_files: usize, out: &mut Vec<String>) {
        if depth > 7 || out.len() >= max_files {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut sorted: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        sorted.sort();
        for path in sorted {
            if out.len() >= max_files {
                break;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == ".git"
                || name == ".worktrees"
                || name == "target"
                || name == "node_modules"
                || name == "dist"
                || name == "build"
                || name == ".next"
                || name == "__pycache__"
            {
                continue;
            }
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                walk(base, &path, depth + 1, max_files, out);
            } else if meta.is_file() && let Ok(rel) = path.strip_prefix(base) {
                out.push(rel.display().to_string());
            }
        }
    }
    walk(root, root, 0, max_files, &mut out);
    out
}

/// Computes a fuzzy subsequence rank score for `⌘P` Quick Open (higher is better, `None` = no match).
pub fn fuzzy_score_path(path: &str, query: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(1);
    }
    let lower = path.to_lowercase();
    let file_name = Path::new(&lower)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&lower);

    if file_name == q {
        return Some(1000);
    }
    if file_name.starts_with(&q) {
        return Some(800 - (file_name.len() as i32));
    }
    if file_name.contains(&q) {
        return Some(600 - (file_name.len() as i32));
    }
    if lower.contains(&q) {
        return Some(400 - (lower.len() as i32));
    }

    // Subsequence match
    let mut q_chars = q.chars().peekable();
    let mut score = 150i32;
    let mut streak = 0i32;
    for ch in lower.chars() {
        if q_chars.peek() == Some(&ch) {
            q_chars.next();
            streak += 1;
            score += 8 + streak * 3;
        } else {
            streak = 0;
        }
    }
    if q_chars.peek().is_none() {
        Some(score - (lower.len() as i32 / 2))
    } else {
        None
    }
}

/// Lightweight syntax token classes for our native GPUI Code Editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxKind {
    Plain,
    Keyword,
    TypeName,
    StringLit,
    Number,
    Comment,
    Function,
    Macro,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub text: String,
    pub kind: SyntaxKind,
}

/// Fast multi-language syntax tokenizer (Rust, TS/JS, Python, Go, JSON, TOML, YAML, HTML, CSS, Bash, SQL).
pub fn tokenize_code_line(line: &str, lang: &str) -> Vec<SyntaxSpan> {
    if line.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let hash_comment = matches!(lang, "python" | "toml" | "yaml" | "bash" | "sh" | "ruby");
    let dash_comment = lang == "sql";

    while i < len {
        // Line comments
        if (bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/')
            || (hash_comment && bytes[i] == b'#')
            || (dash_comment && bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-')
        {
            spans.push(SyntaxSpan {
                text: line[i..].to_string(),
                kind: SyntaxKind::Comment,
            });
            break;
        }

        // Quoted strings
        if bytes[i] == b'"' || bytes[i] == b'\'' || bytes[i] == b'`' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            spans.push(SyntaxSpan {
                text: line[start..i].to_string(),
                kind: SyntaxKind::StringLit,
            });
            continue;
        }

        // Numbers
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            spans.push(SyntaxSpan {
                text: line[start..i].to_string(),
                kind: SyntaxKind::Number,
            });
            continue;
        }

        // Identifiers / keywords / types / macros / function calls
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            if i < len && bytes[i] == b'!' {
                i += 1;
                spans.push(SyntaxSpan {
                    text: line[start..i].to_string(),
                    kind: SyntaxKind::Macro,
                });
                continue;
            }
            let kind = if is_keyword(word, lang) {
                SyntaxKind::Keyword
            } else if i < len && bytes[i] == b'(' {
                SyntaxKind::Function
            } else if word
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
            {
                SyntaxKind::TypeName
            } else {
                SyntaxKind::Plain
            };
            spans.push(SyntaxSpan {
                text: word.to_string(),
                kind,
            });
            continue;
        }

        // Punctuation / whitespace run (advance safely on UTF-8 char boundary)
        let start = i;
        if let Some(ch) = line[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
        while i < len {
            let b = bytes[i];
            if b.is_ascii_alphanumeric()
                || b == b'_'
                || b == b'"'
                || b == b'\''
                || b == b'`'
                || (b == b'/' && i + 1 < len && bytes[i + 1] == b'/')
                || (hash_comment && b == b'#')
            {
                break;
            }
            if let Some(ch) = line[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        spans.push(SyntaxSpan {
            text: line[start..i].to_string(),
            kind: SyntaxKind::Plain,
        });
    }

    spans
}

fn is_keyword(word: &str, lang: &str) -> bool {
    match lang {
        "rust" => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "use"
                | "mod"
                | "match"
                | "if"
                | "else"
                | "for"
                | "while"
                | "loop"
                | "return"
                | "async"
                | "await"
                | "move"
                | "const"
                | "static"
                | "type"
                | "where"
                | "self"
                | "Self"
                | "true"
                | "false"
                | "in"
                | "as"
                | "ref"
                | "unsafe"
        ),
        "python" => matches!(
            word,
            "def" | "class"
                | "import"
                | "from"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "while"
                | "with"
                | "as"
                | "try"
                | "except"
                | "finally"
                | "async"
                | "await"
                | "True"
                | "False"
                | "None"
                | "in"
                | "and"
                | "or"
                | "not"
                | "yield"
                | "lambda"
        ),
        _ => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "export"
                | "import"
                | "from"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "switch"
                | "case"
                | "async"
                | "await"
                | "class"
                | "interface"
                | "type"
                | "enum"
                | "struct"
                | "func"
                | "package"
                | "true"
                | "false"
                | "null"
                | "undefined"
                | "new"
                | "try"
                | "catch"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_and_search_keep_stable_prefixes_across_larger_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("target")).unwrap();
        fs::write(root.join("target/generated.rs"), "hit").unwrap();
        for i in (0..30).rev() {
            fs::write(root.join(format!("file{i:02}.rs")), "hit").unwrap();
        }
        let indexed = index_project_files(root, 100);
        assert_eq!(indexed.len(), 30);
        assert_eq!(index_project_files(root, 24), indexed[..24]);
        assert_eq!(indexed[29], "file29.rs");
        let search = |max_matches| {
            let options = SearchOptions {
                max_matches,
                ..Default::default()
            };
            search_project_files_checked(root, "hit", None, options).unwrap()
        };
        let first = search(10);
        let expanded = search(30);
        assert!(first.truncated);
        assert!(!expanded.truncated);
        assert_eq!(expanded.matches.len(), 30);
        assert_eq!(first.matches, expanded.matches[..10]);
    }

    #[test]
    fn search_project_files_checked_returns_error_on_invalid_regex() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("lib.rs"), "pub fn alpha() {}\n").expect("write");

        let opts = SearchOptions {
            case_sensitive: false,
            use_regex: true,
            whole_word: false,
            max_matches: 50,
        };

        for bad in ["[unclosed", "(unclosed", "unmatched)", "*bad", "a{5,2}", "trail\\"] {
            let err = search_project_files_checked(dir.path(), bad, None, opts)
                .expect_err(&format!("expected error for regex '{bad}'"));
            assert!(!err.is_empty());
        }

        // Valid regex matches accurately
        let report = search_project_files_checked(dir.path(), r"fn\s+alp[a-z]+", None, opts)
            .expect("valid regex");
        assert_eq!(report.matches.len(), 1);
        assert!(!report.truncated);
        assert_eq!(report.matches[0].line_number, 1);
    }

    #[test]
    fn search_project_files_checked_sets_truncated_flag_accurately() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut content = String::new();
        for i in 1..=12 {
            content.push_str(&format!("let needle_item_{i} = {i};\n"));
        }
        fs::write(dir.path().join("items.rs"), content).expect("write");

        let truncated_report = search_project_files_checked(
            dir.path(),
            "needle_item_",
            Some("*.rs"),
            SearchOptions {
                case_sensitive: true,
                use_regex: false,
                whole_word: false,
                max_matches: 5,
            },
        )
        .expect("truncated search");
        assert_eq!(truncated_report.matches.len(), 5);
        assert!(truncated_report.truncated);
        assert!(truncated_report.files_searched >= 1);

        let exact_report = search_project_files_checked(
            dir.path(),
            "needle_item_",
            Some("*.rs"),
            SearchOptions {
                case_sensitive: true,
                use_regex: false,
                whole_word: false,
                max_matches: 12,
            },
        )
        .expect("exact search");
        assert_eq!(exact_report.matches.len(), 12);
        assert!(!exact_report.truncated);
    }

    #[test]
    fn extract_match_snippet_center_slices_long_and_utf8_lines_safely() {
        let prefix = "🚀café_".repeat(40);
        let suffix = "_日本語_tail".repeat(40);
        let minified = format!("{prefix}TARGET_TOKEN{suffix}");

        let snippet = extract_match_snippet(&minified, "target_token", false, false, 64);
        assert_eq!(snippet.matched, "TARGET_TOKEN");
        assert!(snippet.before.starts_with('…'));
        assert!(snippet.after.ends_with('…'));
        let total_chars = snippet.before.chars().count()
            + snippet.matched.chars().count()
            + snippet.after.chars().count();
        assert!(total_chars <= 65);

        let re_snippet = extract_match_snippet("pub fn render_pane_42() {}", r"render_\w+", true, true, 80);
        assert_eq!(re_snippet.before, "pub fn ");
        assert_eq!(re_snippet.matched, "render_pane_42");
        assert_eq!(re_snippet.after, "() {}");
    }

    #[test]
    fn mini_regex_rejects_empty_inline_flag_repeat_bomb_without_hanging() {
        for pattern in [
            "((((?i)(?i)){500}){500}){500}",
            "((?:|){500}){500}",
            "((?i)(?i)){500}",
        ] {
            match MiniRegex::compile(pattern, true) {
                Err(msg) => assert!(!msg.is_empty()),
                Ok(re) => {
                    assert_eq!(re.find("abc"), Some((0, 0)));
                }
            }
        }
    }

    #[test]
    fn mini_regex_rejects_excessive_nesting_depth() {
        let deeply_nested = format!("{}a{}", "(".repeat(100), ")".repeat(100));
        let err = MiniRegex::compile(&deeply_nested, true)
            .err()
            .expect("100 nested groups must fail cleanly");
        assert!(
            err.contains("depth"),
            "expected nesting depth error, got: {err}"
        );

        let unclosed_deep = "(".repeat(100);
        let err2 = MiniRegex::compile(&unclosed_deep, true)
            .err()
            .expect("100 unclosed groups must fail cleanly");
        assert!(
            err2.contains("depth"),
            "expected nesting depth error, got: {err2}"
        );
    }

    #[test]
    fn mini_regex_matches_long_non_matching_line_in_linear_time() {
        let re = MiniRegex::compile(".*foo", true).expect("compile .*foo");
        let haystack = "a".repeat(50_000);
        let start = std::time::Instant::now();
        assert_eq!(re.find(&haystack), None);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "single-pass PikeVM should complete .*foo on 50KB line rapidly"
        );

        // Verify greedy, lazy, anchors, and leftmost-first semantics on the single-pass VM
        let greedy = MiniRegex::compile(".*foo", true).expect("compile greedy");
        assert_eq!(greedy.find("xxfooyyfoo"), Some((0, 10)));

        let lazy = MiniRegex::compile(".*?foo", true).expect("compile lazy");
        assert_eq!(lazy.find("xxfooyyfoo"), Some((0, 5)));

        let anchored = MiniRegex::compile(r"^alpha\b.*\bomega$", false).expect("compile anchored");
        assert_eq!(anchored.find("ALPHA middle OMEGA"), Some((0, 18)));
        assert_eq!(anchored.find("x ALPHA middle OMEGA"), None);
    }

    #[test]
    fn snippet_extractor_find_from_and_find_all_preserve_utf8_and_anchors() {
        let ext = SnippetExtractor::new("a", true, true);
        let text = "_a   🦀ba   a";
        let spans = ext.find_all_in(text);
        assert_eq!(spans.len(), 3);
        for &(s, e) in &spans {
            assert_eq!(text.get(s..e), Some("a"));
        }
        // Mid-emoji byte offset rounds safely to the next char boundary without panicking
        let after_crab = ext.find_from(text, 6);
        assert!(after_crab.is_some());
        if let Some((s, e)) = after_crab {
            assert_eq!(text.get(s..e), Some("a"));
            assert!(s > 6);
        }

        // `^foo` anchor never falsely matches midline when searching from byte > 0
        let anchored = SnippetExtractor::new("^foo", true, true);
        assert_eq!(anchored.find_from("foo_bar foo", 0), Some((0, 3)));
        assert_eq!(anchored.find_from("foo_bar foo", 1), None);
        assert_eq!(anchored.find_from("   foo", 0), None);
        assert_eq!(anchored.find_all_in("foo bar foo"), vec![(0, 3)]);
    }

    #[test]
    fn search_project_files_checked_and_fallback_respect_whole_word() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join("words.rs"),
            "let scatter = 1;\nlet cat = 2;\nlet _a = \"🦀ba\";\nlet a = 3;\n",
        )
        .expect("write");

        let opts = SearchOptions {
            case_sensitive: true,
            use_regex: false,
            whole_word: true,
            max_matches: 50,
        };
        let report = search_project_files_checked(dir.path(), "cat", None, opts).expect("search");
        assert_eq!(report.matches.len(), 1);
        assert_eq!(report.matches[0].line_number, 2);

        let fb_report = fallback_rust_search(
            dir.path(),
            "a",
            None,
            SearchOptions {
                case_sensitive: true,
                use_regex: true,
                whole_word: true,
                max_matches: 50,
            },
            50,
        )
        .expect("fallback whole_word regex");
        assert_eq!(fb_report.matches.len(), 1);
        assert_eq!(fb_report.matches[0].line_number, 4);
    }
}
