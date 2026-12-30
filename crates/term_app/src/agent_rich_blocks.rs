//! Interactive inline charts, diagrams, collapsible syntax-highlighted script/code cards,
//! and live inline script execution — all rendered strictly in TermEmu's active theme
//! palette (`ThemeTokens` + `cx.theme()`).

use crate::agent_canvas::render_working_ring;
use crate::agent_pane::{AgentPaneEvent, AgentPaneView};
use crate::provider_assets::render_brand_svg_path;
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px};
use gpui_kit::component::chart::{
    AreaChart, BarChart, LineChart, PieChart, RadarChart, SankeyChart,
};
use gpui_kit::component::input::HighlightStyleResolver as _;
use gpui_kit::component::plot::shape::{BarAlignment, SankeyLink};
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, TextView, TextViewState, TextViewStyle, markdown_ast,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, Context, Corners, Edges, Entity,
    FontWeight, HighlightStyle, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, PathBuilder, Pixels, Point, SharedString, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, Subscription, WeakEntity, Window, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::FluentBuilder as _, quad, size, transparent_black,
};
use parking_lot::Mutex;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT_INLINE_RUN_SEQ: AtomicU64 = AtomicU64::new(1);
use std::thread;
use std::time::Instant;
use term_core::rich_content::{parse_rich_markdown_streaming, split_streaming_markdown_chunks};
use term_core::{
    AgentToolCall, AgentToolStatus, AgentToolVisualStyle, AutolinkContext, ChartBlock, ChartKind,
    ChartSpec, CodeBlockSpec, DiagramBlock, DiagramDirection, DiagramEdgeStyle, DiagramKind,
    DiagramNodeShape, DiagramSpec, FlowchartLayout, RichMarkdownSegment, ScriptRunner,
    SequenceLayout, discover_autolink_context, display_language_name,
    extract_chart_from_output, format_compact_number, layout_flowchart, layout_sequence,
    normalize_code_language,
};

// ── Bounded Syntax Highlighting & Chunk-Cache Constants ───────────────────────

/// Maximum byte length per line passed to `syntect` or `StyledText` / `SelectableText`.
/// Ultra-long lines (e.g. minified JSON) are elided with `… (+N B)` to prevent UI stalls.
pub const MAX_HIGHLIGHT_LINE_BYTES: usize = 4096;

/// Initial line window syntax-highlighted eagerly for large code/read blocks.
/// Lines beyond this window render as plain capped text without running `syntect` off-screen.
pub const INITIAL_HIGHLIGHT_LINES: usize = 512;

/// Maximum number of highlighted lines retained in the cross-view thread-local LRU memo.
pub const MEMO_MAX_LINES: usize = 65_536;

/// Truncates/elides lines longer than `MAX_HIGHLIGHT_LINE_BYTES` (4096 B) at a safe UTF-8
/// boundary with `… (+N B)`. Returns `Cow::Borrowed` with zero allocation when within cap.
pub fn cap_highlight_line(line: &str) -> Cow<'_, str> {
    if line.len() <= MAX_HIGHLIGHT_LINE_BYTES {
        return Cow::Borrowed(line);
    }
    let mut cut = MAX_HIGHLIGHT_LINE_BYTES;
    while cut > 0 && !line.is_char_boundary(cut) {
        cut -= 1;
    }
    let omitted = line.len().saturating_sub(cut);
    Cow::Owned(format!("{}… (+{} B)", &line[..cut], omitted))
}

/// Applies the 4096 B line cap across a multi-line text buffer (zero allocation fast path
/// when no line exceeds `MAX_HIGHLIGHT_LINE_BYTES` and `max_lines` is not exceeded).
fn cap_code_block_lines(code: &str, max_lines: Option<usize>) -> Cow<'_, str> {
    let bytes = code.as_bytes();
    let mut needs_rewrite = false;
    let mut line_start = 0usize;
    let mut line_count = 0usize;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        line_count += 1;
        let line_end = if nl > line_start && bytes[nl - 1] == b'\r' {
            nl - 1
        } else {
            nl
        };
        if line_end - line_start > MAX_HIGHLIGHT_LINE_BYTES {
            needs_rewrite = true;
            break;
        }
        if max_lines.is_some_and(|cap| line_count >= cap) && nl + 1 < bytes.len() {
            needs_rewrite = true;
            break;
        }
        line_start = nl + 1;
    }
    if !needs_rewrite && line_start < bytes.len() {
        line_count += 1;
        if bytes.len() - line_start > MAX_HIGHLIGHT_LINE_BYTES {
            needs_rewrite = true;
        }
        if max_lines.is_some_and(|cap| line_count > cap) {
            needs_rewrite = true;
        }
    }
    if !needs_rewrite {
        return Cow::Borrowed(code);
    }

    let mut out = String::with_capacity(code.len().min(64 * 1024));
    let mut emitted = 0usize;
    for raw_line in code.split('\n') {
        if let Some(cap) = max_lines
            && emitted >= cap
        {
            break;
        }
        if emitted > 0 {
            out.push('\n');
        }
        let clean = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        out.push_str(cap_highlight_line(clean).as_ref());
        emitted += 1;
    }
    Cow::Owned(out)
}

/// Splits a code block into an initial syntax-highlightable window (up to `max_highlight_lines`,
/// every line capped at `MAX_HIGHLIGHT_LINE_BYTES`) and an optional plain capped tail so
/// `syntect` never lexes thousands of off-screen lines.
fn split_highlight_window(code: &str, max_highlight_lines: usize) -> (Cow<'_, str>, Option<String>) {
    let bytes = code.as_bytes();
    let mut split_at: Option<usize> = None;
    let mut seen_lines = 0usize;
    for nl in memchr::memchr_iter(b'\n', bytes) {
        seen_lines += 1;
        if seen_lines == max_highlight_lines {
            if nl + 1 < bytes.len() {
                split_at = Some(nl);
            }
            break;
        }
    }

    if let Some(nl_pos) = split_at {
        let head = cap_code_block_lines(&code[..nl_pos], None);
        let tail_raw = &code[nl_pos + 1..];
        let tail_capped = cap_code_block_lines(tail_raw, None).into_owned();
        (head, Some(tail_capped))
    } else {
        (cap_code_block_lines(code, None), None)
    }
}

/// Bounded 2-generation cache (O(1) lookup, O(1) insert, hot-entry promotion, bounded memory)
/// used for streaming-stable chunk-level markdown parsing.
struct TwoGenCache<K, V> {
    current: foldhash::HashMap<K, V>,
    previous: foldhash::HashMap<K, V>,
    max_gen_entries: usize,
    hits: usize,
    misses: usize,
}

impl<K: Eq + Hash, V> TwoGenCache<K, V> {
    fn new(max_gen_entries: usize) -> Self {
        Self {
            current: foldhash::HashMap::default(),
            previous: foldhash::HashMap::default(),
            max_gen_entries: max_gen_entries.max(1),
            hits: 0,
            misses: 0,
        }
    }

    fn get(&mut self, key: &K) -> Option<&V> {
        if self.current.contains_key(key) {
            self.hits += 1;
            return self.current.get(key);
        }
        if let Some((k, v)) = self.previous.remove_entry(key) {
            self.hits += 1;
            if self.current.len() >= self.max_gen_entries {
                self.previous = std::mem::take(&mut self.current);
            }
            self.current.insert(k, v);
            return self.current.get(key);
        }
        self.misses += 1;
        None
    }

    fn insert(&mut self, key: K, value: V) {
        if self.current.len() >= self.max_gen_entries {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key, value);
    }

    fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    #[cfg(test)]
    fn stats(&self) -> (usize, usize) {
        (self.hits, self.misses)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ChunkParseCacheKey {
    chunk_hash: u64,
    chunk_len: usize,
    cwd: PathBuf,
    show_heading_hashes: bool,
    is_tail_streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct HighlightLineKey {
    lang: String,
    content_hash: u64,
    line_len: usize,
}

struct LruNode<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Cross-view O(1) bounded LRU memo caching syntax-highlighted line spans keyed by
/// `(lang, content_hash)` so virtualized scrolling and remounts avoid re-lexing.
struct HighlightLineMemo {
    entries: Vec<LruNode<HighlightLineKey, Arc<[(Range<usize>, &'static str)]>>>,
    index: foldhash::HashMap<HighlightLineKey, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    capacity: usize,
    hits: usize,
    misses: usize,
    evictions: usize,
}

impl HighlightLineMemo {
    fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            index: foldhash::HashMap::default(),
            head: None,
            tail: None,
            capacity: capacity.max(1),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.index.len()
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        let prev = self.entries[idx].prev;
        let next = self.entries[idx].next;
        if let Some(p) = prev {
            self.entries[p].next = next;
        }
        if let Some(n) = next {
            self.entries[n].prev = prev;
        } else {
            self.tail = prev;
        }
        self.entries[idx].prev = None;
        self.entries[idx].next = self.head;
        if let Some(old_head) = self.head {
            self.entries[old_head].prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn get_or_highlight(
        &mut self,
        lang: &str,
        capped_line: &str,
    ) -> Arc<[(Range<usize>, &'static str)]> {
        let key = HighlightLineKey {
            lang: lang.to_string(),
            content_hash: fast_str_hash(capped_line),
            line_len: capped_line.len(),
        };
        if let Some(&idx) = self.index.get(&key) {
            self.hits += 1;
            self.move_to_front(idx);
            return Arc::clone(&self.entries[idx].value);
        }
        self.misses += 1;
        let spans: Arc<[(Range<usize>, &'static str)]> =
            Arc::from(tokenize_single_code_line(lang, capped_line));

        if self.entries.len() < self.capacity {
            let idx = self.entries.len();
            self.entries.push(LruNode {
                key: key.clone(),
                value: Arc::clone(&spans),
                prev: None,
                next: self.head,
            });
            if let Some(old_head) = self.head {
                self.entries[old_head].prev = Some(idx);
            }
            self.head = Some(idx);
            if self.tail.is_none() {
                self.tail = Some(idx);
            }
            self.index.insert(key, idx);
        } else if let Some(evict_idx) = self.tail {
            let old_key = std::mem::replace(&mut self.entries[evict_idx].key, key.clone());
            self.index.remove(&old_key);
            self.entries[evict_idx].value = Arc::clone(&spans);
            self.index.insert(key, evict_idx);
            self.evictions += 1;
            self.move_to_front(evict_idx);
        }

        spans
    }
}

thread_local! {
    static HIGHLIGHT_LINE_MEMO: RefCell<HighlightLineMemo> =
        RefCell::new(HighlightLineMemo::new(MEMO_MAX_LINES));
}

pub(crate) fn highlight_line_memoized<'a>(
    lang: &str,
    line: &'a str,
) -> (Cow<'a, str>, Arc<[(Range<usize>, &'static str)]>) {
    let capped = cap_highlight_line(line);
    if lang.is_empty() || lang == "text" || capped.is_empty() {
        return (capped, Arc::from([]));
    }
    let spans = HIGHLIGHT_LINE_MEMO.with(|memo| memo.borrow_mut().get_or_highlight(lang, &capped));
    (capped, spans)
}

fn resolve_line_highlight_styles(
    spans: &[(Range<usize>, &'static str)],
    text_len: usize,
    theme: &gpui_kit::component::highlighter::HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(spans.len());
    for (range, name) in spans {
        if range.start < range.end
            && range.end <= text_len
            && let Some(style) = theme.style(name)
        {
            out.push((range.clone(), style));
        }
    }
    out
}

pub(crate) fn infer_lang_from_filename(file_name: &str) -> &'static str {
    let lower = file_name.to_ascii_lowercase();
    if lower == "dockerfile" {
        return "bash";
    }
    if lower == "makefile" || lower == "justfile" {
        return "bash";
    }
    let ext = lower.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => "rust",
        "ts" | "mts" | "cts" | "tsx" => "typescript",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "py" | "pyi" => "python",
        "sh" | "bash" | "zsh" => "bash",
        "json" | "jsonc" | "jsonl" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "go" => "go",
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" => "cpp",
        "java" | "kt" | "kts" => "java",
        "swift" => "swift",
        "rb" => "ruby",
        "sql" => "sql",
        "md" | "mdx" => "markdown",
        "css" | "scss" | "sass" | "less" => "css",
        "html" | "htm" | "xml" | "svg" => "html",
        "diff" | "patch" => "diff",
        _ => "text",
    }
}

fn is_syntax_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "let"
            | "mut"
            | "pub"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "type"
            | "where"
            | "use"
            | "mod"
            | "const"
            | "static"
            | "async"
            | "await"
            | "move"
            | "ref"
            | "if"
            | "else"
            | "match"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "break"
            | "continue"
            | "return"
            | "as"
            | "unsafe"
            | "extern"
            | "crate"
            | "super"
            | "self"
            | "Self"
            | "function"
            | "var"
            | "export"
            | "import"
            | "from"
            | "default"
            | "class"
            | "extends"
            | "interface"
            | "implements"
            | "new"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "switch"
            | "case"
            | "def"
            | "elif"
            | "except"
            | "with"
            | "lambda"
            | "yield"
            | "pass"
            | "raise"
            | "and"
            | "or"
            | "not"
            | "is"
            | "package"
            | "func"
            | "defer"
            | "go"
            | "chan"
            | "select"
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "JOIN"
            | "INSERT"
            | "UPDATE"
            | "DELETE"
            | "CREATE"
            | "TABLE"
            | "then"
            | "fi"
            | "do"
            | "done"
            | "esac"
            | "local"
    )
}

/// Fast single-line syntax tokenizer emitting standard theme capture names
/// (`comment`, `string`, `keyword`, `type`, `function`, `number`, `attribute`,
/// `property`, `boolean`, `title`) for bounded LRU memoization.
fn tokenize_single_code_line(lang: &str, line: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut out = Vec::new();
    if line.is_empty() || lang == "text" {
        return out;
    }
    let bytes = line.as_bytes();
    let len = bytes.len();

    if lang == "diff" {
        match bytes[0] {
            b'+' => out.push((0..len, "string")),
            b'-' => out.push((0..len, "keyword")),
            b'@' => out.push((0..len, "function")),
            _ => {}
        }
        return out;
    }
    if lang == "markdown" && line.trim_start().starts_with('#') {
        out.push((0..len, "title"));
        return out;
    }

    let hash_comments = matches!(lang, "python" | "toml" | "bash" | "yaml" | "ruby");
    let slash_comments = !matches!(lang, "python" | "toml" | "bash" | "yaml" | "markdown" | "sql");
    let dash_comments = lang == "sql";

    let mut i = 0usize;
    while i < len {
        let b = bytes[i];

        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            out.push((i..len, "comment"));
            break;
        }
        if dash_comments && b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            out.push((i..len, "comment"));
            break;
        }
        if hash_comments && b == b'#' {
            out.push((i..len, "comment"));
            break;
        }
        if lang == "rust" && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!') {
            out.push((i..len, "attribute"));
            break;
        }
        if slash_comments && b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            if let Some(rel) = line[i + 2..].find("*/") {
                let end = i + 2 + rel + 2;
                out.push((i..end, "comment"));
                i = end;
                continue;
            } else {
                out.push((i..len, "comment"));
                break;
            }
        }
        if b == b'@' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.') {
                i += 1;
            }
            out.push((start..i, "attribute"));
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            if b == b'\'' && lang == "rust" {
                let next_is_char = i + 2 < len && bytes[i + 2] == b'\'';
                let next_is_esc = i + 3 < len && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'';
                if !next_is_char && !next_is_esc {
                    let start = i;
                    i += 1;
                    while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                        i += 1;
                    }
                    if i > start + 1 {
                        out.push((start..i, "type"));
                    }
                    continue;
                }
            }
            let quote = b;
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
            let rest = line[i..].trim_start();
            let capture = if matches!(lang, "json" | "toml" | "yaml") && rest.starts_with(':') {
                "property"
            } else {
                "string"
            };
            out.push((start..i, capture));
            continue;
        }
        if b.is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_hexdigit()
                    || matches!(bytes[i], b'.' | b'_' | b'x' | b'X'))
            {
                i += 1;
            }
            out.push((start..i, "number"));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let next_byte = bytes.get(i).copied();
            let capture = if matches!(word, "true" | "false" | "True" | "False" | "null" | "None" | "nil") {
                Some("boolean")
            } else if !matches!(lang, "toml" | "yaml" | "json") && is_syntax_keyword(word) {
                Some("keyword")
            } else if next_byte == Some(b'!') && lang == "rust" {
                i += 1;
                Some("attribute")
            } else if next_byte == Some(b'(') {
                Some("function")
            } else if matches!(lang, "toml" | "yaml")
                && line[i..].trim_start().starts_with(['=', ':'])
            {
                Some("property")
            } else if word.as_bytes()[0].is_ascii_uppercase()
                && word.len() > 1
                && word.bytes().any(|c| c.is_ascii_lowercase())
            {
                Some("type")
            } else {
                None
            };
            if let Some(cap) = capture {
                out.push((start..i, cap));
            }
            continue;
        }

        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    out
}

#[inline]
fn fast_count_lines(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    let bytes = s.as_bytes();
    let nl = memchr::memchr_iter(b'\n', bytes).count();
    if bytes.last() == Some(&b'\n') {
        nl
    } else {
        nl + 1
    }
}

// ── Retained UI State for Rich Chat Blocks ────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartViewMode {
    Kind(ChartKind),
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

pub struct InlineScriptRun {
    pub status: Arc<Mutex<ScriptRunStatus>>,
    pub output: Arc<Mutex<String>>,
    pub exit_code: Arc<Mutex<Option<i32>>>,
    pub started_at: Instant,
    pub finished_ms: Arc<Mutex<Option<u64>>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub child_pid: Arc<Mutex<Option<u32>>>,
}

impl InlineScriptRun {
    pub fn current_status(&self) -> ScriptRunStatus {
        *self.status.lock()
    }

    pub fn current_output(&self) -> String {
        self.output.lock().clone()
    }

    pub fn current_exit_code(&self) -> Option<i32> {
        *self.exit_code.lock()
    }

    pub fn elapsed_ms(&self) -> u64 {
        if let Some(done) = *self.finished_ms.lock() {
            done
        } else {
            self.started_at.elapsed().as_millis() as u64
        }
    }

    pub fn stop(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        if let Some(pid) = *self.child_pid.lock() {
            #[cfg(unix)]
            {
                let _ = Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
        *self.status.lock() = ScriptRunStatus::Cancelled;
        *self.finished_ms.lock() = Some(self.started_at.elapsed().as_millis() as u64);
    }
}

fn fast_str_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.len().hash(&mut h);
    s.hash(&mut h);
    h.finish()
}

fn deterministic_hash<T: Hash>(value: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn key_belongs_to_item(key: &str, item_id: &str) -> bool {
    if item_id.is_empty() {
        return false;
    }
    let check = |k: &str| {
        k == item_id
            || k.strip_prefix(item_id)
                .is_some_and(|rest| rest.starts_with('-') || rest.starts_with(':'))
            || k.strip_suffix(item_id)
                .is_some_and(|rest| rest.ends_with('-') || rest.ends_with(':'))
            || k.find(item_id).is_some_and(|pos| {
                let before_ok = pos == 0
                    || matches!(k.as_bytes()[pos - 1], b'-' | b':');
                let end = pos + item_id.len();
                let after_ok = end == k.len()
                    || matches!(k.as_bytes()[end], b'-' | b':');
                before_ok && after_ok
            })
    };
    check(key) || key.strip_prefix("code:").is_some_and(check)
}

/// Pure, theme-free cached parse result for Grep tool output.
#[derive(Debug, Clone)]
struct ParsedGrepCard {
    pattern: String,
    rel_scope: Option<String>,
    groups: Vec<GrepFileGroup>,
    total_matches: usize,
    raw_lines: Vec<String>,
    approx_bytes: usize,
}

/// Pure, theme-free cached parse result for Read tool output.
#[derive(Debug, Clone)]
struct ParsedReadCard {
    raw_path: String,
    rel_path: String,
    dir_prefix: String,
    file_name: String,
    range_label: Option<String>,
    first_line_num: Option<usize>,
    lines: Vec<(Option<usize>, String)>,
    approx_bytes: usize,
}

struct CachedTextView {
    state: Entity<TextViewState>,
    last_len: usize,
    last_hash: u64,
    was_parsing: Rc<Cell<bool>>,
    last_rendered_len: Rc<Cell<usize>>,
    _sub: Subscription,
}

pub struct RichBlockUiState {
    pub code_collapsed: HashMap<String, bool>,
    pub output_collapsed: HashMap<String, bool>,
    pub output_full: HashSet<String>,
    pub code_runs: HashMap<String, InlineScriptRun>,
    pub chart_view_override: HashMap<String, ChartViewMode>,
    pub chart_hidden_series: HashMap<String, HashSet<usize>>,
    pub chart_collapsed: HashMap<String, bool>,
    pub diagram_direction_override: HashMap<String, DiagramDirection>,
    pub diagram_zoom: HashMap<String, f32>,
    pub diagram_selected_node: HashMap<String, String>,
    pub diagram_show_source: HashMap<String, bool>,
    pub diagram_collapsed: HashMap<String, bool>,
    pub saved_script_feedback: HashMap<String, (PathBuf, Instant)>,
    parsed_md_cache:
        RefCell<HashMap<(String, bool, bool), (usize, u64, Arc<Vec<RichMarkdownSegment>>)>>,
    chunk_md_cache: RefCell<TwoGenCache<ChunkParseCacheKey, Arc<Vec<RichMarkdownSegment>>>>,
    autolink_ctx_cache: RefCell<Option<(PathBuf, Arc<AutolinkContext>)>>,
    smart_link_ext_cache: RefCell<Option<((PathBuf, bool, u32, SharedString), MarkdownExtensions)>>,
    flowchart_layout_cache: RefCell<HashMap<(String, u8), (usize, Arc<FlowchartLayout>)>>,
    sequence_layout_cache: RefCell<HashMap<String, (usize, Arc<SequenceLayout>)>>,
    tool_chart_cache: RefCell<HashMap<String, (usize, u64, Option<ChartSpec>)>>,
    grep_card_cache: RefCell<HashMap<String, (usize, u64, Arc<ParsedGrepCard>)>>,
    read_card_cache: RefCell<HashMap<String, (usize, u64, Arc<ParsedReadCard>)>>,
    text_view_cache: RefCell<HashMap<String, CachedTextView>>,
    row_text_views: Rc<RefCell<HashMap<usize, Vec<Entity<TextViewState>>>>>,
    active_render_row: Cell<Option<usize>>,
    text_view_row_index: RefCell<HashMap<String, usize>>,
    pending_remeasure_keys: Rc<RefCell<HashSet<String>>>,
}

impl Default for RichBlockUiState {
    fn default() -> Self {
        Self {
            code_collapsed: HashMap::new(),
            output_collapsed: HashMap::new(),
            output_full: HashSet::new(),
            code_runs: HashMap::new(),
            chart_view_override: HashMap::new(),
            chart_hidden_series: HashMap::new(),
            chart_collapsed: HashMap::new(),
            diagram_direction_override: HashMap::new(),
            diagram_zoom: HashMap::new(),
            diagram_selected_node: HashMap::new(),
            diagram_show_source: HashMap::new(),
            diagram_collapsed: HashMap::new(),
            saved_script_feedback: HashMap::new(),
            parsed_md_cache: RefCell::new(HashMap::new()),
            chunk_md_cache: RefCell::new(TwoGenCache::new(512)),
            autolink_ctx_cache: RefCell::new(None),
            smart_link_ext_cache: RefCell::new(None),
            flowchart_layout_cache: RefCell::new(HashMap::new()),
            sequence_layout_cache: RefCell::new(HashMap::new()),
            tool_chart_cache: RefCell::new(HashMap::new()),
            grep_card_cache: RefCell::new(HashMap::new()),
            read_card_cache: RefCell::new(HashMap::new()),
            text_view_cache: RefCell::new(HashMap::new()),
            row_text_views: Rc::new(RefCell::new(HashMap::new())),
            active_render_row: Cell::new(None),
            text_view_row_index: RefCell::new(HashMap::new()),
            pending_remeasure_keys: Rc::new(RefCell::new(HashSet::new())),
        }
    }
}

impl RichBlockUiState {
    pub fn cached_autolink_context(&self, cwd: &Path) -> Arc<AutolinkContext> {
        {
            let cache = self.autolink_ctx_cache.borrow();
            if let Some((cached_cwd, ctx)) = cache.as_ref()
                && cached_cwd == cwd
            {
                return Arc::clone(ctx);
            }
        }
        let ctx = Arc::new(discover_autolink_context(cwd));
        *self.autolink_ctx_cache.borrow_mut() = Some((cwd.to_path_buf(), Arc::clone(&ctx)));
        ctx
    }

    /// Returns a frame-stable `MarkdownExtensions` instance carrying `SmartLinkPlugin` so
    /// `TextViewState::set_markdown_extensions` hits its O(1) revision early-return on every
    /// scroll/repaint frame without re-parsing Markdown.
    pub fn cached_smart_link_extensions(
        &self,
        cwd: &Path,
        weak_pane: &WeakEntity<AgentPaneView>,
        tokens: &ThemeTokens,
    ) -> MarkdownExtensions {
        let accent_rgba: gpui_kit::Rgba = tokens.accent.into();
        let accent_key = ((accent_rgba.r * 255.0).round() as u32) << 16
            | ((accent_rgba.g * 255.0).round() as u32) << 8
            | ((accent_rgba.b * 255.0).round() as u32);
        let key = (
            cwd.to_path_buf(),
            tokens.is_dark,
            accent_key,
            tokens.ui_mono.clone(),
        );
        {
            let cache = self.smart_link_ext_cache.borrow();
            if let Some((cached_key, ext)) = cache.as_ref()
                && *cached_key == key
            {
                return ext.clone();
            }
        }
        let ext = MarkdownExtensions::default().plugin(SmartLinkPlugin {
            weak_pane: weak_pane.clone(),
            cwd: cwd.to_path_buf(),
            ui_mono: tokens.ui_mono.clone(),
            is_dark: tokens.is_dark,
            accent: tokens.accent,
            info: tokens.info,
            success: tokens.success,
            warning: tokens.warning,
            text_muted: tokens.text_muted,
            palette: tokens.chart_palette(),
        });
        *self.smart_link_ext_cache.borrow_mut() = Some((key, ext.clone()));
        ext
    }

    #[allow(dead_code)]
    pub fn cached_parse_rich_markdown(
        &self,
        msg_id: &str,
        text: &str,
        cwd: &Path,
        show_heading_hashes: bool,
    ) -> Arc<Vec<RichMarkdownSegment>> {
        self.cached_parse_rich_markdown_streaming(msg_id, text, cwd, show_heading_hashes, false)
    }

    /// Chunk-cached streaming rich markdown parser.
    ///
    /// Splits `text` with `split_streaming_markdown_chunks` and caches each chunk's parsed
    /// `Vec<RichMarkdownSegment>` in a bounded 2-generation cache keyed by
    /// `(chunk_hash, chunk_len, cwd, show_heading_hashes, is_tail_streaming)`. During live
    /// streaming, closed earlier paragraphs/fences hit cache in O(1) and only the open tail
    /// chunk reparses; unclosed Mermaid/chart fences stay plain code until closed.
    pub fn cached_parse_rich_markdown_streaming(
        &self,
        msg_id: &str,
        text: &str,
        cwd: &Path,
        show_heading_hashes: bool,
        is_streaming: bool,
    ) -> Arc<Vec<RichMarkdownSegment>> {
        let len = text.len();
        let hash = fast_str_hash(text);
        let cache_key = (msg_id.to_string(), show_heading_hashes, is_streaming);
        {
            let cache = self.parsed_md_cache.borrow();
            if let Some((c_len, c_hash, segs)) = cache.get(&cache_key)
                && *c_len == len
                && *c_hash == hash
            {
                return Arc::clone(segs);
            }
        }

        let chunks = split_streaming_markdown_chunks(text);
        let last_idx = chunks.len().saturating_sub(1);
        let mut combined: Vec<RichMarkdownSegment> = Vec::with_capacity(chunks.len());

        for (idx, (_offset, chunk)) in chunks.into_iter().enumerate() {
            let is_tail_streaming = is_streaming && idx == last_idx;
            let chunk_key = ChunkParseCacheKey {
                chunk_hash: fast_str_hash(chunk),
                chunk_len: chunk.len(),
                cwd: cwd.to_path_buf(),
                show_heading_hashes,
                is_tail_streaming,
            };

            let chunk_segs = {
                let mut chunk_cache = self.chunk_md_cache.borrow_mut();
                if let Some(cached) = chunk_cache.get(&chunk_key) {
                    Arc::clone(cached)
                } else {
                    let parsed_chunk = Arc::new(parse_rich_markdown_streaming(
                        chunk,
                        cwd,
                        show_heading_hashes,
                        is_tail_streaming,
                    ));
                    chunk_cache.insert(chunk_key, Arc::clone(&parsed_chunk));
                    parsed_chunk
                }
            };

            for seg in chunk_segs.iter() {
                match (combined.last_mut(), seg) {
                    (
                        Some(RichMarkdownSegment::Markdown(prev)),
                        RichMarkdownSegment::Markdown(next),
                    ) => {
                        prev.push_str("\n\n");
                        prev.push_str(next);
                    }
                    (_, other) => combined.push(other.clone()),
                }
            }
        }

        let parsed = Arc::new(combined);
        let mut cache = self.parsed_md_cache.borrow_mut();
        if cache.len() >= 96 {
            let keep_target = 48;
            let drop_keys: Vec<(String, bool, bool)> = cache
                .keys()
                .take(cache.len().saturating_sub(keep_target))
                .cloned()
                .collect();
            for k in drop_keys {
                cache.remove(&k);
            }
        }
        cache.insert(cache_key, (len, hash, Arc::clone(&parsed)));
        parsed
    }

    #[cfg(test)]
    fn chunk_md_cache_stats(&self) -> (usize, usize) {
        self.chunk_md_cache.borrow().stats()
    }

    /// Keeps `row_text_views` and `text_view_row_index` synchronized with every
    /// `ListState::splice(old_range, new_count)` so measurement readiness and async
    /// markdown remeasures never point at shifted row indices.
    pub fn remap_row_indices_for_splice(&self, old_range: Range<usize>, new_count: usize) {
        let delta = new_count as isize - (old_range.end - old_range.start) as isize;
        let old_start = old_range.start;
        let old_end = old_range.end;

        {
            let mut row_views = self.row_text_views.borrow_mut();
            if !row_views.is_empty() {
                let mut remapped = HashMap::with_capacity(row_views.len());
                for (r, views) in row_views.drain() {
                    if r < old_start {
                        remapped.insert(r, views);
                    } else if r >= old_end {
                        if let Ok(next_r) = usize::try_from(r as isize + delta) {
                            remapped.insert(next_r, views);
                        }
                    }
                }
                *row_views = remapped;
            }
        }
        {
            let mut row_index = self.text_view_row_index.borrow_mut();
            if !row_index.is_empty() {
                row_index.retain(|_, r| {
                    if *r < old_start {
                        true
                    } else if *r >= old_end {
                        if let Ok(next_r) = usize::try_from(*r as isize + delta) {
                            *r = next_r;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                });
            }
        }
    }

    pub fn prune_row_indices(&self, row_count: usize) {
        self.row_text_views.borrow_mut().retain(|&r, _| r < row_count);
        self.text_view_row_index
            .borrow_mut()
            .retain(|_, &mut r| r < row_count);
    }

    fn cached_parsed_grep(&self, tc: &AgentToolCall, cwd: &Path) -> Arc<ParsedGrepCard> {
        let sig_len = tc.input_json.len().wrapping_add(tc.output_text.len());
        let sig_hash = deterministic_hash(&(
            tc.input_json.as_str(),
            tc.output_text.as_str(),
            tc.title.as_str(),
            tc.file_path.as_deref(),
        ));
        {
            let cache = self.grep_card_cache.borrow();
            if let Some((c_len, c_hash, card)) = cache.get(&tc.call_id)
                && *c_len == sig_len
                && *c_hash == sig_hash
            {
                return Arc::clone(card);
            }
        }

        let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
        let pattern = parsed_input
            .as_ref()
            .and_then(|v| {
                extract_json_string_field(v, &["pattern", "query", "regex", "search", "text"])
            })
            .or_else(|| {
                let t = tc.title.trim();
                (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
            })
            .unwrap_or_default();
        let raw_scope = parsed_input
            .as_ref()
            .and_then(|v| {
                extract_json_string_field(v, &["path", "dir", "directory", "glob", "include"])
            })
            .or_else(|| tc.file_path.clone());
        let rel_scope = raw_scope
            .as_deref()
            .map(|s| display_relative_path(cwd, s))
            .filter(|s| !s.is_empty() && s != ".");

        let cleaned_output = strip_ansi(&tc.output_text);
        let groups = parse_grep_output_groups(&cleaned_output);
        let total_matches: usize = groups.iter().map(|g| g.matches.len()).sum();
        let raw_lines: Vec<String> = if groups.is_empty() && !cleaned_output.trim().is_empty() {
            cleaned_output
                .lines()
                .filter(|l| !is_truncation_banner(l))
                .take(120)
                .map(|l| strip_grep_col_noise(l.trim_end_matches('\r')).into_owned())
                .collect()
        } else {
            Vec::new()
        };
        let approx_bytes = tc.output_text.len().min(256 * 1024) + pattern.len() + 256;
        let card = Arc::new(ParsedGrepCard {
            pattern,
            rel_scope,
            groups,
            total_matches,
            raw_lines,
            approx_bytes,
        });

        let mut cache = self.grep_card_cache.borrow_mut();
        let total_bytes: usize = cache.values().map(|(_, _, c)| c.approx_bytes).sum();
        if cache.len() >= 64 || total_bytes + approx_bytes > 8 * 1024 * 1024 {
            let drop_n = (cache.len() / 2).max(1);
            let drop_keys: Vec<String> = cache.keys().take(drop_n).cloned().collect();
            for k in drop_keys {
                cache.remove(&k);
            }
        }
        cache.insert(tc.call_id.clone(), (sig_len, sig_hash, Arc::clone(&card)));
        card
    }

    fn cached_parsed_read(&self, tc: &AgentToolCall, cwd: &Path) -> Arc<ParsedReadCard> {
        let sig_len = tc.input_json.len().wrapping_add(tc.output_text.len());
        let sig_hash = deterministic_hash(&(
            tc.input_json.as_str(),
            tc.output_text.as_str(),
            tc.title.as_str(),
            tc.file_path.as_deref(),
        ));
        {
            let cache = self.read_card_cache.borrow();
            if let Some((c_len, c_hash, card)) = cache.get(&tc.call_id)
                && *c_len == sig_len
                && *c_hash == sig_hash
            {
                return Arc::clone(card);
            }
        }

        let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
        let raw_path = tc
            .file_path
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                parsed_input.as_ref().and_then(|v| {
                    extract_json_string_field(v, &["path", "file_path", "file", "target"])
                })
            })
            .or_else(|| {
                let t = tc.title.trim();
                (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
            })
            .unwrap_or_default();

        let range_from_input = extract_path_line_range_suffix(&raw_path);
        let rel_path = display_relative_path(cwd, &raw_path);
        let (dir_prefix_s, file_name_s) = split_dir_and_filename(&rel_path);
        let dir_prefix = dir_prefix_s.to_string();
        let file_name = file_name_s.to_string();
        let cleaned_output = strip_ansi(&tc.output_text);
        let lines = parse_numbered_read_lines(&cleaned_output);
        let first_line_num = lines.iter().find_map(|(n, _)| *n);
        let numbered_range = {
            let last_num = lines.iter().rev().find_map(|(n, _)| *n);
            match (first_line_num, last_num) {
                (Some(a), Some(b)) if b > a => Some(format!("L{a}–{b}")),
                (Some(a), Some(_)) => Some(format!("L{a}")),
                _ => None,
            }
        };
        let approx_bytes = tc.output_text.len().min(256 * 1024) + raw_path.len() + 256;
        let card = Arc::new(ParsedReadCard {
            raw_path,
            rel_path,
            dir_prefix,
            file_name,
            range_label: range_from_input.or(numbered_range),
            first_line_num,
            lines,
            approx_bytes,
        });

        let mut cache = self.read_card_cache.borrow_mut();
        let total_bytes: usize = cache.values().map(|(_, _, c)| c.approx_bytes).sum();
        if cache.len() >= 64 || total_bytes + approx_bytes > 8 * 1024 * 1024 {
            let drop_n = (cache.len() / 2).max(1);
            let drop_keys: Vec<String> = cache.keys().take(drop_n).cloned().collect();
            for k in drop_keys {
                cache.remove(&k);
            }
        }
        cache.insert(tc.call_id.clone(), (sig_len, sig_hash, Arc::clone(&card)));
        card
    }

    pub fn cached_flowchart_layout(
        &self,
        block_id: &str,
        nodes: &[term_core::DiagramNode],
        edges: &[term_core::DiagramEdge],
        groups: &[term_core::DiagramGroup],
        direction: DiagramDirection,
    ) -> Arc<FlowchartLayout> {
        let sig = nodes.len()
            .wrapping_mul(1009)
            .wrapping_add(edges.len().wrapping_mul(37))
            .wrapping_add(groups.len());
        let key = (block_id.to_string(), direction as u8);
        {
            let cache = self.flowchart_layout_cache.borrow();
            if let Some((c_sig, layout)) = cache.get(&key)
                && *c_sig == sig
            {
                return Arc::clone(layout);
            }
        }
        let computed = Arc::new(layout_flowchart(nodes, edges, groups, direction));
        let mut cache = self.flowchart_layout_cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(key, (sig, Arc::clone(&computed)));
        computed
    }

    pub fn cached_sequence_layout(
        &self,
        block_id: &str,
        participants: &[term_core::SequenceParticipant],
        messages: &[term_core::SequenceMessage],
    ) -> Arc<SequenceLayout> {
        let sig = participants
            .len()
            .wrapping_mul(1009)
            .wrapping_add(messages.len());
        {
            let cache = self.sequence_layout_cache.borrow();
            if let Some((c_sig, layout)) = cache.get(block_id)
                && *c_sig == sig
            {
                return Arc::clone(layout);
            }
        }
        let computed = Arc::new(layout_sequence(participants, messages));
        let mut cache = self.sequence_layout_cache.borrow_mut();
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(block_id.to_string(), (sig, Arc::clone(&computed)));
        computed
    }

    pub fn row_text_views_handle(
        &self,
    ) -> Rc<RefCell<HashMap<usize, Vec<Entity<TextViewState>>>>> {
        Rc::clone(&self.row_text_views)
    }

    pub fn begin_row_render(&self, row_idx: usize) {
        self.active_render_row.set(Some(row_idx));
        if let Some(views) = self.row_text_views.borrow_mut().get_mut(&row_idx) {
            views.clear();
        }
    }

    pub fn end_row_render(&self) {
        self.active_render_row.set(None);
    }

    pub fn cached_tool_chart(&self, key: &str, out: &str) -> Option<ChartSpec> {
        let len = out.len();
        let hash = fast_str_hash(out);
        {
            let cache = self.tool_chart_cache.borrow();
            if let Some((c_len, c_hash, spec)) = cache.get(key)
                && *c_len == len
                && *c_hash == hash
            {
                return spec.clone();
            }
        }
        let parsed = extract_chart_from_output(out);
        let mut cache = self.tool_chart_cache.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key.to_string(), (len, hash, parsed.clone()));
        parsed
    }

    pub fn cached_text_view(
        &self,
        key: &str,
        markdown: &str,
        cx: &mut Context<AgentPaneView>,
    ) -> Entity<TextViewState> {
        const MAX_TEXT_VIEW_CACHE: usize = 768;

        let len = markdown.len();
        let hash = fast_str_hash(markdown);

        // Clone handles out of a short-lived borrow so `text_view_cache` is NEVER
        // borrowed across `state.update`, `cx.new`, or `cx.observe`.
        let existing = {
            let cache = self.text_view_cache.borrow();
            cache.get(key).map(|entry| {
                (
                    entry.state.clone(),
                    entry.last_len == len && entry.last_hash == hash,
                    Rc::clone(&entry.was_parsing),
                    Rc::clone(&entry.last_rendered_len),
                )
            })
        };

        let state = if let Some((state, unchanged, was_parsing, last_rendered_len)) = existing {
            if !unchanged {
                state.update(cx, |tv, cx| {
                    tv.set_text(markdown, cx);
                });
                let (now_parsing, rendered_len) = {
                    let st = state.read(cx);
                    (st.is_parsing(), st.rendered_text().as_str().len())
                };
                was_parsing.set(now_parsing);
                last_rendered_len.set(rendered_len);
                if let Some(entry) = self.text_view_cache.borrow_mut().get_mut(key) {
                    entry.last_len = len;
                    entry.last_hash = hash;
                }
            }
            state
        } else {
            let state = cx.new(|cx| TextViewState::markdown(markdown, cx));
            let (init_parsing, init_rendered_len) = {
                let st = state.read(cx);
                (st.is_parsing(), st.rendered_text().as_str().len())
            };
            let was_parsing = Rc::new(Cell::new(init_parsing));
            let last_rendered_len = Rc::new(Cell::new(init_rendered_len));

            let obs_was_parsing = Rc::clone(&was_parsing);
            let obs_last_rendered_len = Rc::clone(&last_rendered_len);
            let obs_pending = Rc::clone(&self.pending_remeasure_keys);
            let obs_key = key.to_string();
            let obs_weak_pane = cx.weak_entity();

            let sub = cx.observe(&state, move |_this, tv, cx| {
                let (now_parsing, rendered_len) = {
                    let st = tv.read(cx);
                    (st.is_parsing(), st.rendered_text().as_str().len())
                };
                let prev_parsing = obs_was_parsing.replace(now_parsing);
                let prev_rendered_len = obs_last_rendered_len.replace(rendered_len);
                if (prev_parsing && !now_parsing)
                    || (!now_parsing && rendered_len != prev_rendered_len)
                {
                    obs_pending.borrow_mut().insert(obs_key.clone());
                    let weak_pane = obs_weak_pane.clone();
                    cx.defer(move |cx| {
                        let _ = weak_pane.update(cx, |this, cx| {
                            this.flush_pending_text_view_remeasures(cx);
                        });
                    });
                }
            });

            {
                let mut cache = self.text_view_cache.borrow_mut();
                if cache.len() >= MAX_TEXT_VIEW_CACHE {
                    let mut row_index = self.text_view_row_index.borrow_mut();
                    let mut row_views = self.row_text_views.borrow_mut();
                    if let Some(cur_row) = self.active_render_row.get() {
                        cache.retain(|k, _| {
                            row_index
                                .get(k)
                                .is_some_and(|&r| r.abs_diff(cur_row) <= 96)
                        });
                        row_index.retain(|k, _| cache.contains_key(k));
                        row_views.retain(|&r, _| r.abs_diff(cur_row) <= 96);
                    }
                    if cache.len() >= MAX_TEXT_VIEW_CACHE {
                        if let Some(cur_row) = self.active_render_row.get() {
                            cache.retain(|k, _| row_index.get(k).copied() == Some(cur_row));
                            row_index.retain(|_, &mut r| r == cur_row);
                            row_views.retain(|&r, _| r == cur_row);
                        } else {
                            cache.clear();
                            row_index.clear();
                            row_views.clear();
                        }
                    }
                }
                cache.insert(
                    key.to_string(),
                    CachedTextView {
                        state: state.clone(),
                        last_len: len,
                        last_hash: hash,
                        was_parsing,
                        last_rendered_len,
                        _sub: sub,
                    },
                );
            }
            state
        };

        if let Some(row_idx) = self.active_render_row.get() {
            self.row_text_views
                .borrow_mut()
                .entry(row_idx)
                .or_default()
                .push(state.clone());
            self.text_view_row_index
                .borrow_mut()
                .insert(key.to_string(), row_idx);
        }

        state
    }

    pub fn take_pending_remeasure_rows(&self) -> Vec<usize> {
        let keys: Vec<String> = {
            let mut pending = self.pending_remeasure_keys.borrow_mut();
            if pending.is_empty() {
                return Vec::new();
            }
            pending.drain().collect()
        };
        let row_index = self.text_view_row_index.borrow();
        let mut rows: Vec<usize> = keys
            .into_iter()
            .filter_map(|k| row_index.get(&k).copied())
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    pub fn item_ui_hash(&self, item_id: &str) -> u64 {
        if self.code_collapsed.is_empty()
            && self.output_collapsed.is_empty()
            && self.output_full.is_empty()
            && self.code_runs.is_empty()
            && self.chart_view_override.is_empty()
            && self.chart_hidden_series.is_empty()
            && self.chart_collapsed.is_empty()
            && self.diagram_direction_override.is_empty()
            && self.diagram_zoom.is_empty()
            && self.diagram_selected_node.is_empty()
            && self.diagram_show_source.is_empty()
            && self.diagram_collapsed.is_empty()
        {
            return 0;
        }
        let mut count = 0u64;
        let mut acc_xor = 0u64;
        let mut acc_sum = 0u64;
        let mut mix = |entry_hash: u64| {
            count += 1;
            acc_xor ^= entry_hash;
            acc_sum = acc_sum.wrapping_add(entry_hash);
        };

        for (k, v) in &self.code_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(1u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.output_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(2u8, k.as_str(), *v)));
            }
        }
        for k in &self.output_full {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(3u8, k.as_str())));
            }
        }
        for (k, run) in &self.code_runs {
            if key_belongs_to_item(k, item_id) {
                let status_tag = run.current_status() as u8;
                let output_len = run.output.lock().len();
                mix(deterministic_hash(&(4u8, k.as_str(), status_tag, output_len)));
            }
        }
        for (k, v) in &self.chart_view_override {
            if key_belongs_to_item(k, item_id) {
                let mode_tag = match v {
                    ChartViewMode::Kind(kind) => (0u8, *kind as u8),
                    ChartViewMode::Table => (1u8, 0u8),
                };
                mix(deterministic_hash(&(5u8, k.as_str(), mode_tag)));
            }
        }
        for (k, hidden) in &self.chart_hidden_series {
            if key_belongs_to_item(k, item_id) {
                let mut s_xor = 0u64;
                let mut s_sum = 0u64;
                for &idx in hidden {
                    let ih = deterministic_hash(&idx);
                    s_xor ^= ih;
                    s_sum = s_sum.wrapping_add(ih);
                }
                mix(deterministic_hash(&(
                    6u8,
                    k.as_str(),
                    hidden.len(),
                    s_xor,
                    s_sum,
                )));
            }
        }
        for (k, v) in &self.chart_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(7u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.diagram_direction_override {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(8u8, k.as_str(), *v as u8)));
            }
        }
        for (k, v) in &self.diagram_zoom {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(9u8, k.as_str(), v.to_bits())));
            }
        }
        for (k, v) in &self.diagram_selected_node {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(10u8, k.as_str(), v.as_str())));
            }
        }
        for (k, v) in &self.diagram_show_source {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(11u8, k.as_str(), *v)));
            }
        }
        for (k, v) in &self.diagram_collapsed {
            if key_belongs_to_item(k, item_id) {
                mix(deterministic_hash(&(12u8, k.as_str(), *v)));
            }
        }

        if count == 0 {
            0
        } else {
            deterministic_hash(&(count, acc_xor, acc_sum))
        }
    }

    pub fn clear_render_caches(&self) {
        self.parsed_md_cache.borrow_mut().clear();
        self.chunk_md_cache.borrow_mut().clear();
        self.flowchart_layout_cache.borrow_mut().clear();
        self.sequence_layout_cache.borrow_mut().clear();
        self.tool_chart_cache.borrow_mut().clear();
        self.grep_card_cache.borrow_mut().clear();
        self.read_card_cache.borrow_mut().clear();
        self.text_view_cache.borrow_mut().clear();
        self.row_text_views.borrow_mut().clear();
        self.text_view_row_index.borrow_mut().clear();
        self.pending_remeasure_keys.borrow_mut().clear();
        self.active_render_row.set(None);
    }

    pub fn clear_session_state(&mut self) {
        for run in self.code_runs.values() {
            run.stop();
        }
        self.code_runs.clear();
        self.code_collapsed.clear();
        self.output_collapsed.clear();
        self.output_full.clear();
        self.chart_view_override.clear();
        self.chart_hidden_series.clear();
        self.chart_collapsed.clear();
        self.diagram_direction_override.clear();
        self.diagram_zoom.clear();
        self.diagram_selected_node.clear();
        self.diagram_show_source.clear();
        self.diagram_collapsed.clear();
        self.saved_script_feedback.clear();
        self.clear_render_caches();
    }
    pub fn has_running_scripts(&self) -> bool {
        self.code_runs
            .values()
            .any(|r| r.current_status() == ScriptRunStatus::Running)
    }

    pub fn is_script_running(&self, block_id: &str) -> bool {
        self.code_runs
            .get(block_id)
            .is_some_and(|r| r.current_status() == ScriptRunStatus::Running)
    }

    pub fn is_code_collapsed(&self, block_id: &str, default_collapsed: bool) -> bool {
        self.code_collapsed
            .get(block_id)
            .copied()
            .unwrap_or(default_collapsed)
    }

    pub fn toggle_code_collapsed(&mut self, block_id: String, default_collapsed: bool) {
        let cur = self.is_code_collapsed(&block_id, default_collapsed);
        self.code_collapsed.insert(block_id, !cur);
    }

    pub fn is_output_collapsed(&self, block_id: &str, default_collapsed: bool) -> bool {
        self.output_collapsed
            .get(block_id)
            .copied()
            .unwrap_or(default_collapsed)
    }

    pub fn toggle_output_collapsed(&mut self, block_id: String, default_collapsed: bool) {
        let cur = self.is_output_collapsed(&block_id, default_collapsed);
        self.output_collapsed.insert(block_id, !cur);
    }

    pub fn start_script_run(
        &mut self,
        block_id: String,
        runner: ScriptRunner,
        code: String,
        cwd: PathBuf,
    ) {
        if let Some(prev) = self.code_runs.get(&block_id) {
            if prev.current_status() == ScriptRunStatus::Running {
                prev.stop();
            }
        }
        self.output_collapsed.insert(block_id.clone(), false);

        let status = Arc::new(Mutex::new(ScriptRunStatus::Running));
        let output = Arc::new(Mutex::new(String::new()));
        let exit_code = Arc::new(Mutex::new(None));
        let finished_ms = Arc::new(Mutex::new(None));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        let started_at = Instant::now();

        let run = InlineScriptRun {
            status: Arc::clone(&status),
            output: Arc::clone(&output),
            exit_code: Arc::clone(&exit_code),
            started_at,
            finished_ms: Arc::clone(&finished_ms),
            cancel_flag: Arc::clone(&cancel_flag),
            child_pid: Arc::clone(&child_pid),
        };
        self.code_runs.insert(block_id.clone(), run);

        thread::spawn(move || {
            let ext = runner.extension();
            let seq = NEXT_INLINE_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = std::env::temp_dir().join(format!(
                "termemu-inline-{}-{seq}.{ext}",
                std::process::id(),
            ));
            if let Err(err) = fs::write(&tmp_path, &code) {
                *output.lock() = format!("Failed to prepare script: {err}\n");
                *status.lock() = ScriptRunStatus::Failed;
                *finished_ms.lock() = Some(started_at.elapsed().as_millis() as u64);
                return;
            }

            let mut cmd = match runner {
                ScriptRunner::Python => {
                    let mut c = Command::new("python3");
                    c.arg("-u").arg(&tmp_path);
                    c
                }
                ScriptRunner::Shell => {
                    let mut c = Command::new("bash");
                    c.arg(&tmp_path);
                    c
                }
                ScriptRunner::JavaScript => {
                    let mut c = Command::new("node");
                    c.arg(&tmp_path);
                    c
                }
                ScriptRunner::TypeScript => {
                    let mut c = Command::new("bun");
                    c.arg("run").arg(&tmp_path);
                    c
                }
                ScriptRunner::Ruby => {
                    let mut c = Command::new("ruby");
                    c.arg(&tmp_path);
                    c
                }
            };
            cmd.current_dir(&cwd)
                .env("PYTHONUNBUFFERED", "1")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(err) => {
                    *output.lock() = format!("Failed to start {}: {err}\n", runner.run_label());
                    *status.lock() = ScriptRunStatus::Failed;
                    *finished_ms.lock() = Some(started_at.elapsed().as_millis() as u64);
                    let _ = fs::remove_file(&tmp_path);
                    return;
                }
            };

            *child_pid.lock() = Some(child.id());

            let out_stdout = Arc::clone(&output);
            let stdout_handle = child.stdout.take().map(|stdout| {
                thread::spawn(move || {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        let mut buf = out_stdout.lock();
                        if buf.len() < 256 * 1024 {
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                    }
                })
            });

            let out_stderr = Arc::clone(&output);
            let stderr_handle = child.stderr.take().map(|stderr| {
                thread::spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let mut buf = out_stderr.lock();
                        if buf.len() < 256 * 1024 {
                            buf.push_str(&line);
                            buf.push('\n');
                        }
                    }
                })
            });

            let wait_res = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            let _ = fs::remove_file(&tmp_path);
            *child_pid.lock() = None;

            let elapsed = started_at.elapsed().as_millis() as u64;
            *finished_ms.lock() = Some(elapsed);

            if cancel_flag.load(Ordering::SeqCst) {
                *status.lock() = ScriptRunStatus::Cancelled;
            } else {
                match wait_res {
                    Ok(st) => {
                        let code = st.code();
                        *exit_code.lock() = code;
                        *status.lock() = if st.success() {
                            ScriptRunStatus::Completed
                        } else {
                            ScriptRunStatus::Failed
                        };
                    }
                    Err(err) => {
                        output
                            .lock()
                            .push_str(&format!("\nProcess error: {err}\n"));
                        *status.lock() = ScriptRunStatus::Failed;
                    }
                }
            }
        });
    }

    pub fn stop_script_run(&mut self, block_id: &str) {
        if let Some(run) = self.code_runs.get(block_id) {
            run.stop();
        }
    }

    pub fn clear_script_run(&mut self, block_id: &str) {
        if let Some(run) = self.code_runs.remove(block_id) {
            if run.current_status() == ScriptRunStatus::Running {
                run.stop();
            }
        }
    }

    pub fn save_script_to_workspace(
        &mut self,
        block_id: &str,
        suggested_filename: &str,
        code: &str,
        cwd: &Path,
    ) -> Result<PathBuf, String> {
        let dir = cwd.join(".termemu").join("scripts");
        fs::create_dir_all(&dir).map_err(|e| format!("Could not create scripts folder: {e}"))?;
        let base_name = if suggested_filename.trim().is_empty() {
            "script.txt"
        } else {
            suggested_filename.trim()
        };
        let mut target = dir.join(base_name);
        if target.exists() {
            if let Ok(existing) = fs::read_to_string(&target) {
                if existing != code {
                    let stem = Path::new(base_name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("script");
                    let ext = Path::new(base_name)
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("txt");
                    for idx in 2..=99 {
                        let cand = dir.join(format!("{stem}_{idx}.{ext}"));
                        if !cand.exists() {
                            target = cand;
                            break;
                        }
                    }
                }
            }
        }
        fs::write(&target, code).map_err(|e| format!("Failed writing script: {e}"))?;
        self.saved_script_feedback
            .insert(block_id.to_string(), (target.clone(), Instant::now()));
        Ok(target)
    }

    pub fn is_recently_saved(&self, block_id: &str) -> Option<&PathBuf> {
        let (path, at) = self.saved_script_feedback.get(block_id)?;
        (at.elapsed().as_secs_f32() < 3.5).then_some(path)
    }
}

// ── Shared Visual Helpers ─────────────────────────────────────────────────────

fn card_surface_colors(tokens: &ThemeTokens, _cx: &gpui_kit::App) -> (Hsla, Hsla, Hsla) {
    let is_dark = tokens.is_dark;
    let card_bg = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.045).opacity(0.90)
    } else {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.55).opacity(0.94)
    };
    let header_bg = if is_dark {
        Hsla::white().opacity(0.038)
    } else {
        Hsla::black().opacity(0.032)
    };
    let border_c = if is_dark {
        tokens.border_subtle.opacity(0.95)
    } else {
        tokens.border_strong.opacity(0.75)
    };
    (card_bg, header_bg, border_c)
}

fn tool_pill_button(
    id: impl Into<SharedString>,
    icon: IconName,
    label: impl Into<SharedString>,
    active: bool,
    accent: Hsla,
    tokens: &ThemeTokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let is_dark = tokens.is_dark;
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.07)
    };
    let active_bg = accent.opacity(if is_dark { 0.22 } else { 0.16 });
    let fg = if active { accent } else { tokens.text_muted };
    let text_hover = tokens.text;
    let label_str: SharedString = label.into();
    let has_label = !label_str.is_empty();

    div()
        .id(id.into())
        .cursor_pointer()
        .h(px(22.0))
        .px(px(if has_label { 7.0 } else { 5.5 }))
        .rounded(px(6.0))
        .when(active, |d| d.bg(active_bg))
        .hover(move |s| s.bg(hover_bg).text_color(text_hover))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(10.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(Icon::new(icon).size(px(11.0)).text_color(fg))
        .when(has_label, |d| d.child(label_str))
}

fn language_accent(lang: &str, tokens: &ThemeTokens) -> Hsla {
    let pal = tokens.chart_palette();
    match lang.trim().to_ascii_lowercase().as_str() {
        "python" | "py" => pal[3],
        "bash" | "sh" | "zsh" | "shell" => pal[2],
        "javascript" | "js" | "typescript" | "ts" => pal[1],
        "rust" | "rs" => pal[5],
        "sql" | "json" | "yaml" | "toml" => pal[4],
        _ => pal[0],
    }
}

fn format_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        let secs = ms / 1_000;
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

fn strip_ansi(input: &str) -> Cow<'_, str> {
    if !input.as_bytes().contains(&0x1b) {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for nc in chars.by_ref() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

fn seamless_code_text_view(
    view: &AgentPaneView,
    id: impl Into<SharedString>,
    lang: &str,
    code: &str,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    // Cap lines at 4096 B and only syntax-highlight the initial 512-line window so `syntect`
    // never stalls on minified JSON or thousands of off-screen lines.
    let (head_code, tail_plain) = split_highlight_window(code, INITIAL_HIGHLIGHT_LINES);
    // Use 4 backticks if the code itself contains triple backticks so syntect parses cleanly
    let fence = if head_code.contains("```") {
        "````"
    } else {
        "```"
    };
    let md = format!("{fence}{lang}\n{head_code}\n{fence}");
    let id_str: SharedString = id.into();
    let tv_state = view.rich_ui_ref().cached_text_view(id_str.as_ref(), &md, cx);
    let mut cb_style = StyleRefinement::default();
    cb_style.background = Some(transparent_black().into());
    cb_style.padding.top = Some(px(0.0).into());
    cb_style.padding.bottom = Some(px(0.0).into());
    cb_style.padding.left = Some(px(0.0).into());
    cb_style.padding.right = Some(px(0.0).into());
    cb_style.border_widths.top = Some(px(0.0).into());
    cb_style.border_widths.bottom = Some(px(0.0).into());
    cb_style.border_widths.left = Some(px(0.0).into());
    cb_style.border_widths.right = Some(px(0.0).into());

    let mut tv_style = TextViewStyle::default();
    tv_style.highlight_theme = cx.theme().highlight_theme.clone();
    tv_style.code_block = cb_style;
    tv_style.is_dark = tokens.is_dark;

    div()
        .w_full()
        .font_family(tokens.ui_mono.clone())
        .text_size(px(11.6))
        .line_height(px(17.5))
        .text_color(tokens.text)
        .child(
            TextView::new(&tv_state)
                .style(tv_style)
                .selectable(true)
                .code_block_actions(|_, _, _| div()),
        )
        .when_some(tail_plain, |d, tail| {
            let tail_id = SharedString::from(format!("{}-tail", id_str.as_ref()));
            d.child(
                div()
                    .w_full()
                    .pt(px(2.0))
                    .text_color(tokens.text_muted)
                    .child(SelectableText::new(tail_id, tail).in_paint_order()),
            )
        })
        .into_any_element()
}

// ── Native Markdown Link Handling (Linear, GitHub, Workspace Files & URLs) ───

fn extract_link_line_number(raw: &str) -> Option<usize> {
    let trimmed = raw
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')'));
    if let Some((_, after)) = trimmed.split_once("#L") {
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<usize>()
            && n > 0
        {
            return Some(n);
        }
    }
    let without_scheme = trimmed
        .strip_prefix("termemu-file://")
        .or_else(|| trimmed.strip_prefix("file://"))
        .unwrap_or(trimmed);
    if let Some(idx) = without_scheme.rfind(':') {
        let suffix = &without_scheme[idx + 1..];
        let digits: String = suffix.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty()
            && suffix
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | ','))
            && let Ok(n) = digits.parse::<usize>()
            && n > 0
        {
            return Some(n);
        }
    }
    None
}

fn open_smart_link_target(
    raw_url: &str,
    cwd: &Path,
    weak_pane: &WeakEntity<AgentPaneView>,
    cx: &mut App,
) {
    let raw = raw_url.trim();
    if let Some(sha) = raw.strip_prefix("termemu-commit://") {
        let sha = sha.trim();
        if !sha.is_empty() {
            let sha_str = sha.to_string();
            let feedback_key = format!("sha-{sha_str}");
            let _ = weak_pane.update(cx, |this, cx| {
                this.copy_text_with_feedback_pub(feedback_key, sha_str, cx);
            });
        }
        return;
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        cx.open_url(raw);
        return;
    }
    if let Some(resolved) = resolve_workspace_path_smart(cwd, raw) {
        let line = extract_link_line_number(raw);
        let _ = weak_pane.update(cx, |_, cx| {
            if let Some(line) = line {
                cx.emit(AgentPaneEvent::OpenFileAtLine {
                    path: resolved,
                    line,
                });
            } else {
                cx.emit(AgentPaneEvent::OpenFile { path: resolved });
            }
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmartLinkKind {
    Linear,
    GitHub,
    Commit,
    Figma,
    Notion,
    Slack,
    Google,
    Localhost,
    Directory,
    File,
    Web,
}

impl SmartLinkKind {
    fn classify(url: &str, label: &str) -> Self {
        let lower_url = url.trim().to_ascii_lowercase();
        if lower_url.starts_with("termemu-commit://") {
            return Self::Commit;
        }
        if lower_url.starts_with("termemu-dir://") {
            return Self::Directory;
        }
        if lower_url.starts_with("termemu-file://") || lower_url.starts_with("file://") {
            return if label.trim_end().ends_with('/') {
                Self::Directory
            } else {
                Self::File
            };
        }
        if let Some(rest) = lower_url
            .strip_prefix("https://")
            .or_else(|| lower_url.strip_prefix("http://"))
        {
            let host = rest
                .split('/')
                .next()
                .unwrap_or("")
                .split(':')
                .next()
                .unwrap_or("");
            if host == "linear.app" || host.ends_with(".linear.app") {
                return Self::Linear;
            }
            if host == "github.com" || host.ends_with(".github.com") {
                return Self::GitHub;
            }
            if host == "figma.com" || host.ends_with(".figma.com") {
                return Self::Figma;
            }
            if host == "notion.so"
                || host.ends_with(".notion.so")
                || host == "notion.site"
                || host.ends_with(".notion.site")
            {
                return Self::Notion;
            }
            if host == "slack.com" || host.ends_with(".slack.com") {
                return Self::Slack;
            }
            if host == "google.com" || host.ends_with(".google.com") {
                return Self::Google;
            }
            if host == "localhost" || host == "127.0.0.1" || host == "[::1]" {
                return Self::Localhost;
            }
            return Self::Web;
        }
        if label.trim_end().ends_with('/') || lower_url.ends_with('/') {
            Self::Directory
        } else {
            Self::File
        }
    }

    fn color(self, plugin: &SmartLinkPlugin) -> Hsla {
        match self {
            Self::Linear => plugin.palette[4],
            Self::GitHub => plugin.info,
            Self::Commit => plugin.palette[1],
            Self::Figma => plugin.palette[5],
            Self::Notion => plugin.text_muted,
            Self::Slack => plugin.palette[4],
            Self::Google => plugin.info,
            Self::Localhost => plugin.success,
            Self::Directory => plugin.warning,
            Self::File => plugin.accent,
            Self::Web => mix_hsla(plugin.accent, plugin.info, 0.45),
        }
    }

    fn uses_mono(self) -> bool {
        matches!(
            self,
            Self::Linear
                | Self::GitHub
                | Self::Commit
                | Self::File
                | Self::Directory
                | Self::Localhost
        )
    }

    fn render_icon(self, label: &str, size_px: f32, color: Hsla) -> AnyElement {
        match self {
            Self::Linear => render_brand_svg_path("icons/link-linear.svg", size_px, color),
            Self::GitHub => render_brand_svg_path("icons/link-github.svg", size_px, color),
            Self::Commit => Icon::new(IconName::GitCommitHorizontal)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::Figma => render_brand_svg_path("icons/link-figma.svg", size_px, color),
            Self::Notion => render_brand_svg_path("icons/link-notion.svg", size_px, color),
            Self::Slack => render_brand_svg_path("icons/link-slack.svg", size_px, color),
            Self::Google => render_brand_svg_path("icons/provider-google.svg", size_px, color),
            Self::Localhost => Icon::new(IconName::Globe)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::Directory => Icon::new(IconName::Folder)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
            Self::File => {
                let lower = label.to_ascii_lowercase();
                let icon = if lower.ends_with(".md")
                    || lower.ends_with(".mdx")
                    || lower.ends_with(".txt")
                    || lower.ends_with(".pdf")
                {
                    IconName::FileText
                } else {
                    IconName::FileCode
                };
                Icon::new(icon)
                    .size(gpui_kit::px(size_px))
                    .text_color(color)
                    .flex_shrink_0()
                    .into_any_element()
            }
            Self::Web => Icon::new(IconName::ExternalLink)
                .size(gpui_kit::px(size_px))
                .text_color(color)
                .flex_shrink_0()
                .into_any_element(),
        }
    }
}

#[derive(Clone)]
struct SmartLinkData {
    label: String,
    url: String,
    kind: SmartLinkKind,
}

fn extract_mdast_plain_text(nodes: &[markdown_ast::Node], out: &mut String) {
    for n in nodes {
        match n {
            markdown_ast::Node::Text(t) => out.push_str(&t.value),
            markdown_ast::Node::InlineCode(c) => out.push_str(&c.value),
            markdown_ast::Node::Emphasis(e) => extract_mdast_plain_text(&e.children, out),
            markdown_ast::Node::Strong(s) => extract_mdast_plain_text(&s.children, out),
            markdown_ast::Node::Delete(d) => extract_mdast_plain_text(&d.children, out),
            _ => {}
        }
    }
}

struct SmartLinkPlugin {
    weak_pane: WeakEntity<AgentPaneView>,
    cwd: PathBuf,
    ui_mono: SharedString,
    is_dark: bool,
    accent: Hsla,
    info: Hsla,
    success: Hsla,
    warning: Hsla,
    text_muted: Hsla,
    palette: [Hsla; 6],
}

impl MarkdownPlugin for SmartLinkPlugin {
    fn name(&self) -> &str {
        "termemu-smart-link"
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        _cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else {
            return None;
        };
        let mut label = String::new();
        extract_mdast_plain_text(&link.children, &mut label);
        let trimmed = label.trim();
        let display = if trimmed.is_empty() {
            link.url
                .strip_prefix("https://")
                .or_else(|| link.url.strip_prefix("http://"))
                .unwrap_or(&link.url)
                .trim_end_matches('/')
                .to_string()
        } else {
            trimmed.to_string()
        };
        // Long prose links wrap better as native multi-line TextView links.
        if display.is_empty() || display.chars().count() > 64 {
            return None;
        }
        let kind = SmartLinkKind::classify(&link.url, &display);
        Some(
            MarkdownNode::new(
                "termemu-smart-link",
                SmartLinkData {
                    label: display.clone(),
                    url: link.url.clone(),
                    kind,
                },
            )
            .text(display),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<SmartLinkData>()?;
        let font_sz = f32::from(context.font_size()).clamp(10.5, 22.0);
        let text_font_sz = if data.kind.uses_mono() {
            (font_sz * 0.92).clamp(10.0, 20.0)
        } else {
            font_sz
        };
        let icon_sz = (font_sz * 0.84).clamp(10.5, 15.0);
        let inline_h = (font_sz * 1.24).clamp(16.0, 26.0);
        let base_col = data.kind.color(self);
        let text_col = if self.is_dark {
            mix_hsla(base_col, Hsla::white(), 0.10)
        } else {
            base_col
        };
        let hover_bg = base_col.opacity(if self.is_dark { 0.12 } else { 0.09 });

        let range = node.source_range();
        let link_id = SharedString::from(format!(
            "smart-link-{:x}-{}-{}",
            fast_str_hash(&data.url),
            range.as_ref().map_or(0, |r| r.start),
            range.as_ref().map_or(0, |r| r.end),
        ));
        let url_click = data.url.clone();
        let cwd_click = self.cwd.clone();
        let weak_click = self.weak_pane.clone();
        let mono_font = self.ui_mono.clone();

        // Borderless, box-free colored highlight + destination icon (subtle tint & underline on hover).
        // Deliberately omits `on_mouse_down(stop_propagation)` so drag-highlighting flows right across links.
        let link_el = div()
            .id(link_id)
            .h(gpui_kit::px(inline_h))
            .px(gpui_kit::px(2.0))
            .rounded(gpui_kit::px(4.0))
            .hover(move |s| s.bg(hover_bg).underline())
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(gpui_kit::px(3.0))
            .whitespace_nowrap()
            .on_click(move |_, _, cx| {
                open_smart_link_target(&url_click, &cwd_click, &weak_click, cx);
            })
            .child(data.kind.render_icon(&data.label, icon_sz, base_col))
            .child(
                div()
                    .when(data.kind.uses_mono(), |d| d.font_family(mono_font))
                    .text_size(gpui_kit::px(text_font_sz))
                    .line_height(gpui_kit::px(inline_h))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_col)
                    .child(data.label.clone()),
            );

        Some(InlineElement::new(link_el).with_baseline(gpui_kit::px(inline_h * 0.78)))
    }
}

/// Renders a Markdown `TextView` with borderless destination-colored highlight links + crisp
/// icons (Linear, GitHub, Figma, Notion, Slack, Google, workspace files & folders, web URLs).
pub fn render_smart_markdown_view(
    view: &AgentPaneView,
    id: SharedString,
    markdown: &str,
    use_stream_fade: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let cwd = view.cwd.clone();
    let weak_pane = cx.entity().downgrade();
    let state = view
        .rich_ui_ref()
        .cached_text_view(id.as_ref(), markdown, cx);
    let ext = view
        .rich_ui_ref()
        .cached_smart_link_extensions(&cwd, &weak_pane, tokens);
    TextView::new(&state)
        .selectable(true)
        .stream_fade(use_stream_fade)
        .markdown_extensions(ext)
        .on_link_click(move |url, _ev, _window, cx| {
            open_smart_link_target(url.as_ref(), &cwd, &weak_pane, cx);
        })
        .into_any_element()
}

/// Rewrites ATX headings outside fenced code blocks so CommonMark renders visible `#`
/// prefixes (e.g. `## Title` -> `## \#\# Title`), matching Console View typography.
#[cfg(test)]
fn inject_visible_heading_hashes(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 64);
    let mut active_fence: Option<(char, usize)> = None;

    for (idx, raw_line) in md.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let (line, has_cr) = match raw_line.strip_suffix('\r') {
            Some(stripped) => (stripped, true),
            None => (raw_line, false),
        };

        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        let after_indent = &line[leading_spaces..];

        if let Some((fence_ch, fence_len)) = active_fence {
            if leading_spaces <= 3 {
                let run = after_indent.chars().take_while(|&c| c == fence_ch).count();
                if run >= fence_len
                    && after_indent[run * fence_ch.len_utf8()..]
                        .chars()
                        .all(|c| c == ' ' || c == '\t')
                {
                    active_fence = None;
                }
            }
            out.push_str(raw_line);
            continue;
        }

        if leading_spaces <= 3 {
            let first_ch = after_indent.chars().next();
            if matches!(first_ch, Some('`' | '~')) {
                let fence_ch = first_ch.unwrap();
                let run = after_indent.chars().take_while(|&c| c == fence_ch).count();
                if run >= 3 {
                    let info = &after_indent[run..];
                    if fence_ch == '~' || !info.contains('`') {
                        active_fence = Some((fence_ch, run));
                        out.push_str(raw_line);
                        continue;
                    }
                }
            }

            let hash_count = after_indent.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hash_count) {
                let rest = &after_indent[hash_count..];
                if rest.starts_with(' ') || rest.starts_with('\t') {
                    let trimmed_rest = rest.trim_start_matches([' ', '\t']);
                    if !trimmed_rest.is_empty() && !trimmed_rest.starts_with("\\#") {
                        out.push_str(&line[..leading_spaces + hash_count]);
                        out.push(' ');
                        for _ in 0..hash_count {
                            out.push_str("\\#");
                        }
                        out.push_str(rest);
                        if has_cr {
                            out.push('\r');
                        }
                        continue;
                    }
                }
            }
        }

        out.push_str(raw_line);
    }

    out
}

// ── Rich Assistant Message Renderer ───────────────────────────────────────────

pub fn render_rich_markdown_body(
    view: &AgentPaneView,
    msg_id: &str,
    visible_text: &str,
    use_stream_fade: bool,
    font_sz: f32,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (use_mono, line_h, show_heading_hashes) = {
        let settings = &cx.global::<AppThemeState>().settings;
        (
            settings.agent_font_style.uses_mono(settings.agent_chat_style),
            font_sz * settings.agent_density.line_height(),
            settings.agent_show_heading_hashes,
        )
    };
    let segments = view.rich_ui_ref().cached_parse_rich_markdown_streaming(
        msg_id,
        visible_text,
        &view.cwd,
        show_heading_hashes,
        use_stream_fade,
    );
    if segments.is_empty() {
        return div().into_any_element();
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(segments.iter().enumerate().map(|(seg_idx, seg)| {
            let block_id = format!("{msg_id}-seg-{seg_idx}");
            match seg {
                RichMarkdownSegment::Markdown(md) => {
                    let tv_id = if show_heading_hashes {
                        SharedString::from(format!("md-{block_id}-h"))
                    } else {
                        SharedString::from(format!("md-{block_id}"))
                    };
                    div()
                        .w_full()
                        .when(use_mono, |d| d.font_family(tokens.ui_mono.clone()))
                        .text_size(px(font_sz))
                        .line_height(px(line_h))
                        .text_color(tokens.text)
                        .child(render_smart_markdown_view(
                            view,
                            tv_id,
                            md,
                            use_stream_fade,
                            tokens,
                            cx,
                        ))
                        .into_any_element()
                }
                RichMarkdownSegment::Chart(chart_block) => {
                    render_chart_block(view, &block_id, chart_block.clone(), tokens, cx)
                }
                RichMarkdownSegment::Diagram(diagram_block) => {
                    render_diagram_block(view, &block_id, diagram_block.clone(), tokens, cx)
                }
                RichMarkdownSegment::Code(code_spec) => {
                    render_code_script_card(view, &block_id, code_spec, None, tokens, cx)
                }
            }
        }))
        .into_any_element()
}

// ── Interactive Chart Card ────────────────────────────────────────────────────

fn render_chart_block(
    view: &AgentPaneView,
    block_id: &str,
    block: ChartBlock,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();

    match block {
        ChartBlock::Streaming {
            title_hint,
            kind_hint,
        } => {
            let label = title_hint.unwrap_or_else(|| {
                kind_hint
                    .map(|k| format!("Building {} chart…", k.label()))
                    .unwrap_or_else(|| "Building interactive chart…".to_string())
            });
            div()
                .id(SharedString::from(format!("chart-stream-{block_id}")))
                .w_full()
                .rounded(px(11.0))
                .bg(card_bg)
                .border_1()
                .border_color(border_c)
                .px(px(14.0))
                .py(px(14.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(render_working_ring(view.anim_phase_val(), 14.0, tokens))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child(label),
                )
                .into_any_element()
        }
        ChartBlock::Invalid { raw, error } => {
            // Fall back cleanly to a collapsible code card with an error hint
            let spec = CodeBlockSpec::from_fence("json title=\"Chart Spec\"", &raw, false);
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.8))
                        .text_color(pal[5])
                        .child(format!("Chart spec could not be plotted: {error}")),
                )
                .child(render_code_script_card(view, block_id, &spec, None, tokens, cx))
                .into_any_element()
        }
        ChartBlock::Ready { spec, raw } => {
            render_ready_chart_card(view, block_id, &spec, &raw, card_bg, header_bg, border_c, tokens, cx)
        }
    }
}

pub fn render_ready_chart_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &ChartSpec,
    _raw_json: &str,
    card_bg: Hsla,
    header_bg: Hsla,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let collapsed = rich.chart_collapsed.get(block_id).copied().unwrap_or(false);
    let active_mode = rich
        .chart_view_override
        .get(block_id)
        .copied()
        .unwrap_or(ChartViewMode::Kind(spec.kind));
    let hidden_series = rich
        .chart_hidden_series
        .get(block_id)
        .cloned()
        .unwrap_or_default();

    let title = spec
        .title
        .clone()
        .unwrap_or_else(|| format!("{} Chart", spec.kind.label()));
    let copy_key = format!("chart-csv-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let csv_payload = spec.to_csv();

    let bid_collapse = block_id.to_string();
    let bid_table = block_id.to_string();
    let bid_chart = block_id.to_string();
    let default_kind = spec.kind;

    div()
        .id(SharedString::from(format!("chart-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .bg(header_bg)
                .when(!collapsed, |d| d.border_b_1().border_color(border_c))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                // Left: chevron + icon + title
                .child(
                    div()
                        .id(SharedString::from(format!("chart-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this
                                .rich_ui_mut()
                                .chart_collapsed
                                .get(&bid_collapse)
                                .copied()
                                .unwrap_or(false);
                            this.rich_ui_mut()
                                .chart_collapsed
                                .insert(bid_collapse.clone(), !cur);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(
                            Icon::new(IconName::ChartColumn)
                                .size(px(12.5))
                                .text_color(pal[0]),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .when_some(spec.unit.clone(), |el, unit| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .bg(pal[0].opacity(0.14))
                                    .text_size(px(9.8))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pal[0])
                                    .child(unit),
                            )
                        }),
                )
                // Right: quiet Table/Chart toggle + CSV copy
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .child(
                            tool_pill_button(
                                format!("chart-mode-tbl-{block_id}"),
                                if active_mode == ChartViewMode::Table {
                                    IconName::ChartColumn
                                } else {
                                    IconName::Table
                                },
                                if active_mode == ChartViewMode::Table {
                                    "Chart"
                                } else {
                                    "Table"
                                },
                                active_mode == ChartViewMode::Table,
                                pal[1],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let next = if active_mode == ChartViewMode::Table {
                                    ChartViewMode::Kind(default_kind)
                                } else {
                                    ChartViewMode::Table
                                };
                                this.rich_ui_mut()
                                    .chart_view_override
                                    .insert(bid_table.clone(), next);
                                this.rich_ui_mut()
                                    .chart_collapsed
                                    .insert(bid_chart.clone(), false);
                                cx.notify();
                            })),
                        )
                        .child(
                            tool_pill_button(
                                format!("chart-copy-csv-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "CSV" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    csv_payload.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Body
        .when(!collapsed, |el| {
            let plots_multi_series = matches!(
                active_mode,
                ChartViewMode::Kind(ChartKind::Line | ChartKind::Area | ChartKind::Radar)
            );
            let show_series_legend = spec.series.len() > 1 && plots_multi_series;
            el.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .when_some(spec.subtitle.clone(), |d, sub| {
                        d.child(
                            div()
                                .text_size(px(11.2))
                                .text_color(tokens.text_muted)
                                .child(sub),
                        )
                    })
                    .when(show_series_legend, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(spec.series.iter().enumerate().map(|(si, ser)| {
                                    let is_hidden = hidden_series.contains(&si);
                                    let c = pal[si % pal.len()];
                                    let bid = block_id.to_string();
                                    let total_series = spec.series.len();
                                    div()
                                        .id(SharedString::from(format!(
                                            "chart-leg-{block_id}-{si}"
                                        )))
                                        .cursor_pointer()
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(6.0))
                                        .bg(if is_hidden {
                                            transparent_black()
                                        } else {
                                            c.opacity(0.14)
                                        })
                                        .border_1()
                                        .border_color(if is_hidden {
                                            border_c
                                        } else {
                                            c.opacity(0.45)
                                        })
                                        .opacity(if is_hidden { 0.45 } else { 1.0 })
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(10.5))
                                        .text_color(tokens.text)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let set = this
                                                .rich_ui_mut()
                                                .chart_hidden_series
                                                .entry(bid.clone())
                                                .or_default();
                                            if set.contains(&si) {
                                                set.remove(&si);
                                            } else if set.len() + 1 < total_series {
                                                set.insert(si);
                                            }
                                            cx.notify();
                                        }))
                                        .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(c))
                                        .child(ser.name.clone())
                                })),
                        )
                    })
                    .child(match active_mode {
                        ChartViewMode::Table => render_chart_table(spec, tokens, border_c),
                        ChartViewMode::Kind(kind) => render_chart_plot(
                            block_id,
                            spec,
                            kind,
                            &hidden_series,
                            tokens,
                            cx,
                        ),
                    }),
            )
        })
        .into_any_element()
}

#[derive(Clone)]
struct SinglePoint {
    label: SharedString,
    value: f64,
    color: Hsla,
}

#[derive(Clone)]
struct MultiPoint {
    label: SharedString,
    values: Vec<f64>,
}

#[derive(Clone)]
struct SankeyNodeDatum {
    label: SharedString,
    color: Hsla,
}

fn render_chart_plot(
    block_id: &str,
    spec: &ChartSpec,
    kind: ChartKind,
    hidden_series: &HashSet<usize>,
    tokens: &ThemeTokens,
    _cx: &gpui_kit::App,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let visible_indices: Vec<usize> = (0..spec.series.len())
        .filter(|i| !hidden_series.contains(i))
        .collect();
    let unit_clone = spec.unit.clone();
    let fmt_val = move |v: f64| -> SharedString {
        let base = format_compact_number(v);
        match unit_clone.as_deref().map(str::trim) {
            Some(u) if !u.is_empty() => {
                if u == "$" || u == "€" || u == "£" {
                    format!("{u}{base}").into()
                } else if u == "%" {
                    format!("{base}%").into()
                } else {
                    format!("{base} {u}").into()
                }
            }
            _ => base.into(),
        }
    };

    match kind {
        ChartKind::Sankey => {
            if spec.sankey_nodes.is_empty() || spec.sankey_links.is_empty() {
                return div()
                    .text_size(px(11.5))
                    .text_color(tokens.text_muted)
                    .child("No flow links to display.")
                    .into_any_element();
            }
            let nodes: Vec<SankeyNodeDatum> = spec
                .sankey_nodes
                .iter()
                .enumerate()
                .map(|(i, n)| SankeyNodeDatum {
                    label: SharedString::from(n.label.clone()),
                    color: pal[i % pal.len()],
                })
                .collect();
            let links: Vec<SankeyLink> = spec
                .sankey_links
                .iter()
                .map(|l| SankeyLink::new(l.source, l.target, l.value))
                .collect();
            let fmt = fmt_val.clone();
            div()
                .w_full()
                .h(px(240.0))
                .child(
                    SankeyChart::new(nodes, links)
                        .id(SharedString::from(format!("plt-sankey-{block_id}")))
                        .node_corner_radius(gpui_kit::px(3.0))
                        .node_color(|n| n.color)
                        .node_label(|n| n.label.clone())
                        .tooltip_name(|n| n.label.clone())
                        .tooltip_value(move |_, v| fmt(v))
                        .appear(false)
                        .interactive(true),
                )
                .into_any_element()
        }
        ChartKind::Bar | ChartKind::HorizontalBar => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let multi_color_bars = spec.series.len() == 1 && spec.labels.len() <= 8;
            let series_color = pal[active_si % pal.len()];
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| SinglePoint {
                    label: SharedString::from(lbl.clone()),
                    value: ser.values.get(i).copied().unwrap_or(0.0),
                    color: if multi_color_bars {
                        pal[i % pal.len()]
                    } else {
                        series_color
                    },
                })
                .collect();
            let horizontal = kind == ChartKind::HorizontalBar;
            let height_px = if horizontal {
                (rows.len() as f32 * 30.0 + 48.0).clamp(180.0, 320.0)
            } else {
                235.0
            };
            let fmt_t = fmt_val.clone();
            let fmt_axis = fmt_val.clone();
            let mut chart = BarChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-bar-{block_id}-{}-{active_si}",
                    if horizontal { "h" } else { "v" }
                )))
                .band(|d| d.label.clone())
                .value(|d| d.value)
                .fill(|d, _, _, _| d.color)
                .corner_radii(Corners::all(gpui_kit::px(4.0)))
                .value_axis(true)
                .value_tick_format(move |v| fmt_axis(v))
                .grid(true)
                .name(SharedString::from(ser.name.clone()))
                .tooltip_value(move |_, v| fmt_t(v))
                .appear(false)
                .interactive(true);
            if horizontal {
                chart = chart.alignment(BarAlignment::Left);
            }
            div().w_full().h(px(height_px)).child(chart).into_any_element()
        }
        ChartKind::Line if visible_indices.len() <= 1 => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let c = pal[active_si % pal.len()];
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| SinglePoint {
                    label: SharedString::from(lbl.clone()),
                    value: ser.values.get(i).copied().unwrap_or(0.0),
                    color: c,
                })
                .collect();
            let fmt_t = fmt_val.clone();
            div()
                .w_full()
                .h(px(235.0))
                .child(
                    LineChart::new(rows)
                        .id(SharedString::from(format!("plt-line-{block_id}-{active_si}")))
                        .x(|d| d.label.clone())
                        .y(|d| d.value)
                        .stroke(c)
                        .natural()
                        .dot()
                        .y_axis(true)
                        .grid(true)
                        .name(SharedString::from(ser.name.clone()))
                        .tooltip_value(move |_, v| fmt_t(v))
                        .appear(false)
                        .interactive(true),
                )
                .into_any_element()
        }
        ChartKind::Area | ChartKind::Line => {
            let is_line_only = kind == ChartKind::Line;
            let rows: Vec<MultiPoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| MultiPoint {
                    label: SharedString::from(lbl.clone()),
                    values: visible_indices
                        .iter()
                        .map(|&si| spec.series[si].values.get(i).copied().unwrap_or(0.0))
                        .collect(),
                })
                .collect();
            let fmt_t = fmt_val.clone();
            let mut chart = AreaChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-area-{block_id}-{}-{}",
                    if is_line_only { "l" } else { "a" },
                    visible_indices.len()
                )))
                .x(|d| d.label.clone())
                .y_axis(true)
                .grid(true)
                .tooltip_value(move |_, _, v| fmt_t(v))
                .appear(false)
                .interactive(true);

            for (pos, &si) in visible_indices.iter().enumerate() {
                let c = pal[si % pal.len()];
                let fill_bg = if is_line_only {
                    transparent_black().into()
                } else {
                    linear_gradient(
                        0.0,
                        linear_color_stop(c.opacity(0.30), 0.0),
                        linear_color_stop(c.opacity(0.02), 1.0),
                    )
                };
                chart = chart
                    .y(move |d: &MultiPoint| d.values.get(pos).copied().unwrap_or(0.0))
                    .stroke(c)
                    .fill(fill_bg)
                    .natural()
                    .name(SharedString::from(spec.series[si].name.clone()));
            }
            div().w_full().h(px(235.0)).child(chart).into_any_element()
        }
        ChartKind::Pie | ChartKind::Donut => {
            let active_si = visible_indices.first().copied().unwrap_or(0);
            let Some(ser) = spec.series.get(active_si) else {
                return div().into_any_element();
            };
            let rows: Vec<SinglePoint> = spec
                .labels
                .iter()
                .enumerate()
                .filter_map(|(i, lbl)| {
                    let v = ser.values.get(i).copied().unwrap_or(0.0);
                    (v > 0.0).then(|| SinglePoint {
                        label: SharedString::from(lbl.clone()),
                        value: v,
                        color: pal[i % pal.len()],
                    })
                })
                .collect();
            let is_donut = kind == ChartKind::Donut;
            let fmt_t = fmt_val.clone();
            let mut chart = PieChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-pie-{block_id}-{}",
                    if is_donut { "d" } else { "p" }
                )))
                .value(|d| d.value as f32)
                .color(|d| d.color)
                .pad_angle(0.025)
                .label(|d| d.label.clone())
                .label_color(tokens.text_muted)
                .tooltip_name(|d| d.label.clone())
                .tooltip_value(move |_, v, share| {
                    format!("{} ({:.0}%)", fmt_t(v as f64), share * 100.0).into()
                })
                .appear(false)
                .interactive(true);
            if is_donut {
                chart = chart.inner_radius_ratio(0.56);
            }
            div().w_full().h(px(240.0)).child(chart).into_any_element()
        }
        ChartKind::Radar => {
            let rows: Vec<MultiPoint> = spec
                .labels
                .iter()
                .enumerate()
                .map(|(i, lbl)| MultiPoint {
                    label: SharedString::from(lbl.clone()),
                    values: visible_indices
                        .iter()
                        .map(|&si| spec.series[si].values.get(i).copied().unwrap_or(0.0))
                        .collect(),
                })
                .collect();
            let fmt_t = fmt_val.clone();
            let mut chart = RadarChart::new(rows)
                .id(SharedString::from(format!(
                    "plt-radar-{block_id}-{}",
                    visible_indices.len()
                )))
                .label(|d| d.label.clone())
                .label_color(tokens.text_muted)
                .grid(true)
                .dot()
                .tooltip_value(move |_, _, v| fmt_t(v))
                .appear(false)
                .interactive(true);
            for (pos, &si) in visible_indices.iter().enumerate() {
                let c = pal[si % pal.len()];
                chart = chart
                    .value(move |d: &MultiPoint| d.values.get(pos).copied().unwrap_or(0.0))
                    .stroke(c)
                    .fill(c.opacity(0.22))
                    .name(SharedString::from(spec.series[si].name.clone()));
            }
            div().w_full().h(px(250.0)).child(chart).into_any_element()
        }
    }
}

fn render_chart_table(spec: &ChartSpec, tokens: &ThemeTokens, border_c: Hsla) -> AnyElement {
    let is_dark = tokens.is_dark;
    let row_hover = if is_dark {
        Hsla::white().opacity(0.04)
    } else {
        Hsla::black().opacity(0.035)
    };
    let pal = tokens.chart_palette();

    if spec.kind == ChartKind::Sankey && !spec.sankey_links.is_empty() {
        return div()
            .w_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(border_c)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(row_hover)
                    .border_b_1()
                    .border_color(border_c)
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tokens.text_muted)
                    .child(div().flex_1().child("Source"))
                    .child(div().flex_1().child("Target"))
                    .child(div().w(px(90.0)).text_right().child("Value")),
            )
            .children(spec.sankey_links.iter().enumerate().map(|(i, l)| {
                let s = spec
                    .sankey_nodes
                    .get(l.source)
                    .map(|n| n.label.clone())
                    .unwrap_or_default();
                let t = spec
                    .sankey_nodes
                    .get(l.target)
                    .map(|n| n.label.clone())
                    .unwrap_or_default();
                div()
                    .px(px(10.0))
                    .py(px(5.5))
                    .when(i > 0, |d| d.border_t_1().border_color(border_c.opacity(0.6)))
                    .hover(move |st| st.bg(row_hover))
                    .flex()
                    .items_center()
                    .text_size(px(11.3))
                    .text_color(tokens.text)
                    .child(div().flex_1().min_w_0().truncate().child(s))
                    .child(div().flex_1().min_w_0().truncate().child(t))
                    .child(
                        div()
                            .w(px(90.0))
                            .font_family(tokens.ui_mono.clone())
                            .text_right()
                            .child(spec.format_value(l.value)),
                    )
            }))
            .into_any_element();
    }

    let x_hdr = spec.x_label.as_deref().unwrap_or("Category").to_string();
    div()
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .bg(row_hover)
                .border_b_1()
                .border_color(border_c)
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens.text_muted)
                .child(div().flex_1().min_w_0().truncate().child(x_hdr))
                .children(spec.series.iter().enumerate().map(|(si, ser)| {
                    div()
                        .w(px(96.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded_full()
                                .bg(pal[si % pal.len()]),
                        )
                        .child(ser.name.clone())
                })),
        )
        .children(spec.labels.iter().enumerate().map(|(ri, lbl)| {
            div()
                .px(px(10.0))
                .py(px(5.5))
                .when(ri > 0, |d| d.border_t_1().border_color(border_c.opacity(0.6)))
                .hover(move |st| st.bg(row_hover))
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(11.3))
                .text_color(tokens.text)
                .child(div().flex_1().min_w_0().truncate().child(lbl.clone()))
                .children(spec.series.iter().map(|ser| {
                    let v = ser.values.get(ri).copied().unwrap_or(0.0);
                    div()
                        .w(px(96.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_right()
                        .text_color(tokens.text_muted)
                        .child(spec.format_value(v))
                }))
        }))
        .into_any_element()
}

// ── Interactive Diagram Card ──────────────────────────────────────────────────

fn render_diagram_block(
    view: &AgentPaneView,
    block_id: &str,
    block: DiagramBlock,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();

    match block {
        DiagramBlock::Streaming { kind_hint } => div()
            .id(SharedString::from(format!("diag-stream-{block_id}")))
            .w_full()
            .rounded(px(11.0))
            .bg(card_bg)
            .border_1()
            .border_color(border_c)
            .px(px(14.0))
            .py(px(14.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(render_working_ring(view.anim_phase_val(), 14.0, tokens))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_muted)
                    .child(format!("Drawing {} diagram…", kind_hint.label())),
            )
            .into_any_element(),
        DiagramBlock::Invalid { raw, error } => {
            let spec = CodeBlockSpec::from_fence("mermaid title=\"Diagram\"", &raw, false);
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(10.8))
                        .text_color(pal[5])
                        .child(format!("Diagram preview unavailable: {error}")),
                )
                .child(render_code_script_card(view, block_id, &spec, None, tokens, cx))
                .into_any_element()
        }
        DiagramBlock::Ready { spec, raw } => {
            render_ready_diagram_card(view, block_id, &spec, &raw, card_bg, header_bg, border_c, tokens, cx)
        }
    }
}

fn render_ready_diagram_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &DiagramSpec,
    raw_source: &str,
    card_bg: Hsla,
    header_bg: Hsla,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let collapsed = rich.diagram_collapsed.get(block_id).copied().unwrap_or(false);
    let show_source = rich.diagram_show_source.get(block_id).copied().unwrap_or(false);
    let zoom = rich
        .diagram_zoom
        .get(block_id)
        .copied()
        .unwrap_or(1.0)
        .clamp(0.65, 1.5);
    let selected_node = rich.diagram_selected_node.get(block_id).cloned();

    let title = spec
        .title()
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} Diagram", spec.kind().label()));
    let summary_badge = spec.summary_badge();

    let copy_key = format!("diag-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let raw_for_copy = raw_source.to_string();

    let is_flowchart = spec.kind() == DiagramKind::Flowchart;
    let effective_dir = match spec {
        DiagramSpec::Flowchart { direction, .. } => rich
            .diagram_direction_override
            .get(block_id)
            .copied()
            .unwrap_or(*direction),
        DiagramSpec::Sequence { .. } => DiagramDirection::LeftRight,
    };

    let bid_col = block_id.to_string();
    let bid_dir = block_id.to_string();
    let bid_zin = block_id.to_string();
    let bid_zout = block_id.to_string();
    let bid_zrst = block_id.to_string();
    let bid_src = block_id.to_string();

    div()
        .id(SharedString::from(format!("diag-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(border_c)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(7.0))
                .bg(header_bg)
                .when(!collapsed, |d| d.border_b_1().border_color(border_c))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .id(SharedString::from(format!("diag-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = this
                                .rich_ui_mut()
                                .diagram_collapsed
                                .get(&bid_col)
                                .copied()
                                .unwrap_or(false);
                            this.rich_ui_mut()
                                .diagram_collapsed
                                .insert(bid_col.clone(), !cur);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(Icon::new(IconName::Workflow).size(px(12.5)).text_color(pal[1]))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .text_color(tokens.text_faint)
                                .child(summary_badge),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .when(is_flowchart && !show_source, |el| {
                            let next_dir = effective_dir.toggled_axis();
                            el.child(
                                tool_pill_button(
                                    format!("diag-dir-{block_id}"),
                                    IconName::ArrowRightLeft,
                                    effective_dir.short_label(),
                                    false,
                                    pal[1],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new("Switch diagram direction (TD ↔ LR)").build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut()
                                        .diagram_direction_override
                                        .insert(bid_dir.clone(), next_dir);
                                    cx.notify();
                                })),
                            )
                        })
                        .when(!show_source, |el| {
                            el.child(
                                tool_pill_button(
                                    format!("diag-zout-{block_id}"),
                                    IconName::Minus,
                                    "",
                                    false,
                                    tokens.accent,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let z = this
                                        .rich_ui_mut()
                                        .diagram_zoom
                                        .get(&bid_zout)
                                        .copied()
                                        .unwrap_or(1.0);
                                    this.rich_ui_mut()
                                        .diagram_zoom
                                        .insert(bid_zout.clone(), (z - 0.15).clamp(0.65, 1.5));
                                    cx.notify();
                                })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("diag-zrst-{block_id}")))
                                    .cursor_pointer()
                                    .px(px(4.5))
                                    .text_size(px(10.0))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_color(tokens.text_faint)
                                    .hover(|s| s.text_color(tokens.text))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut()
                                            .diagram_zoom
                                            .insert(bid_zrst.clone(), 1.0);
                                        cx.notify();
                                    }))
                                    .child(format!("{}%", (zoom * 100.0).round() as i32)),
                            )
                            .child(
                                tool_pill_button(
                                    format!("diag-zin-{block_id}"),
                                    IconName::Plus,
                                    "",
                                    false,
                                    tokens.accent,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let z = this
                                        .rich_ui_mut()
                                        .diagram_zoom
                                        .get(&bid_zin)
                                        .copied()
                                        .unwrap_or(1.0);
                                    this.rich_ui_mut()
                                        .diagram_zoom
                                        .insert(bid_zin.clone(), (z + 0.15).clamp(0.65, 1.5));
                                    cx.notify();
                                })),
                            )
                        })
                        .child(
                            tool_pill_button(
                                format!("diag-src-{block_id}"),
                                IconName::SquareCode,
                                "Source",
                                show_source,
                                pal[4],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let cur = this
                                    .rich_ui_mut()
                                    .diagram_show_source
                                    .get(&bid_src)
                                    .copied()
                                    .unwrap_or(false);
                                this.rich_ui_mut()
                                    .diagram_show_source
                                    .insert(bid_src.clone(), !cur);
                                this.rich_ui_mut()
                                    .diagram_collapsed
                                    .insert(bid_src.clone(), false);
                                cx.notify();
                            })),
                        )
                        .child(
                            tool_pill_button(
                                format!("diag-copy-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "Copy" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    raw_for_copy.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        )
        // Body
        .when(!collapsed, |el| {
            if show_source {
                el.child(
                    div()
                        .id(SharedString::from(format!("diag-src-body-{block_id}")))
                        .w_full()
                        .overflow_hidden()
                        .p(px(12.0))
                        .child(seamless_code_text_view(
                            view,
                            format!("diag-src-tv-{block_id}"),
                            "mermaid",
                            raw_source,
                            tokens,
                            cx,
                        )),
                )
            } else {
                match spec {
                    DiagramSpec::Flowchart {
                        nodes,
                        edges,
                        groups,
                        ..
                    } => el.child(render_interactive_flowchart(
                        view,
                        block_id,
                        nodes,
                        edges,
                        groups,
                        effective_dir,
                        zoom,
                        selected_node.as_deref(),
                        border_c,
                        tokens,
                        cx,
                    )),
                    DiagramSpec::Sequence {
                        participants,
                        messages,
                        ..
                    } => el.child(render_interactive_sequence(
                        view,
                        block_id,
                        participants,
                        messages,
                        zoom,
                        tokens,
                    )),
                }
            }
        })
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_interactive_flowchart(
    view: &AgentPaneView,
    block_id: &str,
    nodes: &[term_core::DiagramNode],
    edges: &[term_core::DiagramEdge],
    groups: &[term_core::DiagramGroup],
    direction: DiagramDirection,
    zoom: f32,
    selected_node_id: Option<&str>,
    border_c: Hsla,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let layout = view
        .rich_ui_ref()
        .cached_flowchart_layout(block_id, nodes, edges, groups, direction);
    let pal = tokens.chart_palette();
    let is_dark = tokens.is_dark;
    let cw = (layout.width * zoom).max(260.0);
    let ch = (layout.height * zoom).max(150.0);

    // Compute connected neighborhood when a node is selected
    let mut connected_nodes: HashSet<String> = HashSet::new();
    let mut incoming_labels: Vec<String> = Vec::new();
    let mut outgoing_labels: Vec<String> = Vec::new();
    if let Some(sel) = selected_node_id {
        connected_nodes.insert(sel.to_string());
        for e in &layout.edges {
            if e.from == sel {
                connected_nodes.insert(e.to.clone());
                let target_lbl = layout
                    .nodes
                    .iter()
                    .find(|n| n.id == e.to)
                    .map(|n| n.label.replace('\n', " "))
                    .unwrap_or_else(|| e.to.clone());
                outgoing_labels.push(target_lbl);
            }
            if e.to == sel {
                connected_nodes.insert(e.from.clone());
                let src_lbl = layout
                    .nodes
                    .iter()
                    .find(|n| n.id == e.from)
                    .map(|n| n.label.replace('\n', " "))
                    .unwrap_or_else(|| e.from.clone());
                incoming_labels.push(src_lbl);
            }
        }
    }

    // Clone data for GPU canvas edge/group painting
    let edges_paint = layout.edges.clone();
    let groups_paint = layout.groups.clone();
    let sel_paint = selected_node_id.map(str::to_string);
    let edge_base = if is_dark {
        tokens.text_faint.opacity(0.72)
    } else {
        tokens.text_faint.opacity(0.85)
    };
    let edge_hi = tokens.accent;

    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            // `bounds.origin` is already in raw window pixels; apply `app_zoom` ONLY to
            // local diagram coordinates (`scale = zoom * app_zoom`), never to `ox`/`oy`.
            let app_z = crate::theme::app_zoom();
            let scale = zoom * app_z;
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            // 1. Subgraph containers
            for grp in &groups_paint {
                let c = pal[grp.color_index % pal.len()];
                let gx = ox + grp.x * scale;
                let gy = oy + grp.y * scale;
                let gw = grp.width * scale;
                let gh = grp.height * scale;
                window.paint_quad(quad(
                    Bounds::new(
                        point(gpui_kit::px(gx), gpui_kit::px(gy)),
                        size(gpui_kit::px(gw), gpui_kit::px(gh)),
                    ),
                    Corners::all(gpui_kit::px(10.0 * scale)),
                    c.opacity(if is_dark { 0.065 } else { 0.055 }),
                    Edges::all(gpui_kit::px(1.0 * app_z)),
                    c.opacity(0.32),
                    BorderStyle::Dashed,
                ));
            }

            // 2. Edges & Arrowheads
            let arrow_sz = 7.0 * scale;
            for e in &edges_paint {
                if e.points.len() < 2 {
                    continue;
                }
                let is_connected = sel_paint
                    .as_deref()
                    .is_some_and(|s| e.from == s || e.to == s);
                let is_dimmed = sel_paint.is_some() && !is_connected;
                let stroke_c = if is_connected {
                    edge_hi
                } else if is_dimmed {
                    edge_base.opacity(0.24)
                } else {
                    edge_base
                };
                let stroke_w = match e.style {
                    DiagramEdgeStyle::Thick => 2.5,
                    _ => {
                        if is_connected {
                            2.1
                        } else {
                            1.5
                        }
                    }
                } * app_z;

                let pts: Vec<Point<Pixels>> = e
                    .points
                    .iter()
                    .map(|&(x, y)| canvas_window_point(ox, oy, x, y, scale))
                    .collect();

                // Pull stroke endpoint back into the arrowhead base so the tip stays crisp.
                let mut stroke_pts = pts.clone();
                let n = stroke_pts.len();
                stroke_pts[n - 1] =
                    retract_point_along(stroke_pts[n - 2], stroke_pts[n - 1], arrow_sz * 0.72);
                if e.bidirectional {
                    stroke_pts[0] =
                        retract_point_along(stroke_pts[1], stroke_pts[0], arrow_sz * 0.72);
                }

                if e.style == DiagramEdgeStyle::Dashed {
                    paint_dashed_curve(&stroke_pts, stroke_w, stroke_c, window);
                } else {
                    let mut pb = PathBuilder::stroke(gpui_kit::px(stroke_w));
                    pb.move_to(stroke_pts[0]);
                    if stroke_pts.len() == 4 {
                        pb.cubic_bezier_to(stroke_pts[3], stroke_pts[1], stroke_pts[2]);
                    } else {
                        for p in &stroke_pts[1..] {
                            pb.line_to(*p);
                        }
                    }
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, stroke_c);
                    }
                }

                // Arrowhead at target
                paint_arrowhead(pts[n - 2], pts[n - 1], arrow_sz, stroke_c, window);
                if e.bidirectional {
                    paint_arrowhead(pts[1], pts[0], arrow_sz, stroke_c, window);
                }
            }
        },
    )
    .absolute()
    .size_full();

    let node_bg_base = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.055)
    } else {
        Hsla::white().opacity(0.92)
    };

    let selected_info = selected_node_id.and_then(|sid| {
        layout
            .nodes
            .iter()
            .find(|n| n.id == sid)
            .map(|n| (n.id.clone(), n.label.replace('\n', " ")))
    });
    let inspector_file = selected_info
        .as_ref()
        .and_then(|(_, lbl)| find_workspace_path_in_label(&view.cwd, lbl));
    let bid_clear = block_id.to_string();

    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("diag-scroll-{block_id}")))
                .w_full()
                .overflow_x_scroll()
                .child(
                    div()
                        .relative()
                        .w(px(cw))
                        .h(px(ch))
                        .mx_auto()
                        .child(canvas_el)
                        // Group title pills
                        .children(layout.groups.iter().map(|grp| {
                            let c = pal[grp.color_index % pal.len()];
                            div()
                                .absolute()
                                .left(px((grp.x + 10.0) * zoom))
                                .top(px((grp.y + 5.0) * zoom))
                                .text_size(px((10.0 * zoom).clamp(8.5, 13.0)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.opacity(0.9))
                                .child(grp.label.clone())
                        }))
                        // Edge labels
                        .children(layout.edges.iter().enumerate().filter_map(|(ei, e)| {
                            let (Some(lbl), Some((lx, ly))) = (&e.label, e.label_pos) else {
                                return None;
                            };
                            let is_conn = selected_node_id
                                .is_some_and(|s| e.from == s || e.to == s);
                            let dimmed = selected_node_id.is_some() && !is_conn;
                            let est_w = (lbl.chars().count() as f32 * 5.8 + 12.0).clamp(36.0, 128.0);
                            Some(
                                div()
                                    .id(SharedString::from(format!(
                                        "diag-elbl-{block_id}-{ei}"
                                    )))
                                    .absolute()
                                    .left(px((lx - est_w * 0.5) * zoom))
                                    .top(px((ly - 9.0) * zoom))
                                    .max_w(px(132.0 * zoom))
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(node_bg_base.opacity(0.95))
                                    .border_1()
                                    .border_color(if is_conn {
                                        tokens.accent.opacity(0.55)
                                    } else {
                                        border_c
                                    })
                                    .opacity(if dimmed { 0.32 } else { 1.0 })
                                    .text_size(px((9.5 * zoom).clamp(8.0, 12.0)))
                                    .text_color(if is_conn {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .truncate()
                                    .child(lbl.clone()),
                            )
                        }))
                        // Interactive Nodes
                        .children(layout.nodes.iter().map(|node| {
                            let c = pal[node.color_index % pal.len()];
                            let is_selected = selected_node_id == Some(node.id.as_str());
                            let is_neighbor = connected_nodes.contains(&node.id);
                            let dimmed = selected_node_id.is_some() && !is_neighbor;
                            let radius = match node.shape {
                                DiagramNodeShape::Rect => 4.0,
                                DiagramNodeShape::Stadium | DiagramNodeShape::Circle => {
                                    node.height * 0.5
                                }
                                DiagramNodeShape::Diamond => 12.0,
                                _ => 8.0,
                            };
                            let bid = block_id.to_string();
                            let nid = node.id.clone();

                            div()
                                .id(SharedString::from(format!(
                                    "diag-node-{block_id}-{}",
                                    node.id
                                )))
                                .cursor_pointer()
                                .absolute()
                                .left(px(node.x * zoom))
                                .top(px(node.y * zoom))
                                .w(px(node.width * zoom))
                                .h(px(node.height * zoom))
                                .px(px(8.0 * zoom))
                                .rounded(px(radius * zoom))
                                .bg(if is_selected {
                                    mix_hsla(node_bg_base, c, 0.24)
                                } else {
                                    mix_hsla(node_bg_base, c, if is_dark { 0.08 } else { 0.06 })
                                })
                                .border_1()
                                .border_color(if is_selected {
                                    c
                                } else {
                                    c.opacity(if is_dark { 0.45 } else { 0.55 })
                                })
                                .when(node.shape == DiagramNodeShape::Database, |d| {
                                    d.border_t_2().border_b_2()
                                })
                                .when(node.shape == DiagramNodeShape::Subroutine, |d| {
                                    d.border_l_2().border_r_2()
                                })
                                .opacity(if dimmed { 0.36 } else { 1.0 })
                                .hover(move |s| s.border_color(c))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_center()
                                .text_size(px((11.2 * zoom).clamp(9.0, 14.0)))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(tokens.text)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let sel_map = &mut this.rich_ui_mut().diagram_selected_node;
                                    if sel_map.get(&bid).map(String::as_str) == Some(nid.as_str()) {
                                        sel_map.remove(&bid);
                                    } else {
                                        sel_map.insert(bid.clone(), nid.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(1.5 * zoom))
                                        .children(node.label.lines().map(|line| {
                                            div()
                                                .w_full()
                                                .text_center()
                                                .line_height(px(15.0 * zoom))
                                                .child(line.to_string())
                                        })),
                                )
                        })),
                ),
        )
        // Interactive Node Inspector bar (when a node is clicked)
        .when_some(selected_info, |el, (_nid, lbl)| {
            el.child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(7.0))
                    .border_t_1()
                    .border_color(border_c)
                    .bg(if is_dark {
                        Hsla::white().opacity(0.025)
                    } else {
                        Hsla::black().opacity(0.025)
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(10.8))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(lbl),
                            )
                            .when(!incoming_labels.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_color(tokens.text_muted)
                                        .child(format!("← {}", incoming_labels.join(", "))),
                                )
                            })
                            .when(!outgoing_labels.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_color(tokens.text_muted)
                                        .child(format!("→ {}", outgoing_labels.join(", "))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when_some(inspector_file, |r, path| {
                                r.child(
                                    tool_pill_button(
                                        format!("diag-open-file-{block_id}"),
                                        IconName::ExternalLink,
                                        "Open File",
                                        true,
                                        tokens.accent,
                                        tokens,
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(AgentPaneEvent::OpenFile { path: path.clone() });
                                    })),
                                )
                            })
                            .child(
                                tool_pill_button(
                                    format!("diag-clear-sel-{block_id}"),
                                    IconName::X,
                                    "",
                                    false,
                                    tokens.text_muted,
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut().diagram_selected_node.remove(&bid_clear);
                                    cx.notify();
                                })),
                            ),
                    ),
            )
        })
        .into_any_element()
}

fn render_interactive_sequence(
    view: &AgentPaneView,
    block_id: &str,
    participants: &[term_core::SequenceParticipant],
    messages: &[term_core::SequenceMessage],
    zoom: f32,
    tokens: &ThemeTokens,
) -> AnyElement {
    let layout = view
        .rich_ui_ref()
        .cached_sequence_layout(block_id, participants, messages);
    let pal = tokens.chart_palette();
    let is_dark = tokens.is_dark;
    let cw = (layout.width * zoom).max(280.0);
    let ch = (layout.height * zoom).max(160.0);

    let cols_paint = layout.columns.clone();
    let msgs_paint = layout.messages.clone();
    let lifeline_top = layout.lifeline_top;
    let lifeline_bottom = layout.lifeline_bottom;
    let line_c = tokens.text_faint.opacity(0.45);
    let arrow_c = tokens.accent;

    let canvas_el = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let app_z = crate::theme::app_zoom();
            let scale = zoom * app_z;
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();

            // Dashed lifelines
            for col in &cols_paint {
                let p0 = canvas_window_point(ox, oy, col.center_x, lifeline_top, scale);
                let p1 = canvas_window_point(ox, oy, col.center_x, lifeline_bottom, scale);
                paint_dashed_segment(p0, p1, 1.2 * app_z, line_c, window);
            }

            // Messages
            let arrow_sz = 6.5 * scale;
            for m in &msgs_paint {
                let c = pal[m.from_idx % pal.len()];
                if m.is_self {
                    let loop_x = m.from_x + 36.0;
                    let y2 = m.y + 18.0;
                    let pts = [
                        canvas_window_point(ox, oy, m.from_x, m.y, scale),
                        canvas_window_point(ox, oy, loop_x, m.y, scale),
                        canvas_window_point(ox, oy, loop_x, y2, scale),
                        canvas_window_point(ox, oy, m.from_x, y2, scale),
                    ];
                    let end = retract_point_along(pts[2], pts[3], arrow_sz * 0.72);
                    let mut pb = PathBuilder::stroke(gpui_kit::px(1.5 * app_z));
                    pb.move_to(pts[0]);
                    pb.line_to(pts[1]);
                    pb.line_to(pts[2]);
                    pb.line_to(end);
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, c);
                    }
                    paint_arrowhead(pts[2], pts[3], arrow_sz, c, window);
                } else {
                    let p0 = canvas_window_point(ox, oy, m.from_x, m.y, scale);
                    let p1 = canvas_window_point(ox, oy, m.to_x, m.y, scale);
                    let end = retract_point_along(p0, p1, arrow_sz * 0.72);
                    if m.dashed {
                        paint_dashed_segment(p0, end, 1.5 * app_z, arrow_c.opacity(0.85), window);
                        paint_arrowhead(p0, p1, arrow_sz, arrow_c.opacity(0.85), window);
                    } else {
                        let mut pb = PathBuilder::stroke(gpui_kit::px(1.6 * app_z));
                        pb.move_to(p0);
                        pb.line_to(end);
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, c);
                        }
                        paint_arrowhead(p0, p1, arrow_sz, c, window);
                    }
                }
            }
        },
    )
    .absolute()
    .size_full();

    let box_bg = if is_dark {
        mix_hsla(tokens.term_bg, Hsla::white(), 0.06)
    } else {
        Hsla::white().opacity(0.92)
    };

    div()
        .id(SharedString::from(format!("seq-scroll-{block_id}")))
        .w_full()
        .overflow_x_scroll()
        .child(
            div()
                .relative()
                .w(px(cw))
                .h(px(ch))
                .mx_auto()
                .child(canvas_el)
                // Participant headers
                .children(layout.columns.iter().map(|col| {
                    let c = pal[col.color_index % pal.len()];
                    div()
                        .absolute()
                        .left(px(col.x * zoom))
                        .top(px(layout.header_y * zoom))
                        .w(px(col.width * zoom))
                        .h(px(layout.header_h * zoom))
                        .px(px(6.0))
                        .rounded(px(7.0 * zoom))
                        .bg(mix_hsla(box_bg, c, 0.12))
                        .border_1()
                        .border_color(c.opacity(0.55))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px((11.0 * zoom).clamp(9.0, 13.5)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text)
                        .truncate()
                        .child(col.label.clone())
                }))
                // Message labels
                .children(layout.messages.iter().filter_map(|m| {
                    if m.label.is_empty() {
                        return None;
                    }
                    let mid_x = if m.is_self {
                        m.from_x + 42.0
                    } else {
                        (m.from_x + m.to_x) * 0.5 - 55.0
                    };
                    Some(
                        div()
                            .absolute()
                            .left(px(mid_x * zoom))
                            .top(px((m.y - 16.0) * zoom))
                            .max_w(px(150.0 * zoom))
                            .px(px(4.0))
                            .rounded(px(3.5))
                            .bg(box_bg.opacity(0.88))
                            .text_size(px((10.0 * zoom).clamp(8.5, 12.5)))
                            .text_color(tokens.text_muted)
                            .truncate()
                            .child(m.label.clone()),
                    )
                })),
        )
        .into_any_element()
}

#[inline]
fn canvas_window_point(ox: f32, oy: f32, local_x: f32, local_y: f32, scale: f32) -> Point<Pixels> {
    point(
        gpui_kit::px(ox + local_x * scale),
        gpui_kit::px(oy + local_y * scale),
    )
}

#[inline]
fn retract_point_along(from: Point<Pixels>, to: Point<Pixels>, dist_px: f32) -> Point<Pixels> {
    let (fx, fy): (f32, f32) = (from.x.into(), from.y.into());
    let (tx, ty): (f32, f32) = (to.x.into(), to.y.into());
    let dx = tx - fx;
    let dy = ty - fy;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= dist_px + 0.5 {
        return to;
    }
    let scale = (len - dist_px) / len;
    point(gpui_kit::px(fx + dx * scale), gpui_kit::px(fy + dy * scale))
}

fn paint_dashed_curve(pts: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    if pts.len() < 2 {
        return;
    }
    let mut pb = PathBuilder::stroke(gpui_kit::px(width));
    let mut has_segments = false;
    if pts.len() == 4 {
        let p0 = (f32::from(pts[0].x), f32::from(pts[0].y));
        let c1 = (f32::from(pts[1].x), f32::from(pts[1].y));
        let c2 = (f32::from(pts[2].x), f32::from(pts[2].y));
        let p3 = (f32::from(pts[3].x), f32::from(pts[3].y));
        let steps = 20usize;
        for i in (0..steps).step_by(2) {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1).min(steps) as f32 / steps as f32;
            let a = cubic_pt(p0, c1, c2, p3, t0);
            let b = cubic_pt(p0, c1, c2, p3, t1);
            pb.move_to(point(gpui_kit::px(a.0), gpui_kit::px(a.1)));
            pb.line_to(point(gpui_kit::px(b.0), gpui_kit::px(b.1)));
            has_segments = true;
        }
    } else {
        for pair in pts.windows(2) {
            has_segments |= append_dashed_segment(&mut pb, pair[0], pair[1]);
        }
    }
    if has_segments
        && let Ok(path) = pb.build()
    {
        window.paint_path(path, color);
    }
}

fn cubic_pt(
    p0: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let x = u * u * u * p0.0
        + 3.0 * u * u * t * c1.0
        + 3.0 * u * t * t * c2.0
        + t * t * t * p3.0;
    let y = u * u * u * p0.1
        + 3.0 * u * u * t * c1.1
        + 3.0 * u * t * t * c2.1
        + t * t * t * p3.1;
    (x, y)
}

fn append_dashed_segment(
    pb: &mut PathBuilder,
    a: Point<Pixels>,
    b: Point<Pixels>,
) -> bool {
    let (ax, ay): (f32, f32) = (a.x.into(), a.y.into());
    let (bx, by): (f32, f32) = (b.x.into(), b.y.into());
    let dx = bx - ax;
    let dy = by - ay;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 2.0 {
        return false;
    }
    let dash = 5.0_f32;
    let gap = 4.0_f32;
    let step = dash + gap;
    let mut d = 0.0_f32;
    while d < dist {
        let d_end = (d + dash).min(dist);
        let t0 = d / dist;
        let t1 = d_end / dist;
        pb.move_to(point(gpui_kit::px(ax + dx * t0), gpui_kit::px(ay + dy * t0)));
        pb.line_to(point(gpui_kit::px(ax + dx * t1), gpui_kit::px(ay + dy * t1)));
        d += step;
    }
    true
}

fn paint_dashed_segment(
    a: Point<Pixels>,
    b: Point<Pixels>,
    width: f32,
    color: Hsla,
    window: &mut Window,
) {
    let mut pb = PathBuilder::stroke(gpui_kit::px(width));
    if append_dashed_segment(&mut pb, a, b)
        && let Ok(path) = pb.build()
    {
        window.paint_path(path, color);
    }
}

fn paint_arrowhead(
    from: Point<Pixels>,
    tip: Point<Pixels>,
    size_px: f32,
    color: Hsla,
    window: &mut Window,
) {
    let (fx, fy): (f32, f32) = (from.x.into(), from.y.into());
    let (tx, ty): (f32, f32) = (tip.x.into(), tip.y.into());
    let dx = tx - fx;
    let dy = ty - fy;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.5 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let px_v = -uy;
    let py_v = ux;
    let base_x = tx - ux * size_px;
    let base_y = ty - uy * size_px;
    let half_w = size_px * 0.45;

    let mut pb = PathBuilder::fill();
    pb.move_to(point(gpui_kit::px(tx), gpui_kit::px(ty)));
    pb.line_to(point(
        gpui_kit::px(base_x + px_v * half_w),
        gpui_kit::px(base_y + py_v * half_w),
    ));
    pb.line_to(point(
        gpui_kit::px(base_x - px_v * half_w),
        gpui_kit::px(base_y - py_v * half_w),
    ));
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

// ── Collapsible Syntax-Highlighted Script / Code Card ─────────────────────────

pub struct ToolOutputOverlay {
    pub status: AgentToolStatus,
    pub output: String,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
}

/// Returns a clean `max_lines` preview snippet from the start or tail of `text`,
/// truncating ultra-long single lines so collapsed cards stay compact and fast to lay out.
fn slice_preview_lines(text: &str, max_lines: usize, from_tail: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let slice: &[&str] = if lines.len() <= max_lines {
        &lines
    } else if from_tail {
        &lines[lines.len() - max_lines..]
    } else {
        &lines[..max_lines]
    };
    slice
        .iter()
        .map(|l| {
            let bounded = cap_highlight_line(l);
            if bounded.chars().count() > 140 {
                let head: String = bounded.chars().take(139).collect();
                format!("{head}…")
            } else {
                bounded.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_shell_boilerplate_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty()
        || t.starts_with('#')
        || t.starts_with("set -")
        || t.starts_with("set +")
        || t.starts_with("export ")
        || t.starts_with("unset ")
        || t.starts_with("source ")
        || t.starts_with(". ")
        || t.starts_with("shopt ")
    {
        return true;
    }
    if t.starts_with("cd ") && !t.contains("&&") && !t.contains("||") && !t.contains(';') {
        return true;
    }
    // Pure single-token env assignment like `FOO=bar` with no command following it
    if let Some((lhs, _)) = t.split_once('=')
        && !lhs.is_empty()
        && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !t.contains(' ')
    {
        return true;
    }
    false
}

/// Picks a clean 1-line summary for a shell tool call, skipping leading setup boilerplate
/// (e.g. `export PATH=...`, `set -euo pipefail`, `cd ...`, comments).
pub(crate) fn summarize_shell_command(command: &str, intent: Option<&str>, fallback: &str) -> String {
    let meaningful_cmd_line = command
        .lines()
        .map(str::trim)
        .find(|l| !is_shell_boilerplate_line(l));
    if let Some(intent) = intent.map(str::trim).filter(|s| !s.is_empty())
        && (!is_shell_boilerplate_line(intent) || meaningful_cmd_line.is_none())
    {
        return intent.to_string();
    }
    if let Some(line) = meaningful_cmd_line {
        return line.to_string();
    }
    if let Some(first) = command.lines().map(str::trim).find(|l| !l.is_empty()) {
        return first.to_string();
    }
    fallback.trim().to_string()
}

/// Extracts a concise single-line error snippet from failed shell output, skipping
/// trailing `[exit code N]` markers when a more descriptive line precedes them.
pub(crate) fn extract_shell_error_snippet(output: &str) -> Option<String> {
    let tail = if output.len() > 4096 {
        let start = output.ceil_char_boundary(output.len() - 4096);
        &output[start..]
    } else {
        output
    };
    let cleaned = strip_ansi(tail);
    let mut fallback: Option<&str> = None;
    for raw in cleaned.lines().rev() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if fallback.is_none() {
            fallback = Some(line);
        }
        let lower = line.to_ascii_lowercase();
        let is_exit_marker = (lower.starts_with("[exit code") && lower.ends_with(']'))
            || lower.starts_with("exit code ")
            || lower.starts_with("exited with code ");
        if !is_exit_marker {
            return Some(clip_preview_line(line, 120));
        }
    }
    fallback.map(|l| clip_preview_line(l, 120))
}

fn clip_preview_line(line: &str, max_chars: usize) -> String {
    if line.chars().count() > max_chars {
        let head: String = line.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    } else {
        line.to_string()
    }
}

pub fn render_tool_script_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    code: &str,
    hide_header: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let lang = tc
        .language
        .as_deref()
        .map(normalize_code_language)
        .unwrap_or_else(|| {
            match tc.name.to_ascii_lowercase().as_str() {
                "python" | "python3" | "eval" => "python".to_string(),
                _ => "bash".to_string(),
            }
        });
    let display_language = display_language_name(&lang);
    let summary_title = summarize_shell_command(code, tc.intent.as_deref(), &tc.title);
    let title = (!summary_title.is_empty() && !summary_title.eq_ignore_ascii_case(&tc.name))
        .then_some(summary_title);
    let line_count = if code.is_empty() {
        0
    } else {
        code.lines().count()
    };
    let runner = ScriptRunner::from_lang(&lang);
    let spec = CodeBlockSpec {
        language: lang,
        display_language,
        title,
        code: code.to_string(),
        line_count,
        runner,
        reusable_script: line_count >= 3 || runner == Some(ScriptRunner::Python),
        is_streaming: false,
    };

    let block_id = format!("tool-script-{}", tc.call_id);
    let (tool_visual_style, show_timings) = {
        let settings = &cx.global::<AppThemeState>().settings;
        (
            settings.agent_tool_visual_style,
            settings.agent_show_tool_timings,
        )
    };
    let rich = view.rich_ui_ref();
    let is_local_run = rich.code_runs.contains_key(&block_id);
    let is_running = tc.status == AgentToolStatus::Running;
    // Skip ANSI stripping & output cloning completely when a framed tool card is collapsed!
    let skip_output_parse = tool_visual_style == AgentToolVisualStyle::FramedCards
        && !is_running
        && !is_local_run
        && rich.is_code_collapsed(&block_id, true);
    let combined_out = if skip_output_parse {
        String::new()
    } else if !tc.terminal_output.is_empty() {
        strip_ansi(&tc.terminal_output).into_owned()
    } else {
        strip_ansi(&tc.output_text).into_owned()
    };
    let overlay = ToolOutputOverlay {
        status: tc.status,
        output: combined_out,
        exit_code: tc.exit_code,
        duration_ms: tc.duration_ms,
    };
    if hide_header || tool_visual_style != AgentToolVisualStyle::FramedCards {
        return render_inline_bash_block(
            view,
            tc,
            &block_id,
            &spec,
            &overlay,
            show_timings,
            hide_header,
            tokens,
            cx,
        );
    }
    render_code_script_card(view, &block_id, &spec, Some(&overlay), tokens, cx)
}

#[allow(clippy::too_many_arguments)]
fn render_inline_bash_block(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    block_id: &str,
    spec: &CodeBlockSpec,
    overlay: &ToolOutputOverlay,
    show_timings: bool,
    hide_header: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();
    let local_run = rich.code_runs.get(block_id);

    let (run_status, out_text, out_exit, out_ms, is_local_run) = if let Some(run) = local_run {
        (
            run.current_status(),
            strip_ansi(&run.current_output()).into_owned(),
            run.current_exit_code(),
            Some(run.elapsed_ms()),
            true,
        )
    } else {
        let st = match overlay.status {
            AgentToolStatus::Running => ScriptRunStatus::Running,
            AgentToolStatus::Completed => ScriptRunStatus::Completed,
            AgentToolStatus::Failed => ScriptRunStatus::Failed,
        };
        (
            st,
            overlay.output.clone(),
            overlay.exit_code,
            overlay.duration_ms,
            false,
        )
    };

    let is_running = run_status == ScriptRunStatus::Running;
    let is_failed =
        run_status == ScriptRunStatus::Failed || out_exit.is_some_and(|code| code != 0);
    let stripe_color = if is_running {
        tokens.warning
    } else if is_failed {
        tokens.danger
    } else if run_status == ScriptRunStatus::Cancelled {
        tokens.text_faint
    } else {
        tokens.success
    };

    let panel_bg = tokens.code_bg;
    let panel_border = if tokens.is_dark {
        tokens.border_subtle.opacity(0.65)
    } else {
        tokens.border_strong.opacity(0.50)
    };
    let divider_color = if tokens.is_dark {
        Hsla::white().opacity(0.07)
    } else {
        Hsla::black().opacity(0.08)
    };

    let out_key = format!("{}-bash-out", tc.call_id);
    let show_output_panel = is_running || !out_text.trim().is_empty() || is_local_run;
    let out_lines = out_text.lines().count();
    let default_out_collapsed = !is_local_run && out_lines > 4;
    let out_collapsed = rich.is_output_collapsed(&out_key, default_out_collapsed);
    let show_all_out = out_lines <= 120 || rich.output_full.contains(&out_key);
    let cmd_key = format!("{}-bash-cmd", tc.call_id);
    let default_cmd_collapsed = spec.line_count > 10;
    let cmd_collapsed = rich.is_code_collapsed(&cmd_key, default_cmd_collapsed);
    let can_collapse_row = tc.expanded && !is_running;
    let call_id_collapse = tc.call_id.clone();

    let copy_key = format!("bash-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let out_copy_key = format!("bash-out-copy-{block_id}");
    let out_copied = view.is_copied_key(&out_copy_key);

    let bid_run = block_id.to_string();
    let bid_stop = block_id.to_string();
    let bid_clear = block_id.to_string();
    let code_for_run = spec.code.clone();
    let code_for_term = spec.code.clone();
    let code_for_copy = spec.code.clone();
    let out_for_copy = out_text.clone();
    let suggested_file = spec.suggested_filename();

    let header_intent = spec
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != spec.code.trim())
        .map(str::to_string);

    // Only surface a status pill when running, failed, stopped, or non-zero exit
    // (cuts redundant "Bash" pill directly beneath the "Bash" header on exit-0).
    let badge_text: Option<String> = if is_running {
        Some("Running".to_string())
    } else if let Some(code) = out_exit {
        (code != 0).then(|| format!("Exit {code}"))
    } else if run_status == ScriptRunStatus::Cancelled {
        Some("Stopped".to_string())
    } else if is_failed {
        Some("Failed".to_string())
    } else {
        None
    };
    let badge_col = if is_failed {
        tokens.danger
    } else if is_running {
        tokens.warning
    } else {
        tokens.text_faint
    };

    let auto_chart = (!is_running && !out_text.trim().is_empty())
        .then(|| rich.cached_tool_chart(block_id, &out_text))
        .flatten();
    let bash_grp = SharedString::from(format!("bash-grp-{}", tc.call_id));

    div()
        .id(SharedString::from(format!("bash-inline-{}", tc.call_id)))
        .group(bash_grp.clone())
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        // Clean top header row (suppressed when nested inside a WorkRunStep header)
        .when(!hide_header, |outer| {
            outer.child(
                div()
                    .w_full()
                    .px(px(2.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("bash-hdr-toggle-{}", tc.call_id)))
                            .when(can_collapse_row, |d| {
                                d.cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_tool_expanded_pub(&call_id_collapse, cx);
                                    }))
                            })
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(can_collapse_row, |d| {
                                d.child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(px(11.0))
                                        .text_color(tokens.text_faint)
                                        .flex_shrink_0(),
                                )
                            })
                            .child(if is_running {
                                render_working_ring(view.anim_phase_val(), 11.5, tokens)
                            } else {
                                Icon::new(IconName::SquareTerminal)
                                    .size(px(12.0))
                                    .text_color(stripe_color)
                                    .flex_shrink_0()
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.6))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(spec.display_language.clone()),
                            )
                            .when_some(header_intent, |d, intent| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.3))
                                        .text_color(tokens.text_muted)
                                        .child(intent),
                                )
                            }),
                    )
                    // Right subtle inline action triggers (hover-revealed when idle; Stop stays visible while running)
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .when(!(is_running && is_local_run) && !copied, |d| {
                                d.opacity(0.0).group_hover(bash_grp.clone(), |s| s.opacity(1.0))
                            })
                            .when_some(spec.runner, |el, runner| {
                                if is_running && is_local_run {
                                    el.child(
                                        tool_pill_button(
                                            format!("bash-stop-{block_id}"),
                                            IconName::Square,
                                            "Stop",
                                            true,
                                            pal[5],
                                            tokens,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.rich_ui_mut().stop_script_run(&bid_stop);
                                            cx.notify();
                                        })),
                                    )
                                } else {
                                    el.child(
                                        tool_pill_button(
                                            format!("bash-run-{block_id}"),
                                            IconName::Play,
                                            "Re-run",
                                            false,
                                            pal[2],
                                            tokens,
                                        )
                                        .tooltip(move |w, cx| {
                                            Tooltip::new(format!(
                                                "{} inline and stream output underneath",
                                                runner.run_label()
                                            ))
                                            .build(w, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let cwd = this.cwd.clone();
                                            this.rich_ui_mut().start_script_run(
                                                bid_run.clone(),
                                                runner,
                                                code_for_run.clone(),
                                                cwd,
                                            );
                                            cx.notify();
                                        })),
                                    )
                                }
                            })
                            .when_some(spec.runner, |el, runner| {
                                let sug = suggested_file.clone();
                                let bid_t = block_id.to_string();
                                el.child(
                                    tool_pill_button(
                                        format!("bash-term-{block_id}"),
                                        IconName::SquareTerminal,
                                        "",
                                        false,
                                        pal[1],
                                        tokens,
                                    )
                                    .tooltip(|w, cx| {
                                        Tooltip::new("Run in TermEmu terminal").build(w, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if runner == ScriptRunner::Shell
                                            && !code_for_term.contains('\n')
                                        {
                                            cx.emit(AgentPaneEvent::RunInTerminal {
                                                command: code_for_term.trim().to_string(),
                                            });
                                        } else {
                                            let cwd = this.cwd.clone();
                                            if let Ok(saved) = this
                                                .rich_ui_mut()
                                                .save_script_to_workspace(
                                                    &bid_t,
                                                    &sug,
                                                    &code_for_term,
                                                    &cwd,
                                                )
                                            {
                                                let rel = saved
                                                    .strip_prefix(&cwd)
                                                    .unwrap_or(&saved)
                                                    .to_string_lossy()
                                                    .into_owned();
                                                cx.emit(AgentPaneEvent::RunInTerminal {
                                                    command: runner.terminal_command_for_file(&rel),
                                                });
                                            }
                                        }
                                        cx.notify();
                                    })),
                                )
                            })
                            .child(
                                tool_pill_button(
                                    format!("bash-copy-{block_id}"),
                                    if copied { IconName::Check } else { IconName::Copy },
                                    if copied { "Copied" } else { "Copy" },
                                    copied,
                                    pal[2],
                                    tokens,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_with_feedback_pub(
                                        copy_key.clone(),
                                        code_for_copy.clone(),
                                        cx,
                                    );
                                })),
                            ),
                    ),
            )
        })
        // Recessed dark panel with 2.5px status-colored left accent stripe
        .child(
            div()
                .w_full()
                .rounded(px(9.0))
                .overflow_hidden()
                .bg(panel_bg)
                .border_1()
                .border_color(panel_border)
                .flex()
                .flex_row()
                .child(div().w(px(2.5)).flex_shrink_0().bg(stripe_color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        // Top syntax-highlighted command + right-aligned mono badges
                        .child({
                            let displayed_cmd = if cmd_collapsed {
                                slice_preview_lines(&spec.code, 8, false)
                            } else {
                                spec.code.clone()
                            };
                            let hidden_cmd_lines = spec.line_count.saturating_sub(8);
                            let can_toggle_cmd = spec.line_count > 10;
                            let cmd_key_toggle = cmd_key.clone();
                            div()
                                .w_full()
                                .px(px(11.0))
                                .py(px(7.5))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(seamless_code_text_view(
                                                    view,
                                                    format!(
                                                        "bash-cmd-tv-{}-{}",
                                                        tc.call_id,
                                                        if cmd_collapsed { "c" } else { "e" }
                                                    ),
                                                    &spec.language,
                                                    &displayed_cmd,
                                                    tokens,
                                                    cx,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .pt(px(1.5))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(show_timings, |d| {
                                                    d.when_some(out_ms, |r, ms| {
                                                        r.child(
                                                            div()
                                                                .font_family(tokens.ui_mono.clone())
                                                                .text_size(px(10.0))
                                                                .text_color(tokens.text_faint)
                                                                .child(format_ms(ms)),
                                                        )
                                                    })
                                                })
                                                .when_some(badge_text, |r, txt| {
                                                    r.child(
                                                        div()
                                                            .px(px(5.5))
                                                            .py(px(1.5))
                                                            .rounded(px(4.5))
                                                            .bg(badge_col.opacity(if tokens.is_dark {
                                                                0.14
                                                            } else {
                                                                0.11
                                                            }))
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(px(9.8))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(badge_col)
                                                            .child(txt),
                                                    )
                                                }),
                                        ),
                                )
                                .when(can_toggle_cmd, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "bash-cmd-toggle-{}",
                                                tc.call_id
                                            )))
                                            .cursor_pointer()
                                            .text_size(px(10.2))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if cmd_collapsed {
                                                tokens.accent
                                            } else {
                                                tokens.text_faint
                                            })
                                            .hover(|s| s.text_color(tokens.text))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pause_transcript_tail_follow();
                                                this.rich_ui_mut().toggle_code_collapsed(
                                                    cmd_key_toggle.clone(),
                                                    default_cmd_collapsed,
                                                );
                                                cx.notify();
                                            }))
                                            .child(if cmd_collapsed {
                                                format!(
                                                    "+{hidden_cmd_lines} more line{} · Show all",
                                                    if hidden_cmd_lines == 1 { "" } else { "s" }
                                                )
                                            } else {
                                                "Collapse command".to_string()
                                            }),
                                    )
                                })
                        })
                        // Hairline divider + monospace stdout directly below
                        .when(show_output_panel, |col| {
                            let from_tail = is_running || is_failed;
                            let preview_text = if out_text.trim().is_empty() {
                                if is_running {
                                    "Waiting for output…".to_string()
                                } else {
                                    "(no output)".to_string()
                                }
                            } else if out_collapsed {
                                slice_preview_lines(&out_text, 4, from_tail)
                            } else if show_all_out {
                                cap_code_block_lines(&out_text, None).into_owned()
                            } else {
                                slice_preview_lines(&out_text, 120, false)
                            };
                            let hidden_lines = out_lines.saturating_sub(4);
                            let can_toggle = out_lines > 4;
                            let key_toggle = out_key.clone();
                            let key_full = out_key.clone();
                            let footer_hover = if tokens.is_dark {
                                Hsla::white().opacity(0.035)
                            } else {
                                Hsla::black().opacity(0.03)
                            };
                            let has_output_text = !out_text.trim().is_empty();

                            col.child(
                                div()
                                    .w_full()
                                    .border_t_1()
                                    .border_color(divider_color)
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .w_full()
                                            .px(px(11.0))
                                            .py(px(7.5))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(11.0))
                                            .line_height(px(16.2))
                                            .text_color(if has_output_text {
                                                tokens.text_muted
                                            } else {
                                                tokens.text_faint
                                            })
                                            .child(
                                                SelectableText::new(
                                                    SharedString::from(format!(
                                                        "bash-out-txt-{}-{}",
                                                        tc.call_id,
                                                        if out_collapsed { "c" } else { "e" }
                                                    )),
                                                    preview_text,
                                                )
                                                .in_paint_order(),
                                            ),
                                    )
                                    .when(can_toggle || has_output_text || (is_local_run && !is_running), |d| {
                                        d.child(
                                            div()
                                                .w_full()
                                                .px(px(11.0))
                                                .py(px(4.5))
                                                .border_t_1()
                                                .border_color(divider_color.opacity(0.7))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(10.0))
                                                        .when(can_toggle, |l| {
                                                            l.child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "bash-out-toggle-{}",
                                                                        tc.call_id
                                                                    )))
                                                                    .cursor_pointer()
                                                                    .px(px(5.0))
                                                                    .py(px(1.5))
                                                                    .rounded(px(4.0))
                                                                    .hover(move |s| s.bg(footer_hover))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(4.0))
                                                                    .text_size(px(10.2))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(if out_collapsed {
                                                                        tokens.accent
                                                                    } else {
                                                                        tokens.text_faint
                                                                    })
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.pause_transcript_tail_follow();
                                                                            this.rich_ui_mut()
                                                                                .toggle_output_collapsed(
                                                                                    key_toggle.clone(),
                                                                                    default_out_collapsed,
                                                                                );
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(if out_collapsed {
                                                                        format!(
                                                                            "{hidden_lines} more line{} · Show all",
                                                                            if hidden_lines == 1 {
                                                                                ""
                                                                            } else {
                                                                                "s"
                                                                            }
                                                                        )
                                                                    } else {
                                                                        "Collapse".to_string()
                                                                    })
                                                                    .child(
                                                                        Icon::new(if out_collapsed {
                                                                            IconName::ChevronDown
                                                                        } else {
                                                                            IconName::ChevronUp
                                                                        })
                                                                        .size(px(10.5)),
                                                                    ),
                                                            )
                                                        })
                                                        .when(!out_collapsed && !show_all_out, |l| {
                                                            l.child(
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "bash-out-full-{}",
                                                                        tc.call_id
                                                                    )))
                                                                    .cursor_pointer()
                                                                    .text_size(px(10.2))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(tokens.accent)
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation()
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.rich_ui_mut()
                                                                                .output_full
                                                                                .insert(
                                                                                    key_full.clone(),
                                                                                );
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(format!(
                                                                        "Showing 120 of {out_lines} · Show all"
                                                                    )),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(2.5))
                                                        .when(!out_copied && !is_local_run, |d| {
                                                            d.opacity(0.0).group_hover(
                                                                bash_grp.clone(),
                                                                |s| s.opacity(1.0),
                                                            )
                                                        })
                                                        .when(has_output_text, |r| {
                                                            r.child(
                                                                tool_pill_button(
                                                                    format!(
                                                                        "bash-out-copy-{}",
                                                                        tc.call_id
                                                                    ),
                                                                    if out_copied {
                                                                        IconName::Check
                                                                    } else {
                                                                        IconName::Copy
                                                                    },
                                                                    if out_copied {
                                                                        "Copied"
                                                                    } else {
                                                                        "Copy output"
                                                                    },
                                                                    out_copied,
                                                                    pal[2],
                                                                    tokens,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.copy_text_with_feedback_pub(
                                                                            out_copy_key.clone(),
                                                                            out_for_copy.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                            )
                                                        })
                                                        .when(is_local_run && !is_running, |r| {
                                                            r.child(
                                                                tool_pill_button(
                                                                    format!(
                                                                        "bash-out-clear-{}",
                                                                        tc.call_id
                                                                    ),
                                                                    IconName::X,
                                                                    "",
                                                                    false,
                                                                    tokens.text_muted,
                                                                    tokens,
                                                                )
                                                                .tooltip(|w, cx| {
                                                                    Tooltip::new("Clear output")
                                                                        .build(w, cx)
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.rich_ui_mut()
                                                                            .clear_script_run(
                                                                                &bid_clear,
                                                                            );
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                            )
                                                        }),
                                                ),
                                        )
                                    })
                                    .when_some(auto_chart, |d, chart_spec| {
                                        let chart_id = format!("{block_id}-out-chart");
                                        let raw_pretty = serde_json::to_string_pretty(
                                            &serde_json::json!({
                                                "type": chart_spec.kind.short_label(),
                                                "title": chart_spec.title,
                                                "labels": chart_spec.labels,
                                            }),
                                        )
                                        .unwrap_or_default();
                                        d.child(
                                            div()
                                                .px(px(10.0))
                                                .pb(px(10.0))
                                                .child(render_ready_chart_card(
                                                    view,
                                                    &chart_id,
                                                    &chart_spec,
                                                    &raw_pretty,
                                                    card_bg,
                                                    header_bg,
                                                    border_c,
                                                    tokens,
                                                    cx,
                                                )),
                                        )
                                    }),
                            )
                        }),
                ),
        )
        .into_any_element()
}

pub fn render_code_script_card(
    view: &AgentPaneView,
    block_id: &str,
    spec: &CodeBlockSpec,
    tool_overlay: Option<&ToolOutputOverlay>,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let (card_bg, header_bg, border_c) = card_surface_colors(tokens, cx);
    let lang_c = language_accent(&spec.language, tokens);
    let pal = tokens.chart_palette();
    let rich = view.rich_ui_ref();

    let local_run = rich.code_runs.get(block_id);
    let is_tool_card = tool_overlay.is_some();

    // Effective execution status & output (local inline re-run takes precedence over ACP tool output)
    let (run_status, out_text, out_exit, out_ms, is_local_run) = if let Some(run) = local_run {
        (
            Some(run.current_status()),
            strip_ansi(&run.current_output()).into_owned(),
            run.current_exit_code(),
            Some(run.elapsed_ms()),
            true,
        )
    } else if let Some(ov) = tool_overlay {
        let st = match ov.status {
            AgentToolStatus::Running => ScriptRunStatus::Running,
            AgentToolStatus::Completed => ScriptRunStatus::Completed,
            AgentToolStatus::Failed => ScriptRunStatus::Failed,
        };
        (
            Some(st),
            ov.output.clone(),
            ov.exit_code,
            ov.duration_ms,
            false,
        )
    } else {
        (None, String::new(), None, None, false)
    };

    let is_running = run_status == Some(ScriptRunStatus::Running);
    // Framed tool cards collapse cleanly to a single header row unless actively running;
    // markdown code blocks keep their 3-line visual preview when long.
    let default_collapsed = if is_tool_card {
        !is_running && !is_local_run
    } else {
        spec.line_count > 16 && !spec.is_streaming
    };
    let code_collapsed = rich.is_code_collapsed(block_id, default_collapsed);
    let hide_tool_body = is_tool_card && code_collapsed && !is_running;
    let show_output_panel =
        !hide_tool_body && (is_running || !out_text.trim().is_empty() || is_local_run);

    let copy_key = format!("code-copy-{block_id}");
    let copied = view.is_copied_key(&copy_key);
    let recently_saved = rich.is_recently_saved(block_id).cloned();

    let bid_toggle = block_id.to_string();
    let bid_run = block_id.to_string();
    let bid_stop = block_id.to_string();
    let bid_save = block_id.to_string();

    let code_for_copy = spec.code.clone();
    let code_for_run = spec.code.clone();
    let code_for_save = spec.code.clone();
    let code_for_term = spec.code.clone();
    let suggested_file = spec.suggested_filename();

    let effective_border = if run_status == Some(ScriptRunStatus::Failed) {
        pal[5].opacity(0.50)
    } else if is_running {
        pal[3].opacity(0.50)
    } else {
        border_c
    };

    let line_label = format!(
        "{} line{}",
        spec.line_count,
        if spec.line_count == 1 { "" } else { "s" }
    );
    let header_title = spec
        .title
        .clone()
        .unwrap_or_else(|| {
            if spec.reusable_script {
                format!("Reusable {} script", spec.display_language)
            } else {
                line_label.clone()
            }
        });

    let header_card = div()
        .id(SharedString::from(format!("code-card-{block_id}")))
        .w_full()
        .rounded(px(11.0))
        .bg(card_bg)
        .border_1()
        .border_color(effective_border)
        .overflow_hidden()
        .flex()
        .flex_col()
        // Top Toolbar ("At the top we should have a set of tools")
        .child(
            div()
                .w_full()
                .px(px(11.0))
                .py(px(6.5))
                .bg(header_bg)
                .when(!hide_tool_body && (!code_collapsed || show_output_panel), |d| {
                    d.border_b_1().border_color(border_c)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                // Left: collapse chevron + language pill + script title + status
                .child(
                    div()
                        .id(SharedString::from(format!("code-hdr-toggle-{block_id}")))
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.rich_ui_mut()
                                .toggle_code_collapsed(bid_toggle.clone(), default_collapsed);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if code_collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(11.5))
                            .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(lang_c.opacity(if tokens.is_dark { 0.18 } else { 0.14 }))
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .text_size(px(10.2))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(lang_c)
                                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(lang_c))
                                .child(spec.display_language.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.8))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(header_title),
                        )
                        .when(spec.title.is_some() || spec.reusable_script, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(line_label),
                            )
                        })
                        .when(hide_tool_body, |el| {
                            let is_failed = run_status == Some(ScriptRunStatus::Failed)
                                || out_exit.is_some_and(|c| c != 0);
                            el.when(is_failed, |d| {
                                let label = out_exit
                                    .map(|c| format!("exit {c}"))
                                    .unwrap_or_else(|| "failed".to_string());
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(pal[5].opacity(0.16))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.8))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(pal[5])
                                        .child(label),
                                )
                            })
                            .when_some(out_ms, |d, ms| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_faint)
                                        .child(format_ms(ms)),
                                )
                            })
                        })
                        .when(is_running, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(pal[3].opacity(0.16))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(pal[3])
                                    .child(render_working_ring(view.anim_phase_val(), 10.0, tokens))
                                    .child("Running…"),
                            )
                        }),
                )
                // Right: Top tool buttons (Run/Stop, Terminal, Save, Copy)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .when_some(spec.runner, |el, runner| {
                            if is_running && is_local_run {
                                el.child(
                                    tool_pill_button(
                                        format!("code-stop-{block_id}"),
                                        IconName::Square,
                                        "Stop",
                                        true,
                                        pal[5],
                                        tokens,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut().stop_script_run(&bid_stop);
                                        cx.notify();
                                    })),
                                )
                            } else {
                                let run_label = if tool_overlay.is_some() || is_local_run {
                                    "Re-run"
                                } else {
                                    "Run"
                                };
                                el.child(
                                    tool_pill_button(
                                        format!("code-run-{block_id}"),
                                        IconName::Play,
                                        run_label,
                                        false,
                                        pal[2],
                                        tokens,
                                    )
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(format!(
                                            "{} inline and stream output underneath",
                                            runner.run_label()
                                        ))
                                        .build(w, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let cwd = this.cwd.clone();
                                        this.rich_ui_mut().start_script_run(
                                            bid_run.clone(),
                                            runner,
                                            code_for_run.clone(),
                                            cwd,
                                        );
                                        cx.notify();
                                    })),
                                )
                            }
                        })
                        .when_some(spec.runner, |el, runner| {
                            let sug = suggested_file.clone();
                            let bid_t = block_id.to_string();
                            el.child(
                                tool_pill_button(
                                    format!("code-term-{block_id}"),
                                    IconName::SquareTerminal,
                                    "",
                                    false,
                                    pal[1],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new("Run in TermEmu terminal").build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if runner == ScriptRunner::Shell
                                        && !code_for_term.contains('\n')
                                    {
                                        cx.emit(AgentPaneEvent::RunInTerminal {
                                            command: code_for_term.trim().to_string(),
                                        });
                                    } else {
                                        let cwd = this.cwd.clone();
                                        if let Ok(saved) = this
                                            .rich_ui_mut()
                                            .save_script_to_workspace(
                                                &bid_t,
                                                &sug,
                                                &code_for_term,
                                                &cwd,
                                            )
                                        {
                                            let rel = saved
                                                .strip_prefix(&cwd)
                                                .unwrap_or(&saved)
                                                .to_string_lossy()
                                                .into_owned();
                                            cx.emit(AgentPaneEvent::RunInTerminal {
                                                command: runner.terminal_command_for_file(&rel),
                                            });
                                        }
                                    }
                                    cx.notify();
                                })),
                            )
                        })
                        .when(spec.reusable_script || spec.runner.is_some(), |el| {
                            let is_saved = recently_saved.is_some();
                            let saved_path_opt = recently_saved.clone();
                            el.child(
                                tool_pill_button(
                                    format!("code-save-{block_id}"),
                                    if is_saved {
                                        IconName::Check
                                    } else {
                                        IconName::Save
                                    },
                                    if is_saved { "Saved" } else { "Save" },
                                    is_saved,
                                    pal[0],
                                    tokens,
                                )
                                .tooltip(|w, cx| {
                                    Tooltip::new(
                                        "Save reusable script to .termemu/scripts and open in viewer",
                                    )
                                    .build(w, cx)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(p) = &saved_path_opt {
                                        cx.emit(AgentPaneEvent::OpenFile { path: p.clone() });
                                        return;
                                    }
                                    let cwd = this.cwd.clone();
                                    if let Ok(path) = this
                                        .rich_ui_mut()
                                        .save_script_to_workspace(
                                            &bid_save,
                                            &suggested_file,
                                            &code_for_save,
                                            &cwd,
                                        )
                                    {
                                        cx.emit(AgentPaneEvent::OpenFile { path });
                                        cx.notify();
                                    }
                                })),
                            )
                        })
                        .child(
                            tool_pill_button(
                                format!("code-copy-{block_id}"),
                                if copied { IconName::Check } else { IconName::Copy },
                                if copied { "Copied" } else { "Copy" },
                                copied,
                                pal[2],
                                tokens,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_text_with_feedback_pub(
                                    copy_key.clone(),
                                    code_for_copy.clone(),
                                    cx,
                                );
                            })),
                        ),
                ),
        );

    // Collapsed framed tool cards return immediately after the compact header row —
    // zero output scanning, zero chart extraction, zero body div construction!
    if hide_tool_body {
        return header_card.into_any_element();
    }

    let out_line_count = fast_count_lines(&out_text);
    let default_out_collapsed = !is_local_run && out_line_count > 4;
    let out_collapsed = rich.is_output_collapsed(block_id, default_out_collapsed);
    let out_copy_key = format!("code-out-copy-{block_id}");
    let out_copied = view.is_copied_key(&out_copy_key);
    let bid_out_toggle = block_id.to_string();
    let bid_out_clear = block_id.to_string();
    let out_for_copy = out_text.clone();

    // Bonus: if script stdout emitted a valid chart spec, render it interactively below output!
    let auto_chart = (!is_running && !out_text.trim().is_empty())
        .then(|| rich.cached_tool_chart(block_id, &out_text))
        .flatten();

    header_card
        // Collapsible Code Box Body — visual 3-line preview for collapsed markdown blocks;
        // framed tool cards collapse completely to their header row.
        .when(code_collapsed && !hide_tool_body, |el| {
            let preview_code = slice_preview_lines(&spec.code, 3, false);
            let hidden_lines = spec.line_count.saturating_sub(3);
            let bid_exp = block_id.to_string();
            let preview_hover = if tokens.is_dark {
                Hsla::white().opacity(0.03)
            } else {
                Hsla::black().opacity(0.025)
            };
            let fade_bar_bg = if tokens.is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            };
            el.child(
                div()
                    .id(SharedString::from(format!("code-collapsed-bar-{block_id}")))
                    .cursor_pointer()
                    .w_full()
                    .overflow_hidden()
                    .when(show_output_panel, |d| {
                        d.border_b_1().border_color(border_c.opacity(0.75))
                    })
                    .hover(move |s| s.bg(preview_hover))
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rich_ui_mut()
                            .code_collapsed
                            .insert(bid_exp.clone(), false);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .pt(px(7.0))
                            .pb(px(5.0))
                            .opacity(0.84)
                            .child(seamless_code_text_view(
                                view,
                                format!("code-prev-tv-{block_id}"),
                                &spec.language,
                                &preview_code,
                                tokens,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(4.5))
                            .bg(fade_bar_bg)
                            .border_t_1()
                            .border_color(border_c.opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(if hidden_lines > 0 {
                                        format!("+{hidden_lines} more line{}", if hidden_lines == 1 { "" } else { "s" })
                                    } else {
                                        "Preview".to_string()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.2))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.accent)
                                    .child("Show code")
                                    .child(Icon::new(IconName::ChevronDown).size(px(10.5))),
                            ),
                    ),
            )
        })
        .when(!code_collapsed, |el| {
            let full_code_key = format!("code:{block_id}");
            let show_all_code = spec.line_count <= 120 || rich.output_full.contains(&full_code_key);
            let display_code = if show_all_code {
                spec.code.clone()
            } else {
                slice_preview_lines(&spec.code, 120, false)
            };
            let bid_col = block_id.to_string();
            let bid_all_code = full_code_key.clone();
            let can_collapse_code = spec.line_count > 4;
            let bar_bg = if tokens.is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            };
            el.child(
                div()
                    .id(SharedString::from(format!("code-body-{block_id}")))
                    .w_full()
                    .overflow_hidden()
                    .when(show_output_panel, |d| {
                        d.border_b_1().border_color(border_c.opacity(0.75))
                    })
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .px(px(13.0))
                            .py(px(10.0))
                            .child(seamless_code_text_view(
                                view,
                                format!("code-tv-{block_id}"),
                                &spec.language,
                                &display_code,
                                tokens,
                                cx,
                            )),
                    )
                    .when(!show_all_code || can_collapse_code, |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(4.5))
                                .bg(bar_bg)
                                .border_t_1()
                                .border_color(border_c.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(if !show_all_code {
                                    div()
                                        .id(SharedString::from(format!("code-more-{block_id}")))
                                        .cursor_pointer()
                                        .text_size(px(10.2))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.accent)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.rich_ui_mut().output_full.insert(bid_all_code.clone());
                                            cx.notify();
                                        }))
                                        .child(format!("Showing 120 of {} lines · Show all", spec.line_count))
                                        .into_any_element()
                                } else {
                                    div().into_any_element()
                                })
                                .when(can_collapse_code, |r| {
                                    r.child(
                                        div()
                                            .id(SharedString::from(format!("code-collapse-{block_id}")))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .text_size(px(10.2))
                                            .text_color(tokens.text_faint)
                                            .hover(|s| s.text_color(tokens.text))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rich_ui_mut()
                                                    .code_collapsed
                                                    .insert(bid_col.clone(), true);
                                                cx.notify();
                                            }))
                                            .child("Collapse")
                                            .child(Icon::new(IconName::ChevronUp).size(px(10.5))),
                                    )
                                }),
                        )
                    }),
            )
        })
        // Live Running / Completed Output Box Directly Underneath!
        .when(show_output_panel, |el| {
            let status_color = match run_status {
                Some(ScriptRunStatus::Running) => pal[3],
                Some(ScriptRunStatus::Completed) => pal[2],
                Some(ScriptRunStatus::Failed) => pal[5],
                Some(ScriptRunStatus::Cancelled) => tokens.text_muted,
                None => tokens.text_muted,
            };
            let status_text = match run_status {
                Some(ScriptRunStatus::Running) => "Running…".to_string(),
                Some(ScriptRunStatus::Completed) => {
                    if let Some(code) = out_exit {
                        format!("Exit {code}")
                    } else {
                        "Output".to_string()
                    }
                }
                Some(ScriptRunStatus::Failed) => {
                    if let Some(code) = out_exit {
                        format!("Failed (exit {code})")
                    } else {
                        "Failed".to_string()
                    }
                }
                Some(ScriptRunStatus::Cancelled) => "Stopped".to_string(),
                None => "Output".to_string(),
            };
            let out_lines = out_text.lines().count();
            let out_bg = if tokens.is_dark {
                Hsla::black().opacity(0.24)
            } else {
                Hsla::black().opacity(0.03)
            };

            el.child(
                div()
                    .w_full()
                    .bg(out_bg)
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(11.0))
                            .py(px(5.0))
                            .when(!out_collapsed, |d| {
                                d.border_b_1().border_color(border_c.opacity(0.55))
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-out-toggle-{block_id}"
                                    )))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rich_ui_mut().toggle_output_collapsed(
                                            bid_out_toggle.clone(),
                                            default_out_collapsed,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        Icon::new(if out_collapsed {
                                            IconName::ChevronRight
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .size(px(10.5))
                                        .text_color(tokens.text_faint),
                                    )
                                    .child(if is_running {
                                        render_working_ring(view.anim_phase_val(), 10.5, tokens)
                                    } else {
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(status_color)
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(status_color)
                                            .child(status_text),
                                    )
                                    .when_some(out_ms, |r, ms| {
                                        r.child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child(format_ms(ms)),
                                        )
                                    })
                                    .when(out_lines > 0, |r| {
                                        r.child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_faint)
                                                .child(format!(
                                                    "· {out_lines} line{}",
                                                    if out_lines == 1 { "" } else { "s" }
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.5))
                                    .when(!out_text.trim().is_empty(), |r| {
                                        r.child(
                                            tool_pill_button(
                                                format!("code-out-copy-{block_id}"),
                                                if out_copied {
                                                    IconName::Check
                                                } else {
                                                    IconName::Copy
                                                },
                                                if out_copied { "Copied" } else { "Copy" },
                                                out_copied,
                                                pal[2],
                                                tokens,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_feedback_pub(
                                                    out_copy_key.clone(),
                                                    out_for_copy.clone(),
                                                    cx,
                                                );
                                            })),
                                        )
                                    })
                                    .when(is_local_run && !is_running, |r| {
                                        r.child(
                                            tool_pill_button(
                                                format!("code-out-clear-{block_id}"),
                                                IconName::X,
                                                "",
                                                false,
                                                tokens.text_muted,
                                                tokens,
                                            )
                                            .tooltip(|w, cx| {
                                                Tooltip::new("Clear output").build(w, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.rich_ui_mut()
                                                    .clear_script_run(&bid_out_clear);
                                                cx.notify();
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .when(out_collapsed && !out_text.trim().is_empty(), |d| {
                        let from_tail =
                            is_running || run_status == Some(ScriptRunStatus::Failed);
                        let preview_out = slice_preview_lines(&out_text, 4, from_tail);
                        let hidden_out = out_lines.saturating_sub(4);
                        let bid_out_exp = block_id.to_string();
                        let prev_hover = if tokens.is_dark {
                            Hsla::white().opacity(0.03)
                        } else {
                            Hsla::black().opacity(0.025)
                        };
                        let fade_bar_bg = if tokens.is_dark {
                            Hsla::white().opacity(0.025)
                        } else {
                            Hsla::black().opacity(0.02)
                        };
                        d.child(
                            div()
                                .id(SharedString::from(format!("code-out-preview-{block_id}")))
                                .cursor_pointer()
                                .w_full()
                                .overflow_hidden()
                                .border_t_1()
                                .border_color(border_c.opacity(0.45))
                                .hover(move |s| s.bg(prev_hover))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.rich_ui_mut()
                                        .output_collapsed
                                        .insert(bid_out_exp.clone(), false);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .px(px(12.0))
                                        .pt(px(6.5))
                                        .pb(px(5.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .line_height(px(15.5))
                                        .text_color(tokens.text_muted.opacity(0.84))
                                        .child(preview_out),
                                )
                                .when(hidden_out > 0, |c| {
                                    c.child(
                                        div()
                                            .w_full()
                                            .px(px(12.0))
                                            .py(px(4.5))
                                            .bg(fade_bar_bg)
                                            .border_t_1()
                                            .border_color(border_c.opacity(0.4))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.text_faint)
                                                    .child(if from_tail {
                                                        format!("↑ {hidden_out} earlier line{}", if hidden_out == 1 { "" } else { "s" })
                                                    } else {
                                                        format!("+{hidden_out} more line{}", if hidden_out == 1 { "" } else { "s" })
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .text_size(px(10.2))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.accent)
                                                    .child(format!("Expand {out_lines} lines"))
                                                    .child(Icon::new(IconName::ChevronDown).size(px(10.5))),
                                            ),
                                    )
                                }),
                        )
                    })
                    .when(!out_collapsed, |d| {
                        let show_all_out =
                            out_lines <= 100 || rich.output_full.contains(block_id);
                        let body_text = if out_text.trim().is_empty() {
                            if is_running {
                                "Waiting for output…".to_string()
                            } else {
                                "(no output)".to_string()
                            }
                        } else if show_all_out {
                            cap_code_block_lines(&out_text, None).into_owned()
                        } else {
                            slice_preview_lines(&out_text, 100, false)
                        };
                        let bid_out_all = block_id.to_string();
                        let bid_out_col = block_id.to_string();
                        let can_collapse_out = out_lines > 4;
                        let bar_bg = if tokens.is_dark {
                            Hsla::white().opacity(0.025)
                        } else {
                            Hsla::black().opacity(0.02)
                        };
                        d.child(
                            div()
                                .id(SharedString::from(format!("code-out-body-{block_id}")))
                                .w_full()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(px(13.0))
                                        .py(px(8.0))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.1))
                                        .line_height(px(16.5))
                                        .text_color(if out_text.trim().is_empty() {
                                            tokens.text_faint
                                        } else {
                                            tokens.text_muted
                                        })
                                        .child(
                                            SelectableText::new(
                                                SharedString::from(format!("code-out-txt-{block_id}")),
                                                body_text,
                                            )
                                            .in_paint_order(),
                                        ),
                                )
                                .when(!show_all_out || can_collapse_out, |c| {
                                    c.child(
                                        div()
                                            .w_full()
                                            .px(px(12.0))
                                            .py(px(4.5))
                                            .bg(bar_bg)
                                            .border_t_1()
                                            .border_color(border_c.opacity(0.4))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(if !show_all_out {
                                                div()
                                                    .id(SharedString::from(format!("code-out-more-{block_id}")))
                                                    .cursor_pointer()
                                                    .text_size(px(10.2))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.accent)
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.rich_ui_mut()
                                                            .output_full
                                                            .insert(bid_out_all.clone());
                                                        cx.notify();
                                                    }))
                                                    .child(format!("Showing 100 of {out_lines} lines · Show all"))
                                                    .into_any_element()
                                            } else {
                                                div().into_any_element()
                                            })
                                            .when(can_collapse_out, |r| {
                                                r.child(
                                                    div()
                                                        .id(SharedString::from(format!("code-out-col-{block_id}")))
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .text_size(px(10.2))
                                                        .text_color(tokens.text_faint)
                                                        .hover(|s| s.text_color(tokens.text))
                                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.rich_ui_mut()
                                                                .output_collapsed
                                                                .insert(bid_out_col.clone(), true);
                                                            cx.notify();
                                                        }))
                                                        .child("Collapse")
                                                        .child(Icon::new(IconName::ChevronUp).size(px(10.5))),
                                                )
                                            }),
                                    )
                                }),
                        )
                    })
                    .when_some(auto_chart, |d, chart_spec| {
                        let chart_id = format!("{block_id}-out-chart");
                        let raw_pretty = serde_json::to_string_pretty(&serde_json::json!({
                            "type": chart_spec.kind.short_label(),
                            "title": chart_spec.title,
                            "labels": chart_spec.labels,
                        }))
                        .unwrap_or_default();
                        d.child(
                            div()
                                .px(px(10.0))
                                .pb(px(10.0))
                                .child(render_ready_chart_card(
                                    view,
                                    &chart_id,
                                    &chart_spec,
                                    &raw_pretty,
                                    card_bg,
                                    header_bg,
                                    border_c,
                                    tokens,
                                    cx,
                                )),
                        )
                    }),
            )
        })
        .into_any_element()
}

// ── Rich Grep & Read Tool Cards ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepMatchLine {
    line_number: usize,
    content: String,
    is_context: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GrepFileGroup {
    path: String,
    matches: Vec<GrepMatchLine>,
}

fn parse_grep_line_number_prefix(line: &str) -> Option<(usize, String, bool)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let rest = trimmed
        .strip_prefix('*')
        .map(|r| r.trim_start_matches([' ', '\t']))
        .unwrap_or(trimmed);
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 || digit_len > 9 {
        return None;
    }
    let delim = rest.as_bytes().get(digit_len).copied()?;
    if !matches!(delim, b'|' | b':' | b'-') {
        return None;
    }
    let line_number = rest[..digit_len].parse::<usize>().ok()?;
    let content = rest[digit_len + 1..].to_string();
    Some((line_number, content, delim == b'-'))
}

fn parse_grep_path_line_content(line: &str) -> Option<(String, GrepMatchLine)> {
    if line.is_empty()
        || line.starts_with([' ', '\t', '#', '*'])
        || line.starts_with("http://")
        || line.starts_with("https://")
    {
        return None;
    }
    let bytes = line.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() {
        if bytes[i] == b':' {
            // Skip Windows drive colon like C:\foo
            if i == 1 && bytes[0].is_ascii_alphabetic() && bytes.get(2) == Some(&b'\\') {
                i += 1;
                continue;
            }
            let path = &line[..i];
            let after = &line[i + 1..];
            let digit_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if (1..=9).contains(&digit_len)
                && let Some(&delim) = after.as_bytes().get(digit_len)
                && matches!(delim, b':' | b'-')
                && !path.trim().is_empty()
                && !path.contains('\t')
                && (path.contains('/') || path.contains('.') || !path.contains(' '))
                && let Ok(line_number) = after[..digit_len].parse::<usize>()
            {
                let content = after[digit_len + 1..].to_string();
                return Some((
                    path.to_string(),
                    GrepMatchLine {
                        line_number,
                        content,
                        is_context: delim == b'-',
                    },
                ));
            }
        }
        i += 1;
    }
    None
}

fn looks_like_standalone_file_header(line: &str) -> bool {
    if line.is_empty() || line.starts_with([' ', '\t', '#', '*', '[']) {
        return false;
    }
    let t = line.trim();
    if t.is_empty() || t.len() > 240 || t.ends_with('.') || t.contains('\t') || t.contains(": ") {
        return false;
    }
    if t.starts_with("More than ") || t.starts_with("Found ") || t.starts_with("Total ") {
        return false;
    }
    if t.contains(' ') && (!t.contains('/') || t.contains(';') || t.contains('?')) {
        return false;
    }
    t.contains('/') || t.contains('.')
}

fn is_truncation_banner(line: &str) -> bool {
    let t = line.trim();
    (t.starts_with("… [") || t.starts_with("... [")) && t.contains("bytes truncated")
}

fn strip_grep_col_noise(line: &str) -> Cow<'_, str> {
    if let Some(idx) = line.rfind(" [col ")
        && line.ends_with(']')
        && line[idx + 6..line.len() - 1]
            .bytes()
            .all(|b| b.is_ascii_digit())
    {
        return Cow::Borrowed(line[..idx].trim_end());
    }
    Cow::Borrowed(line)
}

fn parse_grep_output_groups(output: &str) -> Vec<GrepFileGroup> {
    let mut groups: Vec<GrepFileGroup> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    let mut dir_stack: Vec<String> = Vec::new();
    let mut current_file: Option<String> = None;
    let mut in_omp_mode = false;

    let mut push_match = |path: &str, mut m: GrepMatchLine| {
        if let Cow::Borrowed(stripped) = strip_grep_col_noise(&m.content)
            && stripped.len() != m.content.len()
        {
            m.content = stripped.to_string();
        }
        if let Some(&idx) = group_index.get(path) {
            groups[idx].matches.push(m);
        } else {
            let idx = groups.len();
            group_index.insert(path.to_string(), idx);
            groups.push(GrepFileGroup {
                path: path.to_string(),
                matches: vec![m],
            });
        }
    };

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed == "..."
            || trimmed == "--"
            || is_truncation_banner(trimmed)
        {
            if !in_omp_mode && trimmed.is_empty() {
                current_file = None;
            }
            continue;
        }

        // OMP grouped ripgrep headings: `# dir/`, `## subdir/` or `## file.rs`, `### file.rs`
        let hash_count = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) && line.as_bytes().get(hash_count) == Some(&b' ') {
            let hdr = line[hash_count + 1..].trim();
            if !hdr.is_empty()
                && (hdr.ends_with('/')
                    || hdr.contains('/')
                    || hdr.contains('.')
                    || !hdr.contains(' '))
            {
                in_omp_mode = true;
                dir_stack.truncate(hash_count - 1);
                if hdr.ends_with('/') {
                    let clean_dir = hdr.trim_end_matches('/');
                    if !clean_dir.is_empty() {
                        dir_stack.push(clean_dir.to_string());
                    }
                    current_file = None;
                } else {
                    let full_path = if dir_stack.is_empty() || hdr.starts_with('/') {
                        hdr.to_string()
                    } else {
                        format!("{}/{}", dir_stack.join("/"), hdr.trim_start_matches('/'))
                    };
                    current_file = Some(full_path);
                }
                continue;
            }
        }

        if let Some(file_path) = &current_file
            && let Some((line_number, content, is_context)) = parse_grep_line_number_prefix(line)
        {
            push_match(
                file_path,
                GrepMatchLine {
                    line_number,
                    content,
                    is_context,
                },
            );
            continue;
        }

        if let Some((path, m)) = parse_grep_path_line_content(line) {
            current_file = None;
            push_match(&path, m);
            continue;
        }

        if !in_omp_mode && looks_like_standalone_file_header(line) {
            current_file = Some(trimmed.to_string());
        }
    }

    groups
}

fn extract_highlight_terms(query: &str) -> Vec<&str> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    fn clean_term(raw: &str) -> Option<&str> {
        let mut t = raw.trim();
        for prefix in ["(?i)", "(?m)", "^", "\\b"] {
            if let Some(rest) = t.strip_prefix(prefix) {
                t = rest;
            }
        }
        for suffix in ["$", "\\b"] {
            if let Some(rest) = t.strip_suffix(suffix) {
                t = rest;
            }
        }
        if t.len() < 2
            || t.chars()
                .any(|c| matches!(c, '[' | ']' | '(' | ')' | '*' | '+' | '?' | '{' | '}' | '\\'))
        {
            return None;
        }
        Some(t)
    }

    let mut terms: Vec<&str> = q.split('|').filter_map(clean_term).collect();
    if terms.is_empty()
        && let Some(single) = clean_term(q)
    {
        terms.push(single);
    }
    terms.sort_by_key(|t| std::cmp::Reverse(t.len()));
    terms.dedup();
    terms
}

/// Splits `line` into `(segment, is_match)` slices using UTF-8-safe case-insensitive matching.
fn split_highlight_matches<'a>(line: &'a str, query: &str) -> Vec<(&'a str, bool)> {
    let terms = extract_highlight_terms(query);
    if terms.is_empty() || line.is_empty() {
        return vec![(line, false)];
    }

    let bytes = line.as_bytes();
    let mut out: Vec<(&'a str, bool)> = Vec::new();
    let mut last_emit = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if !line.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let mut matched_len = 0usize;
        for &term in &terms {
            let tlen = term.len();
            if i + tlen <= bytes.len()
                && line.is_char_boundary(i + tlen)
                && bytes[i..i + tlen].eq_ignore_ascii_case(term.as_bytes())
            {
                matched_len = tlen;
                break;
            }
        }
        if matched_len > 0 {
            if i > last_emit {
                out.push((&line[last_emit..i], false));
            }
            out.push((&line[i..i + matched_len], true));
            i += matched_len;
            last_emit = i;
        } else {
            let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }

    if last_emit < bytes.len() {
        out.push((&line[last_emit..], false));
    }
    if out.is_empty() {
        out.push((line, false));
    }
    out
}

fn clip_code_line_for_display(line: &str, max_chars: usize) -> String {
    let bounded = cap_highlight_line(line);
    let normalized = bounded.replace('\t', "    ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let head: String = normalized.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

fn display_relative_path(cwd: &Path, raw: &str) -> String {
    let cleaned = clean_local_link_path(raw);
    if cleaned.is_empty() {
        return raw.trim().to_string();
    }
    let p = Path::new(&cleaned);
    if let Ok(rel) = p.strip_prefix(cwd) {
        let s = rel.to_string_lossy();
        if !s.is_empty() {
            return s.into_owned();
        }
    }
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = p.strip_prefix(&home)
    {
        return format!("~/{}", rel.to_string_lossy());
    }
    cleaned
        .strip_prefix("./")
        .unwrap_or(&cleaned)
        .to_string()
}

fn split_dir_and_filename(path: &str) -> (&str, &str) {
    if let Some((dir, file)) = path.rsplit_once('/') {
        (&path[..dir.len() + 1], file)
    } else {
        ("", path)
    }
}

fn parse_explicit_read_line(line: &str) -> Option<(usize, String, char)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let digit_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 || digit_len > 8 {
        return None;
    }
    let rest = &trimmed[digit_len..];
    let mut chars = rest.chars();
    let delim = chars.next()?;
    if !matches!(delim, '|' | '→' | '\t' | ':') {
        return None;
    }
    let line_num = trimmed[..digit_len].parse::<usize>().ok()?;
    let after = chars.as_str();
    let content = if delim == ':' {
        after.strip_prefix(' ').unwrap_or(after).to_string()
    } else {
        after.to_string()
    };
    Some((line_num, content, delim))
}

fn parse_numbered_read_lines(output: &str) -> Vec<(Option<usize>, String)> {
    let raw_lines: Vec<&str> = output
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !is_truncation_banner(l))
        .collect();
    if raw_lines.is_empty() {
        return Vec::new();
    }

    let mut checked = 0usize;
    let mut strong_matches = 0usize;
    let mut colon_matches = 0usize;
    let mut first_delim: Option<char> = None;

    for &line in &raw_lines {
        if line.trim().is_empty() {
            continue;
        }
        if let Some((_, _, delim)) = parse_explicit_read_line(line) {
            if first_delim.is_none() {
                first_delim = Some(delim);
            }
            if delim == ':' {
                colon_matches += 1;
            } else {
                strong_matches += 1;
            }
        } else if first_delim.is_none() {
            first_delim = Some('\0');
        }
        checked += 1;
        if checked >= 8 {
            break;
        }
    }

    let use_explicit = (strong_matches > 0
        && (matches!(first_delim, Some('|' | '→' | '\t')) || strong_matches * 2 >= checked))
        || (colon_matches > 0 && first_delim == Some(':') && colon_matches * 2 >= checked);

    if use_explicit {
        raw_lines
            .into_iter()
            .map(|line| {
                if let Some((n, text, _)) = parse_explicit_read_line(line) {
                    (Some(n), text)
                } else {
                    (None, line.to_string())
                }
            })
            .collect()
    } else {
        raw_lines
            .into_iter()
            .enumerate()
            .map(|(i, line)| (Some(i + 1), line.to_string()))
            .collect()
    }
}

fn extract_json_string_field(val: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for &k in keys {
        if let Some(s) = val.get(k).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_path_line_range_suffix(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let idx = trimmed.rfind(':')?;
    let suffix = &trimmed[idx + 1..];
    if !suffix.is_empty()
        && suffix
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | ','))
        && suffix.chars().any(|c| c.is_ascii_digit())
    {
        Some(format!("L{}", suffix.replace('-', "–")))
    } else {
        None
    }
}

fn compute_highlight_ranges(line: &str, query: &str) -> Vec<Range<usize>> {
    let spans = split_highlight_matches(line, query);
    let mut out = Vec::new();
    let mut offset = 0usize;
    for (seg, is_hit) in spans {
        let end = offset + seg.len();
        if is_hit && end > offset {
            out.push(offset..end);
        }
        offset = end;
    }
    out
}

pub fn render_rich_grep_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    hide_header: bool,
    force_framed: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let show_timings = cx.global::<AppThemeState>().settings.agent_show_tool_timings;
    let is_running = tc.status == AgentToolStatus::Running;
    let is_failed = tc.status == AgentToolStatus::Failed;

    // Completed Grep defaults to a crisp 1-line clickable row outside FramedCards and WorkRunStep bodies.
    let show_body = hide_header || is_running || tc.expanded || force_framed;
    let row_hover_bg = tokens.hover_bg;
    let call_id_toggle = tc.call_id.clone();

    if !show_body {
        // Skip parsing grep output groups / stripping ANSI completely when collapsed!
        let cached = {
            let sig_len = tc.input_json.len().wrapping_add(tc.output_text.len());
            let sig_hash = deterministic_hash(&(
                tc.input_json.as_str(),
                tc.output_text.as_str(),
                tc.title.as_str(),
                tc.file_path.as_deref(),
            ));
            let cache = view.rich_ui_ref().grep_card_cache.borrow();
            cache
                .get(&tc.call_id)
                .filter(|(c_len, c_hash, _)| *c_len == sig_len && *c_hash == sig_hash)
                .map(|(_, _, card)| Arc::clone(card))
        };

        let (pattern, rel_scope, summary_text) = if let Some(parsed) = cached {
            let file_count = parsed.groups.len();
            let total_matches = parsed.total_matches;
            let summary = if file_count > 0 {
                format!(
                    "{} match{} · {} file{}",
                    total_matches,
                    if total_matches == 1 { "" } else { "es" },
                    file_count,
                    if file_count == 1 { "" } else { "s" },
                )
            } else if let Some(mc) = tc.match_count {
                format!("{} match{}", mc, if mc == 1 { "" } else { "es" })
            } else if !parsed.raw_lines.is_empty() {
                let lines = parsed.raw_lines.len();
                format!("{} line{}", lines, if lines == 1 { "" } else { "s" })
            } else {
                "No matches".to_string()
            };
            (parsed.pattern.clone(), parsed.rel_scope.clone(), summary)
        } else {
            let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
            let pattern = parsed_input
                .as_ref()
                .and_then(|v| {
                    extract_json_string_field(v, &["pattern", "query", "regex", "search", "text"])
                })
                .or_else(|| {
                    let t = tc.title.trim();
                    (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
                })
                .unwrap_or_default();
            let raw_scope = parsed_input
                .as_ref()
                .and_then(|v| {
                    extract_json_string_field(v, &["path", "dir", "directory", "glob", "include"])
                })
                .or_else(|| tc.file_path.clone());
            let rel_scope = raw_scope
                .as_deref()
                .map(|s| display_relative_path(&view.cwd, s))
                .filter(|s| !s.is_empty() && s != ".");
            let summary = if let Some(mc) = tc.match_count {
                format!("{} match{}", mc, if mc == 1 { "" } else { "es" })
            } else if !tc.output_text.trim().is_empty() {
                let lines = fast_count_lines(tc.output_text.trim());
                format!("{} line{}", lines, if lines == 1 { "" } else { "s" })
            } else {
                "No matches".to_string()
            };
            (pattern, rel_scope, summary)
        };

        return div()
            .id(SharedString::from(format!("grep-row-{}", tc.call_id)))
            .cursor_pointer()
            .w_full()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .hover(move |s| s.bg(row_hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_tool_expanded_pub(&call_id_toggle, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(11.5))
                            .text_color(if is_failed {
                                tokens.danger
                            } else {
                                tokens.text_muted
                            })
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Grep"),
                    )
                    .when(!pattern.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text)
                                .child(pattern),
                        )
                    })
                    .when_some(rel_scope, |d, scope| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.8))
                                .text_color(tokens.text_faint)
                                .child(format!("in {scope}")),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.2))
                            .text_color(tokens.text_faint)
                            .child(summary_text),
                    )
                    .when(show_timings, |d| {
                        d.when_some(tc.duration_ms, |r, ms| {
                            r.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint.opacity(0.85))
                                    .child(format!("· {}", format_ms(ms))),
                            )
                        })
                    })
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(10.5))
                            .text_color(tokens.text_faint),
                    ),
            )
            .into_any_element();
    }

    let parsed = view.rich_ui_ref().cached_parsed_grep(tc, &view.cwd);
    let pattern = &parsed.pattern;
    let rel_scope = parsed.rel_scope.as_deref();
    let groups = &parsed.groups;
    let total_matches = parsed.total_matches;
    let file_count = groups.len();

    let summary_text = if is_running {
        "Searching…".to_string()
    } else if file_count > 0 {
        format!(
            "{} match{} · {} file{}",
            total_matches,
            if total_matches == 1 { "" } else { "es" },
            file_count,
            if file_count == 1 { "" } else { "s" },
        )
    } else if let Some(mc) = tc.match_count {
        format!("{} match{}", mc, if mc == 1 { "" } else { "es" })
    } else if !parsed.raw_lines.is_empty() {
        let lines = parsed.raw_lines.len();
        format!("{} line{}", lines, if lines == 1 { "" } else { "s" })
    } else {
        "No matches".to_string()
    };

    let grep_key = format!("{}-grep", tc.call_id);
    let expanded_all = !view.rich_ui_ref().is_output_collapsed(&grep_key, true);

    let recessed_bg = tokens.code_bg;
    let card_border = if tokens.is_dark {
        tokens.border_subtle.opacity(0.75)
    } else {
        tokens.border_strong.opacity(0.55)
    };
    let file_hdr_bg = if tokens.is_dark {
        Hsla::white().opacity(0.032)
    } else {
        Hsla::black().opacity(0.028)
    };
    let file_hdr_hover = if tokens.is_dark {
        Hsla::white().opacity(0.068)
    } else {
        Hsla::black().opacity(0.06)
    };
    let match_tint = tokens.accent.opacity(if tokens.is_dark { 0.20 } else { 0.15 });
    let toggle_hover = tokens.hover_bg;
    let can_collapse_header = !is_running && tc.expanded;

    let mut root = div()
        .id(SharedString::from(format!("rich-grep-{}", tc.call_id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .when(!hide_header, |outer| {
            // Clickable header row (suppressed when nested inside a WorkRunStep)
            outer.child(
                div()
                    .id(SharedString::from(format!("grep-hdr-{}", tc.call_id)))
                    .w_full()
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .when(can_collapse_header, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(row_hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_tool_expanded_pub(&call_id_toggle, cx);
                            }))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(can_collapse_header, |d| {
                                d.child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .flex_shrink_0(),
                                )
                            })
                            .child(if is_running {
                                render_working_ring(view.anim_phase_val(), 11.5, tokens)
                            } else {
                                Icon::new(IconName::Search)
                                    .size(px(12.0))
                                    .text_color(if is_failed {
                                        tokens.danger
                                    } else {
                                        tokens.accent
                                    })
                                    .flex_shrink_0()
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.6))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Grep"),
                            )
                            .when(!pattern.is_empty(), |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(4.5))
                                        .bg(tokens.accent.opacity(if tokens.is_dark {
                                            0.13
                                        } else {
                                            0.10
                                        }))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.accent)
                                        .child(pattern.clone()),
                                )
                            })
                            .when_some(rel_scope, |d, scope| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_faint)
                                        .child(format!("in {scope}")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.2))
                                    .text_color(tokens.text_faint)
                                    .child(summary_text.clone()),
                            )
                            .when(show_timings, |d| {
                                d.when_some(tc.duration_ms, |r, ms| {
                                    r.child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint.opacity(0.85))
                                            .child(format!("· {}", format_ms(ms))),
                                    )
                                })
                            }),
                    ),
            )
        });

    if !groups.is_empty() {
        let is_compact_preview = !hide_header && !tc.expanded && !expanded_all;
        let file_cap = if is_compact_preview {
            2
        } else if expanded_all {
            groups.len().min(20)
        } else {
            3
        };
        let total_line_budget = if is_compact_preview {
            6
        } else if expanded_all {
            60
        } else {
            18
        };
        let per_file_cap = if is_compact_preview {
            3
        } else if expanded_all {
            16
        } else {
            6
        };

        let mut remaining_budget = total_line_budget;
        let mut shown_lines = 0usize;
        let mut shown_files = 0usize;
        let mut cards_col = div().w_full().flex().flex_col().gap(px(4.5));

        for (file_idx, group) in groups.iter().take(file_cap).enumerate() {
            if remaining_budget == 0 {
                break;
            }
            let take_n = group.matches.len().min(per_file_cap).min(remaining_budget);
            if take_n == 0 {
                continue;
            }
            remaining_budget -= take_n;
            shown_lines += take_n;
            shown_files += 1;

            let full_rel_path = display_relative_path(&view.cwd, &group.path);
            // Strip repeated scope prefix from nested file headers to cut visual noise.
            let display_path = rel_scope
                .and_then(|scope| {
                    let prefix = scope.trim_end_matches('/');
                    full_rel_path
                        .strip_prefix(prefix)
                        .and_then(|r| r.strip_prefix('/'))
                })
                .unwrap_or(full_rel_path.as_str());
            let (dir_prefix, file_name) = split_dir_and_filename(display_path);
            let dir_owned = dir_prefix.to_string();
            let file_owned = file_name.to_string();
            let raw_group_path = group.path.clone();
            let first_hit_line = group.matches.first().map(|m| m.line_number);
            let match_count = group.matches.len();

            let file_card = div()
                .w_full()
                .rounded(px(7.5))
                .overflow_hidden()
                .bg(recessed_bg)
                .border_1()
                .border_color(card_border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "grep-file-{}-{file_idx}",
                            tc.call_id
                        )))
                        .cursor_pointer()
                        .w_full()
                        .px(px(9.0))
                        .py(px(4.5))
                        .bg(file_hdr_bg)
                        .border_b_1()
                        .border_color(card_border.opacity(0.65))
                        .hover(move |s| s.bg(file_hdr_hover))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(resolved) =
                                resolve_workspace_path_smart(&this.cwd, &raw_group_path)
                            {
                                if let Some(line) = first_hit_line {
                                    cx.emit(AgentPaneEvent::OpenFileAtLine {
                                        path: resolved,
                                        line,
                                    });
                                } else {
                                    cx.emit(AgentPaneEvent::OpenFile { path: resolved });
                                }
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.5))
                                .child(
                                    Icon::new(IconName::FileCode)
                                        .size(px(11.5))
                                        .text_color(tokens.text_muted)
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .flex()
                                        .items_center()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .when(!dir_owned.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_color(tokens.text_faint)
                                                    .child(dir_owned),
                                            )
                                        })
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(tokens.text)
                                                .child(file_owned),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .min_w(px(18.0))
                                .h(px(16.5))
                                .px(px(5.0))
                                .rounded_full()
                                .bg(tokens.accent.opacity(if tokens.is_dark { 0.16 } else { 0.12 }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(9.6))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.accent)
                                .child(match_count.to_string()),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .py(px(3.0))
                        .flex()
                        .flex_col()
                        .children(group.matches.iter().take(take_n).enumerate().map(
                            |(mi, m)| {
                                let clipped = clip_code_line_for_display(&m.content, 160);
                                let hit_ranges = compute_highlight_ranges(&clipped, pattern);
                                let code_fg = if m.is_context {
                                    tokens.text_faint
                                } else {
                                    tokens.text_muted
                                };
                                let hl_style = HighlightStyle {
                                    color: Some(tokens.accent),
                                    background_color: Some(match_tint),
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                };
                                let highlights: Vec<(Range<usize>, HighlightStyle)> =
                                    hit_ranges.into_iter().map(|r| (r, hl_style)).collect();
                                div()
                                    .w_full()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.8))
                                    .line_height(px(16.0))
                                    .child(
                                        div()
                                            .w(px(40.0))
                                            .flex_shrink_0()
                                            .text_right()
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint.opacity(0.75))
                                            .child(m.line_number.to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_color(code_fg)
                                            .child(
                                                SelectableText::new(
                                                    SharedString::from(format!(
                                                        "grep-ln-{}-{file_idx}-{mi}",
                                                        tc.call_id
                                                    )),
                                                    clipped,
                                                )
                                                .highlights(highlights)
                                                .in_paint_order(),
                                            ),
                                    )
                            },
                        )),
                );

            cards_col = cards_col.child(file_card);
        }

        root = root.child(cards_col);

        let hidden_lines = total_matches.saturating_sub(shown_lines);
        let hidden_files = file_count.saturating_sub(shown_files);
        let can_toggle = hidden_lines > 0 || expanded_all;
        if can_toggle {
            let toggle_key = grep_key.clone();
            let more_label = if !expanded_all {
                if hidden_files > 0 {
                    format!(
                        "+{hidden_lines} more match{} across {hidden_files} more file{}",
                        if hidden_lines == 1 { "" } else { "es" },
                        if hidden_files == 1 { "" } else { "s" }
                    )
                } else {
                    format!(
                        "+{hidden_lines} more match{}",
                        if hidden_lines == 1 { "" } else { "es" }
                    )
                }
            } else if hidden_lines > 0 {
                format!("Showing {shown_lines} of {total_matches} · Collapse")
            } else {
                "Collapse".to_string()
            };
            root = root.child(
                div()
                    .id(SharedString::from(format!("grep-toggle-{}", tc.call_id)))
                    .cursor_pointer()
                    .px(px(6.0))
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .hover(move |s| s.bg(toggle_hover))
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if !expanded_all {
                        tokens.accent
                    } else {
                        tokens.text_faint
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pause_transcript_tail_follow();
                        this.rich_ui_mut()
                            .toggle_output_collapsed(toggle_key.clone(), true);
                        cx.notify();
                    }))
                    .child(more_label)
                    .child(
                        Icon::new(if !expanded_all {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronUp
                        })
                        .size(px(10.5)),
                    ),
            );
        }
    } else if !parsed.raw_lines.is_empty() {
        let total_raw_lines = parsed.raw_lines.len();
        let preview_cap = if expanded_all {
            60
        } else if !hide_header && !tc.expanded {
            4
        } else {
            10
        };
        let shown = total_raw_lines.min(preview_cap);
        let preview_raw = parsed.raw_lines[..shown]
            .iter()
            .map(|l| clip_code_line_for_display(l, 160))
            .collect::<Vec<_>>()
            .join("\n");
        let hidden_raw = total_raw_lines.saturating_sub(shown);
        let can_toggle = hidden_raw > 0 || expanded_all;
        let toggle_key = grep_key.clone();

        root = root.child(
            div()
                .w_full()
                .rounded(px(7.5))
                .overflow_hidden()
                .bg(recessed_bg)
                .border_1()
                .border_color(card_border)
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.5))
                        .overflow_x_scrollbar()
                        .whitespace_nowrap()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.8))
                        .line_height(px(16.0))
                        .text_color(tokens.text_muted)
                        .child(
                            SelectableText::new(
                                SharedString::from(format!(
                                    "grep-raw-txt-{}-{}",
                                    tc.call_id,
                                    if expanded_all { "e" } else { "c" }
                                )),
                                preview_raw,
                            )
                            .in_paint_order(),
                        ),
                )
                .when(can_toggle, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("grep-raw-toggle-{}", tc.call_id)))
                            .cursor_pointer()
                            .w_full()
                            .px(px(10.0))
                            .py(px(4.0))
                            .border_t_1()
                            .border_color(card_border.opacity(0.6))
                            .hover(move |s| s.bg(toggle_hover))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(10.4))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if !expanded_all {
                                tokens.accent
                            } else {
                                tokens.text_faint
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pause_transcript_tail_follow();
                                this.rich_ui_mut()
                                    .toggle_output_collapsed(toggle_key.clone(), true);
                                cx.notify();
                            }))
                            .child(if !expanded_all {
                                format!(
                                    "+{hidden_raw} more line{}",
                                    if hidden_raw == 1 { "" } else { "s" }
                                )
                            } else {
                                "Collapse".to_string()
                            })
                            .child(
                                Icon::new(if !expanded_all {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronUp
                                })
                                .size(px(10.5)),
                            ),
                    )
                }),
        );
    } else if hide_header {
        root = root.child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(recessed_bg)
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(summary_text),
        );
    }

    root.into_any_element()
}

pub fn render_rich_read_card(
    view: &AgentPaneView,
    tc: &AgentToolCall,
    hide_header: bool,
    force_framed: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<AgentPaneView>,
) -> AnyElement {
    let show_timings = cx.global::<AppThemeState>().settings.agent_show_tool_timings;
    let is_running = tc.status == AgentToolStatus::Running;
    let is_failed = tc.status == AgentToolStatus::Failed;

    let row_hover_bg = tokens.hover_bg;
    let path_hover_bg = tokens.hover_bg;
    let call_id_toggle = tc.call_id.clone();

    // Completed Read defaults to a crisp 1-line row outside FramedCards and WorkRunStep bodies.
    let show_body = hide_header || tc.expanded || force_framed;
    if !show_body {
        // Skip parsing numbered read lines / stripping ANSI completely when collapsed!
        let cached = {
            let sig_len = tc.input_json.len().wrapping_add(tc.output_text.len());
            let sig_hash = deterministic_hash(&(
                tc.input_json.as_str(),
                tc.output_text.as_str(),
                tc.title.as_str(),
                tc.file_path.as_deref(),
            ));
            let cache = view.rich_ui_ref().read_card_cache.borrow();
            cache
                .get(&tc.call_id)
                .filter(|(c_len, c_hash, _)| *c_len == sig_len && *c_hash == sig_hash)
                .map(|(_, _, card)| Arc::clone(card))
        };

        let (raw_path_click, rel_path, dir_owned, file_owned, first_line_num, meta_label) =
            if let Some(parsed) = cached {
                let total_lines = parsed.lines.len();
                let meta = if is_running {
                    "Reading…".to_string()
                } else if total_lines > 0 {
                    let lines_str = format!(
                        "{total_lines} line{}",
                        if total_lines == 1 { "" } else { "s" }
                    );
                    if let Some(rng) = parsed.range_label.as_deref() {
                        format!("{rng} · {lines_str}")
                    } else {
                        lines_str
                    }
                } else {
                    parsed.range_label.clone().unwrap_or_default()
                };
                (
                    parsed.raw_path.clone(),
                    parsed.rel_path.clone(),
                    parsed.dir_prefix.clone(),
                    parsed.file_name.clone(),
                    parsed.first_line_num,
                    meta,
                )
            } else {
                let parsed_input = serde_json::from_str::<serde_json::Value>(&tc.input_json).ok();
                let raw_path = tc
                    .file_path
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        parsed_input.as_ref().and_then(|v| {
                            extract_json_string_field(v, &["path", "file_path", "file", "target"])
                        })
                    })
                    .or_else(|| {
                        let t = tc.title.trim();
                        (!t.is_empty() && !t.eq_ignore_ascii_case(&tc.name)).then(|| t.to_string())
                    })
                    .unwrap_or_default();
                let range_from_input = extract_path_line_range_suffix(&raw_path);
                let rel_path = display_relative_path(&view.cwd, &raw_path);
                let (dir_s, file_s) = split_dir_and_filename(&rel_path);
                let first_line_num = tc
                    .output_text
                    .lines()
                    .next()
                    .and_then(|l| parse_explicit_read_line(l).map(|(n, _, _)| n));
                let total_lines = fast_count_lines(tc.output_text.trim());
                let meta = if is_running {
                    "Reading…".to_string()
                } else if total_lines > 0 {
                    let lines_str = format!(
                        "{total_lines} line{}",
                        if total_lines == 1 { "" } else { "s" }
                    );
                    if let Some(rng) = range_from_input.as_deref() {
                        format!("{rng} · {lines_str}")
                    } else {
                        lines_str
                    }
                } else {
                    range_from_input.unwrap_or_default()
                };
                (
                    raw_path,
                    rel_path.clone(),
                    dir_s.to_string(),
                    file_s.to_string(),
                    first_line_num,
                    meta,
                )
            };

        let lower_name = file_owned.to_ascii_lowercase();
        let file_icon = if lower_name.ends_with(".md")
            || lower_name.ends_with(".mdx")
            || lower_name.ends_with(".txt")
            || lower_name.ends_with(".pdf")
        {
            IconName::FileText
        } else {
            IconName::FileCode
        };

        return div()
            .id(SharedString::from(format!("read-row-{}", tc.call_id)))
            .cursor_pointer()
            .w_full()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .hover(move |s| s.bg(row_hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_tool_expanded_pub(&call_id_toggle, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(if is_running {
                        render_working_ring(view.anim_phase_val(), 11.5, tokens)
                    } else {
                        Icon::new(file_icon)
                            .size(px(11.5))
                            .text_color(if is_failed {
                                tokens.danger
                            } else {
                                tokens.text_muted
                            })
                            .flex_shrink_0()
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("Read"),
                    )
                    .when(!rel_path.is_empty(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("read-row-open-{}", tc.call_id)))
                                .cursor_pointer()
                                .min_w_0()
                                .truncate()
                                .px(px(4.5))
                                .py(px(0.5))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(path_hover_bg))
                                .flex()
                                .items_center()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(resolved) =
                                        resolve_workspace_path_smart(&this.cwd, &raw_path_click)
                                    {
                                        if let Some(line) = first_line_num.filter(|&n| n > 1) {
                                            cx.emit(AgentPaneEvent::OpenFileAtLine {
                                                path: resolved,
                                                line,
                                            });
                                        } else {
                                            cx.emit(AgentPaneEvent::OpenFile { path: resolved });
                                        }
                                    }
                                }))
                                .when(!dir_owned.is_empty(), |p| {
                                    p.child(div().text_color(tokens.text_faint).child(dir_owned))
                                })
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(file_owned),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(!meta_label.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.2))
                                .text_color(tokens.text_faint)
                                .child(meta_label),
                        )
                    })
                    .when(show_timings, |d| {
                        d.when_some(tc.duration_ms, |r, ms| {
                            r.child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint.opacity(0.85))
                                    .child(format!("· {}", format_ms(ms))),
                            )
                        })
                    })
                    .when(!is_running, |d| {
                        d.child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(10.5))
                                .text_color(tokens.text_faint),
                        )
                    }),
            )
            .into_any_element();
    }

    let parsed = view.rich_ui_ref().cached_parsed_read(tc, &view.cwd);
    let raw_path = &parsed.raw_path;
    let rel_path = &parsed.rel_path;
    let dir_owned = parsed.dir_prefix.clone();
    let file_owned = parsed.file_name.clone();
    let lines = &parsed.lines;
    let total_lines = lines.len();

    let meta_label = if is_running {
        "Reading…".to_string()
    } else if total_lines > 0 {
        let lines_str = format!(
            "{total_lines} line{}",
            if total_lines == 1 { "" } else { "s" }
        );
        if let Some(rng) = parsed.range_label.as_deref() {
            format!("{rng} · {lines_str}")
        } else {
            lines_str
        }
    } else {
        parsed.range_label.clone().unwrap_or_default()
    };

    let lower_name = file_owned.to_ascii_lowercase();
    let file_icon = if lower_name.ends_with(".md")
        || lower_name.ends_with(".mdx")
        || lower_name.ends_with(".txt")
        || lower_name.ends_with(".pdf")
    {
        IconName::FileText
    } else {
        IconName::FileCode
    };
    let read_lang = infer_lang_from_filename(&file_owned);
    let raw_path_click = raw_path.clone();
    let first_line_num = parsed.first_line_num;

    let read_key = format!("{}-read", tc.call_id);
    let expanded_all = !view.rich_ui_ref().is_output_collapsed(&read_key, true);

    let recessed_bg = tokens.code_bg;
    let accent_stripe = tokens.accent.opacity(if tokens.is_dark { 0.55 } else { 0.48 });
    let toggle_hover = tokens.hover_bg;
    let divider_c = tokens.border_subtle;
    let can_collapse_header = !is_running && tc.expanded;
    let raw_path_full = raw_path.clone();

    let mut root = div()
        .id(SharedString::from(format!("rich-read-{}", tc.call_id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.5))
        .when(!hide_header, |outer| {
            outer.child(
                div()
                    .id(SharedString::from(format!("read-hdr-{}", tc.call_id)))
                    .w_full()
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .when(can_collapse_header, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(row_hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_tool_expanded_pub(&call_id_toggle, cx);
                            }))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(can_collapse_header, |d| {
                                d.child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .flex_shrink_0(),
                                )
                            })
                            .child(if is_running {
                                render_working_ring(view.anim_phase_val(), 11.5, tokens)
                            } else {
                                Icon::new(file_icon)
                                    .size(px(12.0))
                                    .text_color(if is_failed {
                                        tokens.danger
                                    } else {
                                        tokens.accent
                                    })
                                    .flex_shrink_0()
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.6))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child("Read"),
                            )
                            .when(!rel_path.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("read-open-{}", tc.call_id)))
                                        .cursor_pointer()
                                        .min_w_0()
                                        .truncate()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.5))
                                        .hover(move |s| s.bg(path_hover_bg))
                                        .flex()
                                        .items_center()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.0))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(resolved) = resolve_workspace_path_smart(
                                                &this.cwd,
                                                &raw_path_click,
                                            ) {
                                                if let Some(line) =
                                                    first_line_num.filter(|&n| n > 1)
                                                {
                                                    cx.emit(AgentPaneEvent::OpenFileAtLine {
                                                        path: resolved,
                                                        line,
                                                    });
                                                } else {
                                                    cx.emit(AgentPaneEvent::OpenFile {
                                                        path: resolved,
                                                    });
                                                }
                                            }
                                        }))
                                        .when(!dir_owned.is_empty(), |p| {
                                            p.child(
                                                div()
                                                    .text_color(tokens.text_faint)
                                                    .child(dir_owned),
                                            )
                                        })
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child(file_owned),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(!meta_label.is_empty(), |d| {
                                d.child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.2))
                                        .text_color(tokens.text_faint)
                                        .child(meta_label.clone()),
                                )
                            })
                            .when(show_timings, |d| {
                                d.when_some(tc.duration_ms, |r, ms| {
                                    r.child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint.opacity(0.85))
                                            .child(format!("· {}", format_ms(ms))),
                                    )
                                })
                            }),
                    ),
            )
        });

    if total_lines > 0 {
        let preview_cap = if !hide_header && !tc.expanded && !expanded_all {
            3
        } else if expanded_all {
            120
        } else {
            40
        };
        let shown = total_lines.min(preview_cap);
        let hidden_lines = total_lines.saturating_sub(shown);
        let can_toggle = hidden_lines > 0 || expanded_all;
        let toggle_key = read_key.clone();
        let hl_theme = cx.theme().highlight_theme.clone();

        root = root.child(
            div()
                .w_full()
                .rounded(px(7.5))
                .overflow_hidden()
                .bg(recessed_bg)
                .flex()
                .flex_row()
                .child(div().w(px(2.0)).flex_shrink_0().bg(accent_stripe))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .py(px(4.5))
                                .flex()
                                .flex_col()
                                .children(lines.iter().take(shown).enumerate().map(
                                    |(li, (num, text))| {
                                        let clipped = clip_code_line_for_display(text, 160);
                                        let highlights = if li < INITIAL_HIGHLIGHT_LINES
                                            && num.is_some()
                                            && read_lang != "text"
                                        {
                                            let (capped, spans) =
                                                highlight_line_memoized(read_lang, &clipped);
                                            resolve_line_highlight_styles(
                                                &spans,
                                                capped.len(),
                                                &hl_theme,
                                            )
                                        } else {
                                            Vec::new()
                                        };
                                        div()
                                            .w_full()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.8))
                                            .line_height(px(15.8))
                                            .child(
                                                div()
                                                    .w(px(36.0))
                                                    .flex_shrink_0()
                                                    .text_right()
                                                    .text_size(px(10.0))
                                                    .text_color(tokens.text_faint.opacity(0.75))
                                                    .child(
                                                        num.map(|n| n.to_string())
                                                            .unwrap_or_default(),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_color(if num.is_some() {
                                                        tokens.text_muted
                                                    } else {
                                                        tokens.text_faint
                                                    })
                                                    .child(
                                                        SelectableText::new(
                                                            SharedString::from(format!(
                                                                "read-ln-{}-{li}",
                                                                tc.call_id
                                                            )),
                                                            clipped,
                                                        )
                                                        .highlights(highlights)
                                                        .in_paint_order(),
                                                    ),
                                            )
                                    },
                                )),
                        )
                        .when(can_toggle, |d| {
                            d.child(
                                div()
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .border_t_1()
                                    .border_color(divider_c)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "read-toggle-{}",
                                                tc.call_id
                                            )))
                                            .cursor_pointer()
                                            .px(px(4.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .hover(move |s| s.bg(toggle_hover))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.5))
                                            .text_size(px(10.4))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if !expanded_all {
                                                tokens.accent
                                            } else {
                                                tokens.text_faint
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.pause_transcript_tail_follow();
                                                this.rich_ui_mut()
                                                    .toggle_output_collapsed(toggle_key.clone(), true);
                                                cx.notify();
                                            }))
                                            .child(if !expanded_all {
                                                format!(
                                                    "+{hidden_lines} more line{}",
                                                    if hidden_lines == 1 { "" } else { "s" }
                                                )
                                            } else if hidden_lines > 0 {
                                                format!("Showing {shown} of {total_lines} · Collapse")
                                            } else {
                                                "Collapse".to_string()
                                            })
                                            .child(
                                                Icon::new(if !expanded_all {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronUp
                                                })
                                                .size(px(10.5)),
                                            ),
                                    )
                                    .when(!raw_path_full.is_empty(), |r| {
                                        r.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "read-open-full-{}",
                                                    tc.call_id
                                                )))
                                                .cursor_pointer()
                                                .text_size(px(10.2))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text_muted)
                                                .hover(|s| s.text_color(tokens.text))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(resolved) =
                                                        resolve_workspace_path_smart(
                                                            &this.cwd,
                                                            &raw_path_full,
                                                        )
                                                    {
                                                        cx.emit(AgentPaneEvent::OpenFile {
                                                            path: resolved,
                                                        });
                                                    }
                                                }))
                                                .child("Open file"),
                                        )
                                    }),
                            )
                        }),
                ),
        );
    } else if hide_header {
        root = root.child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(recessed_bg)
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(tokens.text_faint)
                .child(if is_running {
                    "Reading…".to_string()
                } else if !meta_label.is_empty() {
                    meta_label
                } else {
                    "No content".to_string()
                }),
        );
    }

    root.into_any_element()
}

// ── Path Resolution Helper ────────────────────────────────────────────────────

fn percent_decode_local_target(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn clean_local_link_path(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c| matches!(c, '`' | '"' | '\'' | '(' | ')'));
    if let Some(rest) = s
        .strip_prefix("termemu-file://")
        .or_else(|| s.strip_prefix("termemu-dir://"))
        .or_else(|| s.strip_prefix("file://"))
    {
        s = rest;
    }
    if let Some((base, _)) = s.split_once("#L") {
        s = base;
    }
    let decoded = percent_decode_local_target(s);
    let mut trimmed = decoded.as_str();
    if let Some(idx) = trimmed.rfind(':') {
        let suffix = &trimmed[idx + 1..];
        if !suffix.is_empty()
            && suffix
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | ','))
        {
            trimmed = &trimmed[..idx];
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    trimmed.to_string()
}

/// Resolves a clicked file or directory link against `cwd`:
/// 1. Exact absolute or `cwd`-relative path.
/// 2. 1-level child sub-repo match (`cwd/<subrepo>/<rel>`).
/// 3. Fast bounded BFS suffix match under `cwd` (depth ≤ 6, skipping build/vendor dirs) so
///    short mentions like `PatientQAPanel.tsx` or `routes/patients.ts` open the exact file.
fn resolve_workspace_path_smart(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let cleaned = clean_local_link_path(raw);
    if cleaned.is_empty() {
        return None;
    }
    let target = PathBuf::from(&cleaned);
    if target.is_absolute() {
        return (target.is_file() || target.is_dir()).then_some(target);
    }
    let direct = cwd.join(&target);
    if direct.is_file() || direct.is_dir() {
        return Some(direct);
    }

    // Try 1-level subrepo roots first (e.g. multi-repo workspace `aira-workspace/<repo>/<rel>`).
    if let Ok(entries) = fs::read_dir(cwd) {
        for entry in entries.flatten().take(48) {
            let sub = entry.path();
            if sub.is_dir() {
                let cand = sub.join(&target);
                if cand.is_file() || cand.is_dir() {
                    return Some(cand);
                }
            }
        }
    }

    // Bounded BFS suffix match under `cwd` (runs only on user click, never during render).
    let want_dir = raw.trim().starts_with("termemu-dir://") || cleaned.ends_with('/');
    let rel_clean = Path::new(cleaned.trim_end_matches('/'));
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((cwd.to_path_buf(), 0));
    let mut visited = 0usize;
    const MAX_VISITED: usize = 6_000;
    const MAX_DEPTH: usize = 6;

    while let Some((dir, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || visited >= MAX_VISITED {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            let p = entry.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if matches!(
                name,
                ".git"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "venv"
                    | "dist"
                    | "build"
                    | ".next"
                    | "__pycache__"
                    | ".cache"
            ) {
                continue;
            }
            let is_dir = p.is_dir();
            if p.ends_with(rel_clean) && (!want_dir || is_dir) {
                return Some(p);
            }
            if is_dir && depth < MAX_DEPTH {
                queue.push_back((p, depth + 1));
            }
        }
    }
    None
}

fn find_workspace_path_in_label(cwd: &Path, label: &str) -> Option<PathBuf> {
    for tok in label.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';')) {
        let clean = tok.trim_matches(|c| matches!(c, '`' | '"' | '\'' | ':'));
        if clean.is_empty() || (!clean.contains('.') && !clean.contains('/')) {
            continue;
        }
        let direct = cwd.join(clean);
        if direct.is_file() || direct.is_dir() {
            return Some(direct);
        }
        // Try crates/term_app/src/<tok> and crates/term_core/src/<tok>
        for sub in ["crates/term_app/src", "crates/term_core/src", "src"] {
            let cand = cwd.join(sub).join(clean);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn inline_python_runner_streams_stdout_and_reports_exit_code() {
        let dir = std::env::temp_dir().join(format!(
            "termemu-rich-run-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let mut ui = RichBlockUiState::default();
        ui.start_script_run(
            "blk-1".to_string(),
            ScriptRunner::Python,
            "print('hello-chart')\nprint(2 + 40)".to_string(),
            dir.clone(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.has_running_scripts() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let run = ui.code_runs.get("blk-1").expect("run exists");
        assert_eq!(run.current_status(), ScriptRunStatus::Completed);
        assert_eq!(run.current_exit_code(), Some(0));
        let out = run.current_output();
        assert!(out.contains("hello-chart"), "unexpected stdout: {out:?}");
        assert!(out.contains("42"), "unexpected stdout: {out:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_reusable_script_with_collision_suffix_and_toggles_collapse() {
        let dir = std::env::temp_dir().join(format!(
            "termemu-rich-save-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let mut ui = RichBlockUiState::default();
        let p1 = ui
            .save_script_to_workspace("b1", "analyze.py", "print(1)", &dir)
            .expect("save first");
        assert_eq!(p1, dir.join(".termemu/scripts/analyze.py"));
        let p2 = ui
            .save_script_to_workspace("b2", "analyze.py", "print(2)", &dir)
            .expect("save second");
        assert_eq!(p2, dir.join(".termemu/scripts/analyze_2.py"));

        assert!(!ui.is_code_collapsed("b1", false));
        ui.toggle_code_collapsed("b1".to_string(), false);
        assert!(ui.is_code_collapsed("b1", false));
        assert!(!ui.is_code_collapsed("b2", false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_nested_workspace_files_with_line_anchors() {
        let root = std::env::temp_dir().join(format!(
            "termemu-smart-path-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let nested = root.join("subrepo/src/routes/patients.ts");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&nested, "export const ok = true;").unwrap();

        let found_by_suffix =
            resolve_workspace_path_smart(&root, "termemu-file://routes/patients.ts#L12");
        assert_eq!(found_by_suffix.as_deref(), Some(nested.as_path()));
        let found_by_name = resolve_workspace_path_smart(&root, "termemu-file://patients.ts");
        assert_eq!(found_by_name.as_deref(), Some(nested.as_path()));
        let found_dir = resolve_workspace_path_smart(&root, "termemu-dir://subrepo/src/");
        assert_eq!(found_dir, Some(root.join("subrepo/src")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slice_preview_lines_handles_head_tail_and_long_lines() {
        let sample = "line1\nline2\nline3\nline4\nline5\nline6";
        assert_eq!(slice_preview_lines(sample, 3, false), "line1\nline2\nline3");
        assert_eq!(slice_preview_lines(sample, 3, true), "line4\nline5\nline6");
        let wide = "a".repeat(200);
        let clipped = slice_preview_lines(&wide, 2, false);
        assert_eq!(clipped.chars().count(), 140);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn key_belongs_to_item_matches_delimiters_without_prefix_leak() {
        assert!(key_belongs_to_item("msg-1", "msg-1"));
        assert!(key_belongs_to_item("msg-1-seg-0", "msg-1"));
        assert!(key_belongs_to_item("msg-1:extra", "msg-1"));
        assert!(key_belongs_to_item("code:msg-1-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("msg-10-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("code:msg-10-seg-0", "msg-1"));
        assert!(!key_belongs_to_item("msg-2-seg-0", "msg-1"));

        assert!(key_belongs_to_item("tool-call_1", "call_1"));
        assert!(key_belongs_to_item("tool-script-call_1", "call_1"));
        assert!(key_belongs_to_item("io-in-call_1", "call_1"));
        assert!(key_belongs_to_item("io-out-call_1", "call_1"));
        assert!(key_belongs_to_item("code:tool-script-call_1", "call_1"));
        assert!(!key_belongs_to_item("tool-call_10", "call_1"));
        assert!(!key_belongs_to_item("msg-1-seg-0", ""));
    }

    #[test]
    fn item_ui_hash_is_deterministic_order_independent_and_isolated() {
        let mut ui_a = RichBlockUiState::default();
        let mut ui_b = RichBlockUiState::default();

        assert_eq!(ui_a.item_ui_hash("msg-1"), 0);
        assert_eq!(ui_a.item_ui_hash("msg-10"), 0);

        // Insert identical state in opposite orders to verify order-independence.
        ui_a.code_collapsed.insert("msg-1-seg-0".to_string(), true);
        ui_a.code_collapsed.insert("msg-1-seg-1".to_string(), false);
        ui_a.chart_hidden_series
            .insert("msg-1-seg-2".to_string(), [0usize, 2, 5].into_iter().collect());
        ui_a.diagram_zoom.insert("msg-1-seg-3".to_string(), 1.25);
        ui_a.diagram_direction_override
            .insert("msg-1-seg-3".to_string(), DiagramDirection::TopDown);
        ui_a.chart_view_override
            .insert("msg-1-seg-2".to_string(), ChartViewMode::Table);

        ui_b.chart_view_override
            .insert("msg-1-seg-2".to_string(), ChartViewMode::Table);
        ui_b.diagram_direction_override
            .insert("msg-1-seg-3".to_string(), DiagramDirection::TopDown);
        ui_b.diagram_zoom.insert("msg-1-seg-3".to_string(), 1.25);
        ui_b.chart_hidden_series
            .insert("msg-1-seg-2".to_string(), [5usize, 0, 2].into_iter().collect());
        ui_b.code_collapsed.insert("msg-1-seg-1".to_string(), false);
        ui_b.code_collapsed.insert("msg-1-seg-0".to_string(), true);

        let h_msg1_before = ui_a.item_ui_hash("msg-1");
        assert_ne!(h_msg1_before, 0);
        assert_eq!(h_msg1_before, ui_b.item_ui_hash("msg-1"));
        assert_eq!(ui_a.item_ui_hash("msg-10"), 0);
        assert_eq!(ui_a.item_ui_hash("call_1"), 0);

        // Toggling a sibling item must not affect msg-1's hash.
        ui_a.toggle_code_collapsed("msg-10-seg-0".to_string(), false);
        ui_a.toggle_output_collapsed("io-in-call_1".to_string(), true);
        assert_eq!(ui_a.item_ui_hash("msg-1"), h_msg1_before);
        let h_msg10 = ui_a.item_ui_hash("msg-10");
        let h_call1 = ui_a.item_ui_hash("call_1");
        assert_ne!(h_msg10, 0);
        assert_ne!(h_call1, 0);
        assert_eq!(ui_a.item_ui_hash("call_10"), 0);

        // Toggling a card inside msg-1 changes ONLY msg-1's hash.
        ui_a.toggle_code_collapsed("msg-1-seg-0".to_string(), true);
        assert_ne!(ui_a.item_ui_hash("msg-1"), h_msg1_before);
        assert_eq!(ui_a.item_ui_hash("msg-10"), h_msg10);
        assert_eq!(ui_a.item_ui_hash("call_1"), h_call1);
    }

    #[test]
    fn parse_grep_output_groups_handles_standard_omp_and_heading_formats() {
        // 1. Standard ripgrep path:line:text and path:line-context
        let std_out = "\
crates/term_app/src/agent_pane.rs:42:fn render_grep() {
crates/term_app/src/agent_pane.rs:43-    let x = 1;
crates/term_core/src/lib.rs:10:pub mod agent;";
        let std_groups = parse_grep_output_groups(std_out);
        assert_eq!(std_groups.len(), 2);
        assert_eq!(std_groups[0].path, "crates/term_app/src/agent_pane.rs");
        assert_eq!(std_groups[0].matches.len(), 2);
        assert_eq!(std_groups[0].matches[0].line_number, 42);
        assert_eq!(std_groups[0].matches[0].content, "fn render_grep() {");
        assert!(!std_groups[0].matches[0].is_context);
        assert_eq!(std_groups[0].matches[1].line_number, 43);
        assert!(std_groups[0].matches[1].is_context);
        assert_eq!(std_groups[1].path, "crates/term_core/src/lib.rs");
        assert_eq!(std_groups[1].matches[0].line_number, 10);

        // 2. OMP grouped ripgrep format (# dir/, ## file, ## subdir/, ### file, *line|text)
        let omp_out = "\
# crates/term_app/src/
## agent_pane.rs
*101|pub enum AgentPaneEvent {
...
 463|impl EventEmitter<AgentPaneEvent> for AgentPaneView {}
## automations/
### calendar_view.rs
*6|use crate::theme::AppThemeState;
More than 50 matches; grep keeps the first 50 in a file.";
        let omp_groups = parse_grep_output_groups(omp_out);
        assert_eq!(omp_groups.len(), 2);
        assert_eq!(omp_groups[0].path, "crates/term_app/src/agent_pane.rs");
        assert_eq!(omp_groups[0].matches.len(), 2);
        assert_eq!(omp_groups[0].matches[0].line_number, 101);
        assert_eq!(omp_groups[0].matches[0].content, "pub enum AgentPaneEvent {");
        assert_eq!(omp_groups[0].matches[1].line_number, 463);
        assert_eq!(
            omp_groups[1].path,
            "crates/term_app/src/automations/calendar_view.rs"
        );
        assert_eq!(omp_groups[1].matches[0].line_number, 6);

        // 3. Heading format (path\nline:content)
        let heading_out = "\
src/utils.rs
12:pub fn helper() {}
18:pub fn other() {}

src/main.rs
5:fn main() {}";
        let heading_groups = parse_grep_output_groups(heading_out);
        assert_eq!(heading_groups.len(), 2);
        assert_eq!(heading_groups[0].path, "src/utils.rs");
        assert_eq!(heading_groups[0].matches.len(), 2);
        assert_eq!(heading_groups[1].path, "src/main.rs");
        assert_eq!(heading_groups[1].matches[0].line_number, 5);
    }

    #[test]
    fn parse_numbered_read_lines_handles_pipes_tabs_colons_and_plain() {
        let pipe = "10|fn foo() {\n11|    bar()\n12|}\n[Showing lines 10-12 of 50]";
        let parsed_pipe = parse_numbered_read_lines(pipe);
        assert_eq!(parsed_pipe[0], (Some(10), "fn foo() {".to_string()));
        assert_eq!(parsed_pipe[1], (Some(11), "    bar()".to_string()));
        assert_eq!(parsed_pipe[2], (Some(12), "}".to_string()));
        assert_eq!(
            parsed_pipe[3],
            (None, "[Showing lines 10-12 of 50]".to_string())
        );

        let tabbed = "  1\talpha\n  2\tbeta";
        assert_eq!(
            parse_numbered_read_lines(tabbed),
            vec![
                (Some(1), "alpha".to_string()),
                (Some(2), "beta".to_string())
            ]
        );

        let colon = "42: let a = 1;\n43: let b = 2;";
        assert_eq!(
            parse_numbered_read_lines(colon),
            vec![
                (Some(42), "let a = 1;".to_string()),
                (Some(43), "let b = 2;".to_string())
            ]
        );

        let plain = "fn main() {\n    8080: true\n}";
        assert_eq!(
            parse_numbered_read_lines(plain),
            vec![
                (Some(1), "fn main() {".to_string()),
                (Some(2), "    8080: true".to_string()),
                (Some(3), "}".to_string())
            ]
        );
    }

    #[test]
    fn inject_visible_heading_hashes_transforms_atx_headings_and_skips_fences() {
        let md = "\
# Overview
Some prose with #hashtag untouched.
## Details
```markdown
## Inside Backtick Fence
### Still Inside
```
~~~bash
# Inside Tilde Fence
~~~
### After Fences";
        let transformed = inject_visible_heading_hashes(md);
        let expected = "\
# \\# Overview
Some prose with #hashtag untouched.
## \\#\\# Details
```markdown
## Inside Backtick Fence
### Still Inside
```
~~~bash
# Inside Tilde Fence
~~~
### \\#\\#\\# After Fences";
        assert_eq!(transformed, expected);
    }

    #[test]
    fn extracts_line_numbers_and_strips_grep_col_noise() {
        assert_eq!(extract_link_line_number("termemu-file://foo.rs#L42"), Some(42));
        assert_eq!(extract_link_line_number("termemu-file://foo.rs#L44-71"), Some(44));
        assert_eq!(extract_link_line_number("src/main.rs:128"), Some(128));
        assert_eq!(extract_link_line_number("src/main.rs"), None);
        assert_eq!(
            strip_grep_col_noise("some matched text [col 1500]").as_ref(),
            "some matched text"
        );
        assert_eq!(
            strip_grep_col_noise("normal array[0]").as_ref(),
            "normal array[0]"
        );
        assert!(key_belongs_to_item("tool-script-call1-out-chart", "call1"));
    }

    #[test]
    fn summarize_shell_command_skips_setup_boilerplate() {
        let script = "export PATH=\"$HOME/.local/bin:/opt/homebrew/bin:$PATH\"\nego-browser nodejs <<'EOF'\nconst NAME = \"demo\";\nEOF";
        assert_eq!(
            summarize_shell_command(
                script,
                Some("export PATH=\"$HOME/.local/bin:/opt/homebrew/bin:$PATH\""),
                "bash",
            ),
            "ego-browser nodejs <<'EOF'"
        );
        // Preserves explicit human intent when it isn't boilerplate
        assert_eq!(
            summarize_shell_command(script, Some("Run login validation"), "bash"),
            "Run login validation"
        );
        // Skips comments, set -euo pipefail, bare cd
        let multi = "#!/usr/bin/env bash\nset -euo pipefail\ncd /tmp\ncargo test -p term_app";
        assert_eq!(
            summarize_shell_command(multi, None, "bash"),
            "cargo test -p term_app"
        );
        // Falls back to first non-empty line if everything is boilerplate
        assert_eq!(
            summarize_shell_command("export FOO=1", None, "bash"),
            "export FOO=1"
        );
    }

    #[test]
    fn extract_shell_error_snippet_skips_exit_code_marker() {
        let out = "ego's nodejs process exited with code 1.\n\n[exit code 1]\n";
        assert_eq!(
            extract_shell_error_snippet(out).as_deref(),
            Some("ego's nodejs process exited with code 1.")
        );
        assert_eq!(
            extract_shell_error_snippet("[exit code 2]").as_deref(),
            Some("[exit code 2]")
        );
        assert_eq!(extract_shell_error_snippet("   \n  "), None);
    }

    #[test]
    fn split_highlight_matches_highlights_case_insensitively_and_safely() {
        let spans = split_highlight_matches("pub fn Render_Grep_Card()", "render_grep");
        assert_eq!(
            spans,
            vec![("pub fn ", false), ("Render_Grep", true), ("_Card()", false)]
        );
        // UTF-8 safety with multi-byte characters around match
        let utf8_spans = split_highlight_matches("émoji 🚀 fooBar baz", "foobar");
        assert_eq!(
            utf8_spans,
            vec![("émoji 🚀 ", false), ("fooBar", true), (" baz", false)]
        );
    }

    #[test]
    fn chunk_cache_reuses_closed_chunks_on_streaming_append_and_holds_unclosed_mermaid() {
        let ui = RichBlockUiState::default();
        let cwd = Path::new("");

        let base = "First closed paragraph.\n\n```rust\nfn stable() -> usize { 42 }\n```\n\n";
        let frame1 = format!("{base}Tail token 1");
        let segs1 = ui.cached_parse_rich_markdown_streaming("msg-s", &frame1, cwd, false, true);
        assert_eq!(segs1.len(), 3);
        let (hits1, misses1) = ui.chunk_md_cache_stats();
        assert_eq!(hits1, 0);
        assert_eq!(misses1, 3);

        // Appending more tokens to the tail hits cache on BOTH closed earlier chunks and ONLY
        // reparses the 1 open tail chunk!
        let frame2 = format!("{base}Tail token 1 and token 2");
        let segs2 = ui.cached_parse_rich_markdown_streaming("msg-s", &frame2, cwd, false, true);
        assert_eq!(segs2.len(), 3);
        let (hits2, misses2) = ui.chunk_md_cache_stats();
        assert_eq!(hits2, 2, "both closed chunks must hit cache in O(1)");
        assert_eq!(misses2, 4, "only the 1 open tail chunk may miss");

        // Unclosed mermaid fence at tail stays plain Code while streaming, then promotes on close
        let frame3 = format!("{base}```mermaid\nflowchart LR\n  A --> B");
        let segs3 = ui.cached_parse_rich_markdown_streaming("msg-s", &frame3, cwd, false, true);
        assert!(matches!(segs3.last(), Some(RichMarkdownSegment::Code(_))));
        let (hits3, misses3) = ui.chunk_md_cache_stats();
        assert_eq!(hits3, 4);
        assert_eq!(misses3, 5);

        let frame4 = format!("{frame3}\n```");
        let segs4 = ui.cached_parse_rich_markdown_streaming("msg-s", &frame4, cwd, false, true);
        assert!(matches!(
            segs4.last(),
            Some(RichMarkdownSegment::Diagram(DiagramBlock::Ready { .. }))
        ));
    }

    #[test]
    fn cap_highlight_line_and_512_line_window_prevent_oversized_lexing() {
        // Short line borrows without allocation
        let short = "let answer = 42;";
        assert!(matches!(cap_highlight_line(short), Cow::Borrowed(_)));

        // > 4096 B line elides cleanly with `… (+N B)` at a UTF-8 char boundary
        // 4095 'x' + 4-byte '🚀' + 4-byte "tail" = 4103 B -> cuts at 4095 B, omitting 8 B
        let boundary_line = format!("{}{}", "x".repeat(MAX_HIGHLIGHT_LINE_BYTES - 1), "🚀tail");
        let boundary_capped = cap_highlight_line(&boundary_line);
        assert!(
            boundary_capped.ends_with("… (+8 B)"),
            "unexpected suffix: {boundary_capped:?}"
        );

        // Truly huge minified line shrinks dramatically below original length
        let minified = format!("{}{}", "x".repeat(MAX_HIGHLIGHT_LINE_BYTES), "y".repeat(2048));
        let capped = cap_highlight_line(&minified);
        assert!(capped.ends_with("… (+2048 B)"), "unexpected suffix: {capped:?}");
        assert!(capped.len() < minified.len());

        // 700-line code block splits into 512-line highlighted head + plain capped tail
        let big = (0..700)
            .map(|i| format!("let line_{i} = {i};"))
            .collect::<Vec<_>>()
            .join("\n");
        let (head, tail) = split_highlight_window(&big, INITIAL_HIGHLIGHT_LINES);
        assert_eq!(fast_count_lines(&head), INITIAL_HIGHLIGHT_LINES);
        let tail_str = tail.expect("tail beyond 512 lines");
        assert_eq!(fast_count_lines(&tail_str), 700 - INITIAL_HIGHLIGHT_LINES);
    }

    #[test]
    fn highlight_line_memo_hits_and_evicts_lru_at_capacity() {
        let mut memo = HighlightLineMemo::new(3);
        let s1 = memo.get_or_highlight("rust", "pub fn alpha() -> usize { 1 }");
        assert!(!s1.is_empty());
        assert_eq!(memo.hits, 0);
        assert_eq!(memo.misses, 1);

        // Second lookup of identical line hits in O(1) without re-lexing
        let s1_again = memo.get_or_highlight("rust", "pub fn alpha() -> usize { 1 }");
        assert_eq!(s1, s1_again);
        assert_eq!(memo.hits, 1);
        assert_eq!(memo.misses, 1);

        // Fill capacity (3), refresh `alpha`, then insert 4th line -> evicts LRU (`beta`), keeping `alpha`
        let _ = memo.get_or_highlight("rust", "let beta = 2;");
        let _ = memo.get_or_highlight("rust", "let gamma = 3;");
        assert_eq!(memo.len(), 3);

        // Touch `alpha` so `beta` becomes LRU
        let _ = memo.get_or_highlight("rust", "pub fn alpha() -> usize { 1 }");
        assert_eq!(memo.hits, 2);

        // Inserting `delta` evicts `beta`
        let _ = memo.get_or_highlight("rust", "let delta = 4;");
        assert_eq!(memo.len(), 3);
        assert_eq!(memo.evictions, 1);

        // `alpha` is still a cache hit; `beta` was evicted so it misses
        let hits_before = memo.hits;
        let _ = memo.get_or_highlight("rust", "pub fn alpha() -> usize { 1 }");
        assert_eq!(memo.hits, hits_before + 1);

        let misses_before = memo.misses;
        let _ = memo.get_or_highlight("rust", "let beta = 2;");
        assert_eq!(memo.misses, misses_before + 1);
    }

    #[test]
    fn canvas_window_point_never_double_zooms_bounds_origin() {
        // Even at non-1.0 app_zoom, `ox`/`oy` must remain exact raw window pixels while
        // local coordinates scale cleanly by `zoom * app_zoom`.
        let p = canvas_window_point(250.0, 180.0, 40.0, 20.0, 1.25);
        assert!((f32::from(p.x) - 300.0).abs() < 0.01);
        assert!((f32::from(p.y) - 205.0).abs() < 0.01);

        let r = retract_point_along(
            point(gpui_kit::px(100.0), gpui_kit::px(50.0)),
            point(gpui_kit::px(200.0), gpui_kit::px(50.0)),
            6.0,
        );
        assert!((f32::from(r.x) - 194.0).abs() < 0.01);
        assert!((f32::from(r.y) - 50.0).abs() < 0.01);
    }
}
