use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Block kind for the Notion-like block Markdown editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockKind {
    Heading { level: u8 },
    Paragraph,
    Bullet,
    Numbered,
    Task { checked: bool },
    Toggle { summary: String, open: bool },
    Callout { tone: String },
    Quote,
    Code { lang: String },
    Divider,
}

impl BlockKind {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Heading { level: 1 } => "H1",
            Self::Heading { level: 2 } => "H2",
            Self::Heading { .. } => "H3",
            Self::Paragraph => "Text",
            Self::Bullet => "List",
            Self::Numbered => "1. List",
            Self::Task { .. } => "Task",
            Self::Toggle { .. } => "Toggle",
            Self::Callout { .. } => "Callout",
            Self::Quote => "Quote",
            Self::Code { lang } if lang.eq_ignore_ascii_case("chart") => "Chart",
            Self::Code { lang } if lang.eq_ignore_ascii_case("mermaid") => "Mermaid",
            Self::Code { .. } => "Code",
            Self::Divider => "Rule",
        }
    }
}

/// Optional Notion-style page metadata stored as clean YAML frontmatter
/// only when at least one field is populated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageMeta {
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl PageMeta {
    pub fn is_empty(&self) -> bool {
        self.icon
            .as_deref()
            .is_none_or(|s| sanitize_yaml_scalar(s).is_empty())
            && self
                .cover
                .as_deref()
                .is_none_or(|s| sanitize_yaml_scalar(s).is_empty())
            && !self.pinned
            && self.tags.iter().all(|t| sanitize_yaml_tag(t).is_empty())
    }

    /// Parses optional leading YAML frontmatter (`---\n...\n---\n`) from raw Markdown.
    /// Plain `.md` files without frontmatter return `(PageMeta::default(), normalized_raw)`.
    pub fn parse_frontmatter(raw: &str) -> (Self, String) {
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<&str> = normalized.split('\n').collect();
        if lines.first().map(|l| l.trim()) != Some("---") {
            return (Self::default(), normalized);
        }

        let Some(end_idx) = lines
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(idx, line)| (line.trim() == "---").then_some(idx))
        else {
            return (Self::default(), normalized);
        };

        let fm_lines = &lines[1..end_idx];
        let mut saw_known_key = false;
        let mut all_valid_kv = true;
        let mut meta = Self::default();

        for &line in fm_lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((key, val)) = trimmed.split_once(':') else {
                all_valid_kv = false;
                break;
            };
            let key = key.trim().to_ascii_lowercase();
            let val = strip_yaml_quotes(val.trim());
            match key.as_str() {
                "icon" => {
                    saw_known_key = true;
                    if !val.is_empty() {
                        meta.icon = Some(val.to_string());
                    }
                }
                "cover" => {
                    saw_known_key = true;
                    if !val.is_empty() {
                        meta.cover = Some(val.to_string());
                    }
                }
                "pinned" => {
                    saw_known_key = true;
                    meta.pinned = matches!(val.to_ascii_lowercase().as_str(), "true" | "yes" | "1");
                }
                "tags" => {
                    saw_known_key = true;
                    let cleaned = val
                        .strip_prefix('[')
                        .and_then(|s| s.strip_suffix(']'))
                        .unwrap_or(val);
                    for part in cleaned.split(',') {
                        let tag = strip_yaml_quotes(part.trim()).trim().to_string();
                        if !tag.is_empty() && !meta.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                            meta.tags.push(tag);
                        }
                    }
                }
                _ => {}
            }
        }

        if !all_valid_kv || !saw_known_key {
            return (Self::default(), normalized);
        }

        let mut body_start = end_idx + 1;
        while body_start < lines.len() && lines[body_start].trim().is_empty() {
            body_start += 1;
        }
        let remainder = if body_start < lines.len() {
            lines[body_start..].join("\n")
        } else {
            String::new()
        };
        (meta, remainder)
    }

    /// Serializes metadata to YAML frontmatter (`---\n...\n---`), returning `None` when empty
    /// so plain Markdown files remain free of frontmatter noise.
    pub fn to_frontmatter(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut lines = vec!["---".to_string()];
        if let Some(icon) = self
            .icon
            .as_deref()
            .map(sanitize_yaml_scalar)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("icon: {icon}"));
        }
        if let Some(cover) = self
            .cover
            .as_deref()
            .map(sanitize_yaml_scalar)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("cover: {cover}"));
        }
        if self.pinned {
            lines.push("pinned: true".to_string());
        }
        if !self.tags.is_empty() {
            let cleaned: Vec<String> = self
                .tags
                .iter()
                .map(|t| sanitize_yaml_tag(t))
                .filter(|t| !t.is_empty())
                .collect();
            if !cleaned.is_empty() {
                lines.push(format!("tags: {}", cleaned.join(", ")));
            }
        }
        lines.push("---".to_string());
        if lines.len() <= 2 {
            return None;
        }
        Some(lines.join("\n"))
    }
}

fn sanitize_yaml_scalar(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\r' && *c != '\n' && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_yaml_tag(s: &str) -> String {
    sanitize_yaml_scalar(s)
        .chars()
        .filter(|c| !matches!(*c, ',' | '[' | ']'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn strip_yaml_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(s)
}

/// One editable block inside a `BlockDocument`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocBlock {
    pub id: String,
    pub kind: BlockKind,
    pub text: String,
}

impl DocBlock {
    pub fn new(kind: BlockKind, text: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            kind,
            text: text.into(),
        }
    }
}

/// A structured Markdown note stored as standard `.md` on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDocument {
    pub title: String,
    #[serde(default)]
    pub meta: PageMeta,
    pub blocks: Vec<DocBlock>,
}

fn parse_ordered_prefix(trimmed: &str) -> Option<&str> {
    if let Some((digits, rest)) = trimmed.split_once(". ") {
        if !digits.is_empty() && digits.len() <= 4 && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Some(rest);
        }
        return None;
    }
    if let Some(digits) = trimmed.strip_suffix('.')
        && !digits.is_empty()
        && digits.len() <= 4
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return Some("");
    }
    None
}

fn parse_callout_tone(header: &str) -> Option<&'static str> {
    match header.trim().to_ascii_uppercase().as_str() {
        "[!NOTE]" => Some("info"),
        "[!TIP]" => Some("tip"),
        "[!WARNING]" | "[!CAUTION]" => Some("warning"),
        "[!IMPORTANT]" => Some("important"),
        _ => None,
    }
}

fn callout_gfm_tag(tone: &str) -> &'static str {
    match tone.trim().to_ascii_lowercase().as_str() {
        "tip" => "[!TIP]",
        "warning" | "caution" => "[!WARNING]",
        "important" => "[!IMPORTANT]",
        _ => "[!NOTE]",
    }
}

fn is_details_open_line(trimmed: &str) -> Option<bool> {
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<details>") || lower.starts_with("<details ") {
        let open = lower
            .split('>')
            .next()
            .is_some_and(|tag| tag.contains("open"));
        Some(open)
    } else {
        None
    }
}

fn extract_summary_and_tail(line: &str) -> Option<(String, String)> {
    let lower = line.to_ascii_lowercase();
    let start_tag = lower.find("<summary>")?;
    let content_start = start_tag + "<summary>".len();
    let end_rel = lower.get(content_start..)?.find("</summary>")?;
    let content_end = content_start + end_rel;
    let summary = line.get(content_start..content_end)?.trim().to_string();
    let tail_start = content_end + "</summary>".len();
    let tail = line.get(tail_start..).unwrap_or("").trim().to_string();
    Some((summary, tail))
}

fn parse_blocks_from_markdown(source: &str, capture_title: bool) -> (Option<String>, Vec<DocBlock>) {
    let mut blocks = Vec::new();
    let mut lines = source.lines().peekable();
    let mut detected_title: Option<String> = None;

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Fenced code block (including ```chart and ```mermaid)
        if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest.trim().to_string();
            let mut code_lines = Vec::new();
            for next_line in lines.by_ref() {
                if next_line.trim().starts_with("```") {
                    break;
                }
                code_lines.push(next_line);
            }
            blocks.push(DocBlock::new(
                BlockKind::Code { lang },
                code_lines.join("\n"),
            ));
            continue;
        }

        // HTML/GFM Toggle block: <details><summary>...</summary>\n\n...\n</details>
        if let Some(open) = is_details_open_line(trimmed) {
            let mut summary = String::new();
            let mut body_lines: Vec<String> = Vec::new();
            let mut closed_inline = false;

            if let Some((found_summary, tail)) = extract_summary_and_tail(trimmed) {
                summary = found_summary;
                if let Some(before_close) = tail.strip_suffix("</details>") {
                    let clean = before_close.trim();
                    if !clean.is_empty() {
                        body_lines.push(clean.to_string());
                    }
                    closed_inline = true;
                } else if !tail.is_empty() {
                    body_lines.push(tail);
                }
            } else if trimmed.to_ascii_lowercase().ends_with("</details>") {
                closed_inline = true;
            }

            if !closed_inline {
                for next_line in lines.by_ref() {
                    let nt = next_line.trim();
                    if nt.eq_ignore_ascii_case("</details>") {
                        break;
                    }
                    if summary.is_empty()
                        && let Some((found_summary, tail)) = extract_summary_and_tail(nt)
                    {
                        summary = found_summary;
                        if let Some(before_close) = tail.strip_suffix("</details>") {
                            let clean = before_close.trim();
                            if !clean.is_empty() {
                                body_lines.push(clean.to_string());
                            }
                            break;
                        } else if !tail.is_empty() {
                            body_lines.push(tail);
                        }
                        continue;
                    }
                    if let Some(before_close) = nt.strip_suffix("</details>") {
                        if !before_close.trim().is_empty() {
                            body_lines.push(before_close.trim_end().to_string());
                        }
                        break;
                    }
                    body_lines.push(next_line.trim_end().to_string());
                }
            }

            while body_lines.first().is_some_and(|l| l.trim().is_empty()) {
                body_lines.remove(0);
            }
            while body_lines.last().is_some_and(|l| l.trim().is_empty()) {
                body_lines.pop();
            }

            blocks.push(DocBlock::new(
                BlockKind::Toggle { summary, open },
                body_lines.join("\n"),
            ));
            continue;
        }

        // Horizontal divider
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(DocBlock::new(BlockKind::Divider, ""));
            continue;
        }

        // Headings H1..H3
        if trimmed == "###" {
            blocks.push(DocBlock::new(BlockKind::Heading { level: 3 }, ""));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            blocks.push(DocBlock::new(BlockKind::Heading { level: 3 }, rest.trim()));
            continue;
        }
        if trimmed == "##" {
            blocks.push(DocBlock::new(BlockKind::Heading { level: 2 }, ""));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            blocks.push(DocBlock::new(BlockKind::Heading { level: 2 }, rest.trim()));
            continue;
        }
        if trimmed == "#" {
            blocks.push(DocBlock::new(BlockKind::Heading { level: 1 }, ""));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let text = rest.trim().to_string();
            if capture_title && detected_title.is_none() {
                detected_title = Some(text.clone());
            }
            blocks.push(DocBlock::new(BlockKind::Heading { level: 1 }, text));
            continue;
        }

        // Task checkbox items
        if matches!(trimmed, "- [x]" | "- [X]" | "* [x]" | "* [X]") {
            blocks.push(DocBlock::new(BlockKind::Task { checked: true }, ""));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [x] "))
            .or_else(|| trimmed.strip_prefix("* [X] "))
        {
            blocks.push(DocBlock::new(
                BlockKind::Task { checked: true },
                rest.trim(),
            ));
            continue;
        }
        if matches!(trimmed, "- [ ]" | "* [ ]") {
            blocks.push(DocBlock::new(BlockKind::Task { checked: false }, ""));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("* [ ] "))
        {
            blocks.push(DocBlock::new(
                BlockKind::Task { checked: false },
                rest.trim(),
            ));
            continue;
        }

        // Bullet list items
        if trimmed == "-" || trimmed == "*" {
            blocks.push(DocBlock::new(BlockKind::Bullet, ""));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            blocks.push(DocBlock::new(BlockKind::Bullet, rest.trim()));
            continue;
        }

        // Numbered list items (e.g. "1. Item" or empty "1.")
        if let Some(rest) = parse_ordered_prefix(trimmed) {
            blocks.push(DocBlock::new(BlockKind::Numbered, rest.trim()));
            continue;
        }

        // GFM Callout (> [!NOTE|TIP|WARNING|IMPORTANT|CAUTION]) or Blockquote (> ...)
        if trimmed == ">" {
            let mut quote_lines = vec![String::new()];
            while let Some(&peek) = lines.peek() {
                let pt = peek.trim();
                if let Some(q) = pt.strip_prefix("> ") {
                    if parse_callout_tone(q).is_some() {
                        break;
                    }
                    quote_lines.push(q.trim().to_string());
                    lines.next();
                } else if pt == ">" {
                    quote_lines.push(String::new());
                    lines.next();
                } else {
                    break;
                }
            }
            blocks.push(DocBlock::new(BlockKind::Quote, quote_lines.join("\n")));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            if let Some(tone) = parse_callout_tone(rest) {
                let mut callout_lines = Vec::new();
                while let Some(&peek) = lines.peek() {
                    let pt = peek.trim();
                    if let Some(q) = pt.strip_prefix("> ") {
                        callout_lines.push(q.to_string());
                        lines.next();
                    } else if pt == ">" {
                        callout_lines.push(String::new());
                        lines.next();
                    } else {
                        break;
                    }
                }
                blocks.push(DocBlock::new(
                    BlockKind::Callout {
                        tone: tone.to_string(),
                    },
                    callout_lines.join("\n"),
                ));
                continue;
            }

            let mut quote_lines = vec![rest.trim().to_string()];
            while let Some(&peek) = lines.peek() {
                let pt = peek.trim();
                if let Some(q) = pt.strip_prefix("> ") {
                    if parse_callout_tone(q).is_some() {
                        break;
                    }
                    quote_lines.push(q.trim().to_string());
                    lines.next();
                } else if pt == ">" {
                    quote_lines.push(String::new());
                    lines.next();
                } else {
                    break;
                }
            }
            blocks.push(DocBlock::new(BlockKind::Quote, quote_lines.join("\n")));
            continue;
        }

        // Paragraph (merge consecutive plain lines, including pipe tables)
        let mut para = vec![line.trim_end()];
        while let Some(&peek) = lines.peek() {
            let pt = peek.trim();
            if pt.is_empty()
                || pt.starts_with('#')
                || pt == "-"
                || pt == "*"
                || pt == ">"
                || pt.starts_with("- ")
                || pt.starts_with("* ")
                || pt.starts_with("> ")
                || pt.starts_with("```")
                || pt == "---"
                || pt == "***"
                || pt == "___"
                || parse_ordered_prefix(pt).is_some()
                || is_details_open_line(pt).is_some()
            {
                break;
            }
            if let Some(cont) = lines.next() {
                para.push(cont.trim_end());
            }
        }
        blocks.push(DocBlock::new(BlockKind::Paragraph, para.join("\n")));
    }

    if blocks.is_empty() {
        blocks.push(DocBlock::new(BlockKind::Paragraph, ""));
    }

    (detected_title, blocks)
}

fn serialize_blocks_markdown(blocks: &[DocBlock]) -> String {
    if blocks.len() == 1
        && matches!(blocks[0].kind, BlockKind::Paragraph)
        && blocks[0].text.is_empty()
    {
        return String::new();
    }

    let mut out = Vec::new();
    let mut numbered_ordinal: usize = 0;

    for block in blocks {
        if !matches!(block.kind, BlockKind::Numbered) {
            numbered_ordinal = 0;
        }
        match &block.kind {
            BlockKind::Heading { level } => {
                let hashes = "#".repeat((*level).clamp(1, 3) as usize);
                out.push(format!("{hashes} {}", block.text.trim()));
            }
            BlockKind::Paragraph => {
                out.push(block.text.clone());
            }
            BlockKind::Bullet => {
                out.push(format!("- {}", block.text));
            }
            BlockKind::Numbered => {
                numbered_ordinal += 1;
                out.push(format!("{numbered_ordinal}. {}", block.text));
            }
            BlockKind::Task { checked } => {
                let mark = if *checked { "x" } else { " " };
                out.push(format!("- [{mark}] {}", block.text));
            }
            BlockKind::Toggle { summary, open } => {
                let open_attr = if *open { " open" } else { "" };
                let clean_summary = summary.trim();
                let clean_body = block.text.trim_matches('\n');
                if clean_body.is_empty() {
                    out.push(format!(
                        "<details{open_attr}><summary>{clean_summary}</summary>\n</details>"
                    ));
                } else {
                    out.push(format!(
                        "<details{open_attr}><summary>{clean_summary}</summary>\n\n{clean_body}\n</details>"
                    ));
                }
            }
            BlockKind::Callout { tone } => {
                let tag = callout_gfm_tag(tone);
                if block.text.is_empty() {
                    out.push(format!("> {tag}"));
                } else {
                    let mut lines = vec![format!("> {tag}")];
                    for line in block.text.split('\n') {
                        if line.is_empty() {
                            lines.push(">".to_string());
                        } else {
                            lines.push(format!("> {line}"));
                        }
                    }
                    out.push(lines.join("\n"));
                }
            }
            BlockKind::Quote => {
                let quoted = block
                    .text
                    .split('\n')
                    .map(|line| {
                        if line.is_empty() {
                            ">".to_string()
                        } else {
                            format!("> {line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push(quoted);
            }
            BlockKind::Code { lang } => {
                out.push(format!("```{lang}\n{}\n```", block.text));
            }
            BlockKind::Divider => {
                out.push("---".to_string());
            }
        }
    }

    out.join("\n\n")
}

/// Parses a note body (without frontmatter or page `# Title`) into editable `DocBlock`s.
pub fn parse_body_blocks(body: &str) -> Vec<DocBlock> {
    let (_, blocks) = parse_blocks_from_markdown(body, false);
    blocks
}

/// Serializes editable `DocBlock`s back into a clean Markdown body string (no trailing newline).
pub fn serialize_body_blocks(blocks: &[DocBlock]) -> String {
    serialize_blocks_markdown(blocks)
}

impl BlockDocument {
    pub fn empty(title: impl Into<String>) -> Self {
        let title = title.into();
        Self {
            title: title.clone(),
            meta: PageMeta::default(),
            blocks: vec![
                DocBlock::new(BlockKind::Heading { level: 1 }, title),
                DocBlock::new(
                    BlockKind::Paragraph,
                    "Capture specs, architecture decisions, or agent prompts here.",
                ),
                DocBlock::new(BlockKind::Task { checked: false }, "Outline key goals"),
            ],
        }
    }

    /// Parses standard Markdown text (with optional YAML frontmatter) into structured editable blocks.
    pub fn parse_markdown(fallback_title: &str, source: &str) -> Self {
        let (meta, stripped) = PageMeta::parse_frontmatter(source);
        let (detected_title, blocks) = parse_blocks_from_markdown(&stripped, true);

        Self {
            title: detected_title.unwrap_or_else(|| fallback_title.to_string()),
            meta,
            blocks,
        }
    }

    /// Serializes blocks (and optional frontmatter when non-empty) cleanly back into GitHub-flavored Markdown.
    pub fn to_markdown(&self) -> String {
        let mut body = serialize_blocks_markdown(&self.blocks);
        if !body.is_empty() {
            body.push('\n');
        }
        if let Some(fm) = self.meta.to_frontmatter() {
            if body.is_empty() {
                format!("{fm}\n")
            } else {
                format!("{fm}\n\n{body}")
            }
        } else {
            body
        }
    }
}

/// Safely reorders a block from `from_idx` to insertion slot `target_idx` (`0..=blocks.len()`).
///
/// Returns `true` if the block moved to a new position, or `false` on out-of-bounds or no-op.
pub fn reorder_doc_block(blocks: &mut Vec<DocBlock>, from_idx: usize, target_idx: usize) -> bool {
    if from_idx >= blocks.len() || target_idx > blocks.len() {
        return false;
    }
    let insert_at = if from_idx < target_idx {
        target_idx - 1
    } else {
        target_idx
    };
    if insert_at == from_idx {
        return false;
    }
    let block = blocks.remove(from_idx);
    blocks.insert(insert_at, block);
    true
}

/// Detects Notion-style live Markdown shortcuts typed at the start of a text block.
///
/// Returns `Some((new_kind, remaining_text))` when a shortcut prefix matches.
pub fn detect_markdown_shortcut(text: &str) -> Option<(BlockKind, String)> {
    if let Some(rest) = text.strip_prefix("### ") {
        return Some((BlockKind::Heading { level: 3 }, rest.to_string()));
    }
    if let Some(rest) = text.strip_prefix("## ") {
        return Some((BlockKind::Heading { level: 2 }, rest.to_string()));
    }
    if let Some(rest) = text.strip_prefix("# ") {
        return Some((BlockKind::Heading { level: 1 }, rest.to_string()));
    }
    if let Some(rest) = text
        .strip_prefix("- [x] ")
        .or_else(|| text.strip_prefix("- [X] "))
        .or_else(|| text.strip_prefix("[x] "))
        .or_else(|| text.strip_prefix("[X] "))
    {
        return Some((BlockKind::Task { checked: true }, rest.to_string()));
    }
    if let Some(rest) = text
        .strip_prefix("- [ ] ")
        .or_else(|| text.strip_prefix("[ ] "))
        .or_else(|| text.strip_prefix("[] "))
    {
        return Some((BlockKind::Task { checked: false }, rest.to_string()));
    }
    if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
        return Some((BlockKind::Bullet, rest.to_string()));
    }
    if let Some(rest) = text.strip_prefix("1. ") {
        return Some((BlockKind::Numbered, rest.to_string()));
    }
    if let Some(rest) = text.strip_prefix("> ") {
        return Some((BlockKind::Quote, rest.to_string()));
    }
    if text == "---" || text == "--- " {
        return Some((BlockKind::Divider, String::new()));
    }
    if let Some(rest) = text.strip_prefix("```")
        && let Some(lang) = rest.strip_suffix(' ')
    {
        return Some((
            BlockKind::Code {
                lang: lang.trim().to_string(),
            },
            String::new(),
        ));
    }
    None
}

/// Curated Notion-style page templates returning `(name, icon, cover, body_markdown)`.
pub fn note_templates() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        (
            "Meeting Notes",
            "📝",
            "ocean",
            "> [!NOTE]\n\
             > Date, attendees, and meeting goal.\n\n\
             ## Agenda\n\n\
             1. Review open blockers and milestones\n\
             2. Align on upcoming deliverables\n\
             3. Confirm owners and next steps\n\n\
             ## Decisions\n\n\
             - Capture key agreements here\n\n\
             ## Action Items\n\n\
             - [ ] Follow up with owners\n\
             - [ ] Share summary in workspace\n\n\
             <details><summary>Parking lot & raw notes</summary>\n\n\
             Add follow-up questions or background links here.\n\
             </details>",
        ),
        (
            "RFC / Design Doc",
            "📐",
            "aurora",
            "> [!IMPORTANT]\n\
             > Status: Draft · Author: Team · Target Release: Next Sprint\n\n\
             ## Problem Statement\n\n\
             Describe the user problem, constraints, and why we are solving this now.\n\n\
             ## Proposed Architecture\n\n\
             ```mermaid\n\
             flowchart LR\n\
               Client[UI Surface] --> Core[Domain Service]\n\
               Core --> Queue[Async IO Queue]\n\
               Queue --> Disk[Atomic Storage]\n\
             ```\n\n\
             ## Key Trade-offs\n\n\
             - Simplicity vs extensibility\n\
             - Latency budget and failure recovery\n\n\
             ## Rollout Plan\n\n\
             - [ ] Implement core data model & unit tests\n\
             - [ ] Wire interactive GPUI view\n\
             - [ ] Verify offline build and clippy gate\n\n\
             <details><summary>Alternatives Considered</summary>\n\n\
             Document rejected approaches and why the selected path is preferable.\n\
             </details>",
        ),
        (
            "Sprint Spec",
            "🚀",
            "violet",
            "> [!TIP]\n\
             > Keep scope sharp: ship vertical slices with clear verification criteria.\n\n\
             ## Sprint Goals\n\n\
             1. Deliver primary user-facing feature end-to-end\n\
             2. Close high-priority polish & reliability items\n\n\
             ## Effort Breakdown\n\n\
             ```chart\n\
             {\n\
               \"title\": \"Planned Story Points\",\n\
               \"kind\": \"bar\",\n\
               \"unit\": \"pts\",\n\
               \"points\": [\n\
                 { \"label\": \"Core\", \"value\": 8 },\n\
                 { \"label\": \"UI\", \"value\": 13 },\n\
                 { \"label\": \"QA\", \"value\": 5 }\n\
               ]\n\
             }\n\
             ```\n\n\
             ## Checklist\n\n\
             - [ ] Spec reviewed with stakeholders\n\
             - [ ] Edge cases covered by unit tests\n\
             - [ ] Ready for demo",
        ),
        (
            "Bug Investigation",
            "🐛",
            "ember",
            "> [!WARNING]\n\
             > Severity: High · Environment: macOS · Reproducible: Yes\n\n\
             ## Symptoms\n\n\
             Describe observed vs expected behavior clearly.\n\n\
             ## Reproduction Steps\n\n\
             1. Open workspace and trigger the failing action\n\
             2. Observe state transition or error output\n\n\
             ## Root Cause Analysis\n\n\
             ```rust\n\
             // Paste relevant stack trace, minimal repro, or suspect snippet\n\
             ```\n\n\
             ## Fix & Verification\n\n\
             - [ ] Add failing regression test\n\
             - [ ] Apply minimal root-cause fix\n\
             - [ ] Confirm workspace tests & clippy pass",
        ),
    ]
}

/// Reading and size metrics computed from a Markdown note's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoteStats {
    pub words: usize,
    pub chars: usize,
    pub lines: usize,
    pub reading_minutes: usize,
}

/// Computes word, character, line, and estimated reading-time statistics.
pub fn compute_note_stats(text: &str) -> NoteStats {
    let words = text.split_whitespace().count();
    let chars = text.chars().count();
    let lines = if text.is_empty() {
        0
    } else {
        text.lines().count()
    };
    let reading_minutes = if words == 0 { 0 } else { words.div_ceil(200) };
    NoteStats {
        words,
        chars,
        lines,
        reading_minutes,
    }
}

/// Extracts a concise single-line preview snippet from a Markdown note body,
/// safely truncated at UTF-8 character boundaries.
pub fn extract_note_snippet(body: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut in_fence = false;
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence
            || trimmed.is_empty()
            || trimmed == "---"
            || trimmed == "***"
            || trimmed == "___"
        {
            continue;
        }
        let cleaned = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("- [x] "))
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [ ] "))
            .or_else(|| trimmed.strip_prefix("* [x] "))
            .or_else(|| trimmed.strip_prefix("* [X] "))
            .or_else(|| trimmed.strip_prefix("- "))
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("> "))
            .or_else(|| trimmed.strip_prefix("### "))
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
            .unwrap_or(trimmed)
            .trim();
        if cleaned.is_empty()
            || cleaned.starts_with("[!")
            || (cleaned.starts_with('|') && cleaned.ends_with('|'))
        {
            continue;
        }
        return truncate_chars_with_ellipsis(cleaned, max_chars);
    }
    String::new()
}

fn truncate_chars_with_ellipsis(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

/// Normalizes line endings to `\n`, parses optional YAML frontmatter into `PageMeta`,
/// and splits the remaining Markdown into `(PageMeta, title, body)`.
pub fn extract_page_meta_title_and_body(
    fallback_title: &str,
    raw: &str,
) -> (PageMeta, String, String) {
    let (meta, stripped) = PageMeta::parse_frontmatter(raw);
    let lines: Vec<&str> = stripped.split('\n').collect();

    let first_non_empty = lines.iter().position(|l| !l.trim().is_empty());
    if let Some(idx) = first_non_empty
        && let Some(rest) = lines[idx].trim().strip_prefix("# ")
    {
        let extracted = rest.trim();
        let title = if extracted.is_empty() {
            fallback_title.to_string()
        } else {
            extracted.to_string()
        };
        let mut body_start = idx + 1;
        while body_start < lines.len() && lines[body_start].trim().is_empty() {
            body_start += 1;
        }
        let body = if body_start < lines.len() {
            lines[body_start..].join("\n").trim_end_matches('\n').to_string()
        } else {
            String::new()
        };
        return (meta, title, body);
    }

    (
        meta,
        fallback_title.to_string(),
        stripped.trim_end_matches('\n').to_string(),
    )
}

/// Normalizes line endings to `\n` and splits a Markdown file into `(title, body)`.
///
/// If the first non-empty line is a level-1 heading (`# Title`), it becomes the
/// title and the remaining text (with leading blank lines trimmed) becomes the body.
/// Otherwise `fallback_title` is used and the full text is preserved verbatim.
pub fn extract_title_and_body(fallback_title: &str, raw: &str) -> (String, String) {
    let (_meta, title, body) = extract_page_meta_title_and_body(fallback_title, raw);
    (title, body)
}

/// Composes a standard `.md` document from an explicit title and raw Markdown body
/// without altering tables, code fences, charts, mermaid diagrams, or indentation.
pub fn compose_note_markdown(title: &str, body: &str) -> String {
    let clean_title = if title.trim().is_empty() {
        "Untitled Note"
    } else {
        title.trim()
    };
    let normalized_body = body.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_end = normalized_body.trim_end_matches('\n');
    if trimmed_end.trim().is_empty() {
        format!("# {clean_title}\n")
    } else {
        format!("# {clean_title}\n\n{trimmed_end}\n")
    }
}

/// Composes a `.md` document with optional YAML frontmatter (`PageMeta`) when non-empty.
/// When `meta` is empty, output is identical to `compose_note_markdown`.
pub fn compose_note_markdown_with_meta(meta: &PageMeta, title: &str, body: &str) -> String {
    let composed = compose_note_markdown(title, body);
    if let Some(fm) = meta.to_frontmatter() {
        format!("{fm}\n\n{composed}")
    } else {
        composed
    }
}

/// Toggles a Markdown task checkbox (`- [ ] ` <-> `- [x] `) on the given 0-based line index.
/// Preserves indentation and all other lines verbatim.
pub fn toggle_markdown_checkbox(body: &str, target_line_idx: usize) -> Option<String> {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
    let line = lines.get_mut(target_line_idx)?;

    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = line.split_at(indent_len);

    let updated = if let Some(after) = rest.strip_prefix("- [ ] ") {
        format!("{indent}- [x] {after}")
    } else if let Some(after) = rest
        .strip_prefix("- [x] ")
        .or_else(|| rest.strip_prefix("- [X] "))
    {
        format!("{indent}- [ ] {after}")
    } else if let Some(after) = rest.strip_prefix("* [ ] ") {
        format!("{indent}* [x] {after}")
    } else {
        let after = rest
            .strip_prefix("* [x] ")
            .or_else(|| rest.strip_prefix("* [X] "))?;
        format!("{indent}* [ ] {after}")
    };

    *line = updated;
    Some(lines.join("\n"))
}

/// Returns the current UNIX timestamp in seconds (0 if system clock is before epoch).
pub fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Formats a compact human-readable relative timestamp (`just now`, `4m ago`, `2h ago`, `3d ago`).
pub fn format_relative_timestamp(updated_unix_secs: u64, now_unix_secs: u64) -> String {
    if updated_unix_secs == 0 {
        return String::new();
    }
    let delta = now_unix_secs.saturating_sub(updated_unix_secs);
    if delta < 60 {
        "just now".to_string()
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3600)
    } else if delta < 86_400 * 7 {
        format!("{}d ago", delta / 86_400)
    } else if delta < 86_400 * 30 {
        format!("{}w ago", delta / (86_400 * 7))
    } else {
        format!("{}mo ago", delta / (86_400 * 30))
    }
}

/// Default Markdown body for a newly initialized workspace welcome note.
pub fn starter_welcome_body() -> &'static str {
    "Capture architecture specs, RFCs, meeting notes, or agent prompts in plain Markdown.\n\n\
     > [!TIP]\n\
     > Type `/` on any empty block to insert headings, callouts, toggles, code, Mermaid diagrams, or native Charts. Drag `⋮⋮` handles to reorder blocks.\n\n\
     ## Checklist\n\n\
     - [ ] Outline goals and constraints\n\
     - [ ] Sketch diagrams or metrics with `Mermaid` and `Chart`\n\
     - [ ] Send spec to an Agent when ready"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteFileInfo {
    pub path: PathBuf,
    pub slug: String,
    pub title: String,
    pub block_count: usize,
    pub snippet: String,
    pub word_count: usize,
    pub updated_unix_secs: u64,
    pub icon: Option<String>,
    pub pinned: bool,
}

pub fn notes_root(project_root: &Path) -> PathBuf {
    project_root.join(".term-emu").join("notes")
}

fn short_uuid_suffix(len: usize) -> String {
    Uuid::new_v4().simple().to_string().chars().take(len).collect()
}

pub fn slugify_note(title: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("note-{}", short_uuid_suffix(6))
    } else {
        trimmed
    }
}

/// Builds a `NoteFileInfo` snapshot directly from in-memory title and body without disk I/O.
pub fn build_note_info(
    path: PathBuf,
    title: &str,
    body: &str,
    updated_unix_secs: u64,
) -> NoteFileInfo {
    build_note_info_with_meta(path, &PageMeta::default(), title, body, updated_unix_secs)
}

/// Builds a `NoteFileInfo` snapshot including optional page metadata (`icon`, `pinned`).
pub fn build_note_info_with_meta(
    path: PathBuf,
    meta: &PageMeta,
    title: &str,
    body: &str,
    updated_unix_secs: u64,
) -> NoteFileInfo {
    let slug = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("note")
        .to_string();
    let clean_title = if title.trim().is_empty() {
        slug.clone()
    } else {
        title.trim().to_string()
    };
    let stats = compute_note_stats(body);
    let block_count = body
        .split("\n\n")
        .filter(|chunk| !chunk.trim().is_empty())
        .count()
        .max(1);
    NoteFileInfo {
        path,
        slug,
        title: clean_title,
        block_count,
        snippet: extract_note_snippet(body, 72),
        word_count: stats.words,
        updated_unix_secs,
        icon: meta.icon.clone(),
        pinned: meta.pinned,
    }
}

fn file_modified_unix_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Lists all Markdown documents in `<project>/.term-emu/notes/`, ordered by most recently updated.
pub fn list_notes(project_root: &Path) -> Vec<NoteFileInfo> {
    let mut notes = Vec::new();
    let dir = notes_root(project_root);
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let slug = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("note")
                .to_string();
            let raw = fs::read_to_string(&path).unwrap_or_default();
            let (meta, title, body) = extract_page_meta_title_and_body(&slug, &raw);
            let updated_unix_secs = file_modified_unix_secs(&path);
            let mut info = build_note_info_with_meta(path, &meta, &title, &body, updated_unix_secs);
            info.block_count = BlockDocument::parse_markdown(&slug, &raw).blocks.len();
            notes.push(info);
        }
    }
    notes.sort_by(|a, b| {
        Reverse(a.updated_unix_secs)
            .cmp(&Reverse(b.updated_unix_secs))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    notes
}

pub fn load_note(path: &Path) -> Result<BlockDocument> {
    let fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read note {}", path.display()))?;
    Ok(BlockDocument::parse_markdown(fallback, &raw))
}

/// Loads a Markdown note from disk as raw `(title, body)` without lossy block conversion.
pub fn load_note_raw(path: &Path) -> Result<(String, String)> {
    let (_, title, body) = load_note_with_meta(path)?;
    Ok((title, body))
}

/// Loads a Markdown note from disk as `(PageMeta, title, body)`.
pub fn load_note_with_meta(path: &Path) -> Result<(PageMeta, String, String)> {
    let fallback = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read note {}", path.display()))?;
    Ok(extract_page_meta_title_and_body(fallback, &raw))
}

fn atomic_write_file(path: &Path, contents: &str) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".tmp-{pid}-{nanos}-{seq}"));

    if let Err(err) = fs::write(&tmp_path, contents) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("failed to write temp note {}", tmp_path.display()));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("failed to commit note {}", path.display()));
    }
    Ok(())
}

fn normalize_path_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(normalized.components().next_back(), Some(Component::Normal(_))) {
                    normalized.pop();
                } else {
                    normalized.push(Component::ParentDir);
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

pub fn save_note(path: &Path, doc: &BlockDocument) -> Result<()> {
    atomic_write_file(path, &doc.to_markdown())
        .with_context(|| format!("failed to save note {}", path.display()))
}

/// Atomically saves a Markdown note's title and raw body to disk and returns refreshed metadata.
pub fn save_note_raw(path: &Path, title: &str, body: &str) -> Result<NoteFileInfo> {
    save_note_with_meta(path, &PageMeta::default(), title, body)
}

/// Atomically saves a Markdown note with optional frontmatter (`PageMeta`) and returns refreshed metadata.
pub fn save_note_with_meta(
    path: &Path,
    meta: &PageMeta,
    title: &str,
    body: &str,
) -> Result<NoteFileInfo> {
    let markdown = compose_note_markdown_with_meta(meta, title, body);
    atomic_write_file(path, &markdown)
        .with_context(|| format!("failed to save note {}", path.display()))?;
    let updated = file_modified_unix_secs(path);
    let ts = if updated == 0 {
        current_unix_secs()
    } else {
        updated
    };
    Ok(build_note_info_with_meta(
        path.to_path_buf(),
        meta,
        title,
        body,
        ts,
    ))
}

/// Atomically updates only the `pinned` flag in a note's frontmatter on disk.
pub fn set_note_pinned(path: &Path, pinned: bool) -> Result<NoteFileInfo> {
    let (mut meta, title, body) = load_note_with_meta(path)?;
    meta.pinned = pinned;
    save_note_with_meta(path, &meta, &title, &body)
}

/// Safely renames a note's `.md` filename on disk to match `new_title`, avoiding collisions.
pub fn rename_note_file(path: &Path, new_title: &str) -> Result<PathBuf> {
    let Some(parent) = path.parent() else {
        return Ok(path.to_path_buf());
    };
    let clean = if new_title.trim().is_empty() {
        "Untitled Note"
    } else {
        new_title.trim()
    };
    let mut slug = slugify_note(clean);
    let mut target = parent.join(format!("{slug}.md"));
    if target == path {
        return Ok(path.to_path_buf());
    }
    if target.exists() {
        slug = format!("{}-{}", slug, short_uuid_suffix(4));
        target = parent.join(format!("{slug}.md"));
    }
    if path.exists() {
        fs::rename(path, &target).with_context(|| {
            format!(
                "failed to rename note {} -> {}",
                path.display(),
                target.display()
            )
        })?;
    }
    Ok(target)
}

pub fn create_note(project_root: &Path, title: &str) -> Result<(PathBuf, BlockDocument)> {
    let clean = if title.trim().is_empty() {
        "Untitled Note"
    } else {
        title.trim()
    };
    let dir = notes_root(project_root);
    fs::create_dir_all(&dir)?;
    let mut slug = slugify_note(clean);
    let mut path = dir.join(format!("{slug}.md"));
    if path.exists() {
        slug = format!("{}-{}", slug, short_uuid_suffix(4));
        path = dir.join(format!("{slug}.md"));
    }
    let doc = BlockDocument::empty(clean);
    save_note(&path, &doc)?;
    Ok((path, doc))
}

/// Creates a new raw Markdown note on disk with an explicit initial body and returns its metadata.
pub fn create_note_raw(
    project_root: &Path,
    title: &str,
    initial_body: &str,
) -> Result<(NoteFileInfo, String)> {
    create_note_with_meta(project_root, &PageMeta::default(), title, initial_body)
}

/// Creates a new Markdown note on disk with optional `PageMeta` frontmatter and returns its metadata.
pub fn create_note_with_meta(
    project_root: &Path,
    meta: &PageMeta,
    title: &str,
    initial_body: &str,
) -> Result<(NoteFileInfo, String)> {
    let clean = if title.trim().is_empty() {
        "Untitled Note"
    } else {
        title.trim()
    };
    let dir = notes_root(project_root);
    fs::create_dir_all(&dir)?;
    let mut slug = slugify_note(clean);
    let mut path = dir.join(format!("{slug}.md"));
    if path.exists() {
        slug = format!("{}-{}", slug, short_uuid_suffix(4));
        path = dir.join(format!("{slug}.md"));
    }
    let info = save_note_with_meta(&path, meta, clean, initial_body)?;
    Ok((info, initial_body.to_string()))
}

/// Deletes a `.md` note file after validating that `path` is strictly contained within
/// `notes_root(project_root)` (blocking traversal, symlinks outside notes dir, and non-`.md` paths).
pub fn delete_note(project_root: &Path, path: &Path) -> Result<()> {
    let dir = notes_root(project_root);
    if path.extension().and_then(|e| e.to_str()) != Some("md") {
        anyhow::bail!(
            "refusing to delete non-markdown note path: {}",
            path.display()
        );
    }

    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                anyhow::bail!(
                    "refusing to delete directory instead of note file: {}",
                    path.display()
                );
            }
            let canonical_dir = fs::canonicalize(&dir).with_context(|| {
                format!(
                    "notes directory does not exist for deleting {}",
                    path.display()
                )
            })?;
            let canonical_target = fs::canonicalize(path)
                .with_context(|| format!("failed to resolve note path {}", path.display()))?;
            if !canonical_target.starts_with(&canonical_dir) || canonical_target == canonical_dir {
                anyhow::bail!(
                    "refusing to delete path outside notes directory: {}",
                    path.display()
                );
            }
            fs::remove_file(&canonical_target)
                .with_context(|| format!("failed to remove {}", path.display()))?;
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let parent_contained = if let (Ok(cdir), Some(parent)) =
                (fs::canonicalize(&dir), path.parent())
            {
                fs::canonicalize(parent)
                    .map(|cp| cp.starts_with(&cdir))
                    .unwrap_or(false)
            } else {
                let norm_dir = normalize_path_lexical(&dir);
                let norm_path = normalize_path_lexical(path);
                norm_path.starts_with(&norm_dir) && norm_path != norm_dir
            };
            if !parent_contained {
                anyhow::bail!(
                    "refusing to delete path outside notes directory: {}",
                    path.display()
                );
            }
            Ok(())
        }
        Err(err) => {
            Err(err).with_context(|| format!("failed to inspect note {}", path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_body_roundtrip_preserves_rich_markdown() {
        let title = "System Architecture";
        let body = "Intro paragraph with **bold** and `code`.\n\n\
                    | Stage | Budget |\n\
                    | --- | --- |\n\
                    | Parse | 4ms |\n\n\
                    ```chart\n\
                    {\"title\":\"Latency\",\"points\":[{\"label\":\"P50\",\"value\":12}]}\n\
                    ```\n\n\
                    - [ ] Verify offline build\n\
                    - [x] Eliminate sync I/O";

        let composed = compose_note_markdown(title, body);
        let (parsed_title, parsed_body) = extract_title_and_body("fallback", &composed);

        assert_eq!(parsed_title, title);
        assert_eq!(parsed_body, body);
    }

    #[test]
    fn extract_title_uses_fallback_when_no_h1_present() {
        let raw = "Plain opening paragraph.\r\n\r\n## Subheading\r\nDetails.";
        let (title, body) = extract_title_and_body("meeting-notes", raw);
        assert_eq!(title, "meeting-notes");
        assert_eq!(body, "Plain opening paragraph.\n\n## Subheading\nDetails.");
    }

    #[test]
    fn compute_note_stats_counts_words_chars_lines_and_reading_time() {
        let empty = compute_note_stats("");
        assert_eq!(empty, NoteStats::default());

        let sample = "Hello world\nSecond line with café";
        let stats = compute_note_stats(sample);
        assert_eq!(stats.words, 6);
        assert_eq!(stats.chars, sample.chars().count());
        assert_eq!(stats.lines, 2);
        assert_eq!(stats.reading_minutes, 1);

        let long_body = vec!["word"; 401].join(" ");
        assert_eq!(compute_note_stats(&long_body).reading_minutes, 3);
    }

    #[test]
    fn extract_note_snippet_skips_fences_and_truncates_utf8_safely() {
        let body = "```rust\nfn hidden() {}\n```\n\n- [ ] Ship expressive café 🚀 notes editor with clean typography";
        let snippet = extract_note_snippet(body, 25);
        assert!(snippet.ends_with('…'));
        assert!(snippet.chars().count() <= 25);
        assert!(snippet.starts_with("Ship expressive café"));
    }

    #[test]
    fn toggle_markdown_checkbox_updates_only_target_line() {
        let body = "# Tasks\n- [ ] First\n  - [x] Nested\nPlain line";
        let toggled_first = toggle_markdown_checkbox(body, 1).expect("line 1 is a task");
        assert_eq!(
            toggled_first,
            "# Tasks\n- [x] First\n  - [x] Nested\nPlain line"
        );

        let toggled_nested =
            toggle_markdown_checkbox(&toggled_first, 2).expect("line 2 is indented task");
        assert_eq!(
            toggled_nested,
            "# Tasks\n- [x] First\n  - [ ] Nested\nPlain line"
        );

        assert!(toggle_markdown_checkbox(body, 0).is_none());
        assert!(toggle_markdown_checkbox(body, 3).is_none());
        assert!(toggle_markdown_checkbox(body, 99).is_none());
    }

    #[test]
    fn save_load_and_safe_rename_avoids_collisions() {
        let tmp = std::env::temp_dir().join(format!("term_emu_md_test_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("create temp dir");

        let (info_a, _) = create_note_raw(&tmp, "Design Spec", "Body A").expect("create A");
        let (info_b, _) = create_note_raw(&tmp, "Draft", "Body B").expect("create B");

        // Renaming B to "Design Spec" must not clobber A
        let renamed_b = rename_note_file(&info_b.path, "Design Spec").expect("rename B");
        assert_ne!(renamed_b, info_a.path);
        assert!(info_a.path.exists());
        assert!(renamed_b.exists());
        assert!(!info_b.path.exists());

        let updated = save_note_raw(&renamed_b, "Final Spec", "Updated **markdown** body")
            .expect("save raw");
        assert_eq!(updated.title, "Final Spec");
        assert_eq!(updated.word_count, 3);

        let (loaded_title, loaded_body) = load_note_raw(&renamed_b).expect("load raw");
        assert_eq!(loaded_title, "Final Spec");
        assert_eq!(loaded_body, "Updated **markdown** body");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_relative_timestamp_covers_all_buckets() {
        let now = 1_700_000_000;
        assert_eq!(format_relative_timestamp(0, now), "");
        assert_eq!(format_relative_timestamp(now - 10, now), "just now");
        assert_eq!(format_relative_timestamp(now - 180, now), "3m ago");
        assert_eq!(format_relative_timestamp(now - 7_200, now), "2h ago");
        assert_eq!(format_relative_timestamp(now - 86_400 * 3, now), "3d ago");
        assert_eq!(format_relative_timestamp(now - 86_400 * 14, now), "2w ago");
        assert_eq!(format_relative_timestamp(now - 86_400 * 90, now), "3mo ago");
    }

    #[test]
    fn save_note_raw_writes_atomically_without_leaking_temp_files() {
        let tmp = std::env::temp_dir().join(format!("term_emu_md_atomic_{}", Uuid::new_v4()));
        let dir = notes_root(&tmp);
        fs::create_dir_all(&dir).expect("create notes dir");
        let path = dir.join("atomic.md");

        save_note_raw(&path, "Initial", "First content").expect("initial atomic save");
        save_note_raw(&path, "Updated", "Second content").expect("overwrite atomic save");

        let (title, body) = load_note_raw(&path).expect("reload note");
        assert_eq!(title, "Updated");
        assert_eq!(body, "Second content");

        let entries: Vec<String> = fs::read_dir(&dir)
            .expect("read notes dir")
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        assert_eq!(entries, vec!["atomic.md".to_string()]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn delete_note_enforces_notes_dir_containment() {
        let tmp = std::env::temp_dir().join(format!("term_emu_md_del_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp).expect("create project root");

        let (inside_note, _) = create_note_raw(&tmp, "Safe Note", "Inside").expect("create note");
        let outside_md = tmp.join("README.md");
        fs::write(&outside_md, "# Project Readme\n").expect("write outside md");

        // Deleting a file outside notes_root must fail and preserve the file.
        assert!(delete_note(&tmp, &outside_md).is_err());
        assert!(outside_md.exists());

        // Path traversal escaping notes_root must fail.
        let traversal = notes_root(&tmp).join("..").join("..").join("README.md");
        assert!(delete_note(&tmp, &traversal).is_err());
        assert!(outside_md.exists());

        // Non-markdown files inside notes_root must fail.
        let non_md = notes_root(&tmp).join("keep.txt");
        fs::write(&non_md, "keep").expect("write txt");
        assert!(delete_note(&tmp, &non_md).is_err());
        assert!(non_md.exists());

        // Symlink inside notes_root pointing outside must fail.
        #[cfg(unix)]
        {
            let link_path = notes_root(&tmp).join("escape.md");
            std::os::unix::fs::symlink(&outside_md, &link_path).expect("create symlink");
            assert!(delete_note(&tmp, &link_path).is_err());
            assert!(outside_md.exists());
            let _ = fs::remove_file(&link_path);
        }

        // Valid note inside notes_root deletes cleanly and is idempotent.
        delete_note(&tmp, &inside_note.path).expect("delete valid note");
        assert!(!inside_note.path.exists());
        delete_note(&tmp, &inside_note.path).expect("idempotent delete of already-removed note");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn frontmatter_roundtrip_and_plain_markdown_has_zero_noise() {
        let empty = PageMeta::default();
        assert!(empty.is_empty());
        assert_eq!(empty.to_frontmatter(), None);
        let plain = compose_note_markdown_with_meta(&empty, "Plain Page", "Hello world");
        assert_eq!(plain, "# Plain Page\n\nHello world\n");

        // Leading horizontal divider must not be misread as frontmatter
        let divider_first = "---\n\nHello world\n---";
        let (parsed_empty, stripped) = PageMeta::parse_frontmatter(divider_first);
        assert!(parsed_empty.is_empty());
        assert_eq!(stripped, divider_first);

        let meta = PageMeta {
            icon: Some("🚀".to_string()),
            cover: Some("aurora".to_string()),
            pinned: true,
            tags: vec!["design".to_string(), "q4-spec".to_string()],
        };
        let md = compose_note_markdown_with_meta(&meta, "Launch Plan", "Ship fast.");
        assert!(md.starts_with("---\nicon: 🚀\ncover: aurora\npinned: true\ntags: design, q4-spec\n---\n"));

        let (rt_meta, rt_title, rt_body) = extract_page_meta_title_and_body("fallback", &md);
        assert_eq!(rt_meta, meta);
        assert_eq!(rt_title, "Launch Plan");
        assert_eq!(rt_body, "Ship fast.");

        // Also roundtrip through BlockDocument
        let doc = BlockDocument::parse_markdown("fallback", &md);
        assert_eq!(doc.meta, meta);
        assert_eq!(doc.title, "Launch Plan");
        let doc_rt = BlockDocument::parse_markdown("fallback", &doc.to_markdown());
        assert_eq!(doc_rt.meta, meta);
        assert_eq!(doc_rt.blocks.len(), doc.blocks.len());
    }

    #[test]
    fn notion_blocks_callout_toggle_numbered_and_visuals_roundtrip() {
        let source = "\
# Notion Spec

> [!TIP]
> Line one of tip
> Line two of tip

> [!WARNING]
> Watch latency

1. First step
2. Second step

<details><summary>Implementation Details</summary>

Hidden details paragraph.
</details>

<details open><summary>Open Notes</summary>

Visible note.
</details>

```chart
{\"title\":\"Ops\",\"points\":[{\"label\":\"A\",\"value\":10}]}
```

```mermaid
flowchart LR
  A[Input] --> B[Output]
```
";
        let doc = BlockDocument::parse_markdown("fallback", source);
        assert_eq!(doc.title, "Notion Spec");
        assert_eq!(doc.blocks.len(), 9);
        assert_eq!(
            doc.blocks[1].kind,
            BlockKind::Callout {
                tone: "tip".to_string()
            }
        );
        assert_eq!(doc.blocks[1].text, "Line one of tip\nLine two of tip");
        assert_eq!(
            doc.blocks[2].kind,
            BlockKind::Callout {
                tone: "warning".to_string()
            }
        );
        assert_eq!(doc.blocks[3].kind, BlockKind::Numbered);
        assert_eq!(doc.blocks[3].text, "First step");
        assert_eq!(doc.blocks[4].kind, BlockKind::Numbered);
        assert_eq!(doc.blocks[4].text, "Second step");
        assert_eq!(
            doc.blocks[5].kind,
            BlockKind::Toggle {
                summary: "Implementation Details".to_string(),
                open: false
            }
        );
        assert_eq!(doc.blocks[5].text, "Hidden details paragraph.");
        assert_eq!(
            doc.blocks[6].kind,
            BlockKind::Toggle {
                summary: "Open Notes".to_string(),
                open: true
            }
        );
        assert_eq!(doc.blocks[6].text, "Visible note.");
        assert_eq!(
            doc.blocks[7].kind,
            BlockKind::Code {
                lang: "chart".to_string()
            }
        );
        assert_eq!(
            doc.blocks[8].kind,
            BlockKind::Code {
                lang: "mermaid".to_string()
            }
        );

        let serialized = doc.to_markdown();
        assert!(serialized.contains("> [!TIP]\n> Line one of tip\n> Line two of tip"));
        assert!(serialized.contains("1. First step\n\n2. Second step"));
        assert!(serialized.contains("<details><summary>Implementation Details</summary>"));
        assert!(serialized.contains("<details open><summary>Open Notes</summary>"));

        let reparsed = BlockDocument::parse_markdown("fallback", &serialized);
        assert_eq!(reparsed.blocks.len(), doc.blocks.len());
        for (a, b) in doc.blocks.iter().zip(reparsed.blocks.iter()) {
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.text, b.text);
        }
    }

    #[test]
    fn reorder_doc_block_handles_forward_backward_end_noop_and_oob() {
        let make = || {
            vec![
                DocBlock::new(BlockKind::Paragraph, "A"),
                DocBlock::new(BlockKind::Paragraph, "B"),
                DocBlock::new(BlockKind::Paragraph, "C"),
                DocBlock::new(BlockKind::Paragraph, "D"),
            ]
        };
        fn texts(v: &[DocBlock]) -> Vec<&str> {
            v.iter().map(|b| b.text.as_str()).collect()
        }

        // Move A (0) before D (slot 3) -> [B, C, A, D]
        let mut v = make();
        assert!(reorder_doc_block(&mut v, 0, 3));
        assert_eq!(texts(&v), vec!["B", "C", "A", "D"]);

        // Move A (0) to end (slot 4) -> [B, C, D, A]
        let mut v = make();
        assert!(reorder_doc_block(&mut v, 0, 4));
        assert_eq!(texts(&v), vec!["B", "C", "D", "A"]);

        // Move D (3) to start (slot 0) -> [D, A, B, C]
        let mut v = make();
        assert!(reorder_doc_block(&mut v, 3, 0));
        assert_eq!(texts(&v), vec!["D", "A", "B", "C"]);

        // No-ops: same slot (1 -> 1) and immediately-after slot (1 -> 2)
        let mut v = make();
        assert!(!reorder_doc_block(&mut v, 1, 1));
        assert!(!reorder_doc_block(&mut v, 1, 2));
        assert_eq!(texts(&v), vec!["A", "B", "C", "D"]);

        // Out of bounds
        assert!(!reorder_doc_block(&mut v, 4, 0));
        assert!(!reorder_doc_block(&mut v, 0, 5));
    }

    #[test]
    fn detect_markdown_shortcut_covers_all_notion_triggers() {
        assert_eq!(
            detect_markdown_shortcut("# Title"),
            Some((BlockKind::Heading { level: 1 }, "Title".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("## Sub"),
            Some((BlockKind::Heading { level: 2 }, "Sub".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("### Small"),
            Some((BlockKind::Heading { level: 3 }, "Small".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("[] Buy coffee"),
            Some((BlockKind::Task { checked: false }, "Buy coffee".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("[ ] Ship it"),
            Some((BlockKind::Task { checked: false }, "Ship it".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("[x] Done"),
            Some((BlockKind::Task { checked: true }, "Done".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("- Item"),
            Some((BlockKind::Bullet, "Item".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("* Star"),
            Some((BlockKind::Bullet, "Star".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("1. First"),
            Some((BlockKind::Numbered, "First".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("> Quoted"),
            Some((BlockKind::Quote, "Quoted".to_string()))
        );
        assert_eq!(
            detect_markdown_shortcut("---"),
            Some((BlockKind::Divider, String::new()))
        );
        assert_eq!(detect_markdown_shortcut("```"), None);
        assert_eq!(
            detect_markdown_shortcut("``` "),
            Some((
                BlockKind::Code {
                    lang: String::new()
                },
                String::new()
            ))
        );
        assert_eq!(
            detect_markdown_shortcut("```rust "),
            Some((
                BlockKind::Code {
                    lang: "rust".to_string()
                },
                String::new()
            ))
        );
        assert_eq!(detect_markdown_shortcut("Plain text"), None);
    }

    #[test]
    fn frontmatter_sanitizes_yaml_injection_and_guards_empty_tags() {
        // Whitespace-only or delimiter-only tags must never emit broken "---\n---"
        let ws_only = PageMeta {
            icon: Some("  \r\n\t ".to_string()),
            cover: Some("\x00\n".to_string()),
            pinned: false,
            tags: vec!["   ".to_string(), "\n".to_string(), "[,]".to_string()],
        };
        assert!(ws_only.is_empty());
        assert_eq!(ws_only.to_frontmatter(), None);

        // Newline injection in scalar fields and delimiter injection in tags must be neutralized
        let injected = PageMeta {
            icon: Some("🚀\n---\n# Injected".to_string()),
            cover: Some("aurora\r\npinned: false".to_string()),
            pinned: true,
            tags: vec![
                "design,\n# bad".to_string(),
                "[q4]".to_string(),
                "  ".to_string(),
            ],
        };
        let fm = injected
            .to_frontmatter()
            .expect("sanitized metadata should emit frontmatter");
        let fm_lines: Vec<&str> = fm.lines().collect();
        assert_eq!(fm_lines.first().copied(), Some("---"));
        assert_eq!(fm_lines.last().copied(), Some("---"));
        // Exactly 4 key lines + 2 delimiters = 6 lines (no injected extra lines)
        assert_eq!(fm_lines.len(), 6);
        assert_eq!(fm_lines[1], "icon: 🚀---# Injected");
        assert_eq!(fm_lines[2], "cover: aurorapinned: false");
        assert_eq!(fm_lines[3], "pinned: true");
        assert_eq!(fm_lines[4], "tags: design# bad, q4");

        let composed = compose_note_markdown_with_meta(&injected, "Safe Page", "Real body");
        let (rt_meta, rt_title, rt_body) = extract_page_meta_title_and_body("fallback", &composed);
        assert_eq!(rt_title, "Safe Page");
        assert_eq!(rt_body, "Real body");
        assert_eq!(rt_meta.icon.as_deref(), Some("🚀---# Injected"));
        assert_eq!(rt_meta.cover.as_deref(), Some("aurorapinned: false"));
        assert!(rt_meta.pinned);
        assert_eq!(rt_meta.tags, vec!["design# bad", "q4"]);
    }

    #[test]
    fn empty_block_markers_roundtrip_without_degrading_to_paragraph() {
        let blocks = vec![
            DocBlock::new(BlockKind::Heading { level: 1 }, ""),
            DocBlock::new(BlockKind::Heading { level: 2 }, ""),
            DocBlock::new(BlockKind::Heading { level: 3 }, ""),
            DocBlock::new(BlockKind::Bullet, ""),
            DocBlock::new(BlockKind::Numbered, ""),
            DocBlock::new(BlockKind::Task { checked: false }, ""),
            DocBlock::new(BlockKind::Task { checked: true }, ""),
            DocBlock::new(BlockKind::Quote, ""),
        ];
        let serialized = serialize_body_blocks(&blocks);
        let parsed = parse_body_blocks(&serialized);
        assert_eq!(parsed.len(), blocks.len());
        for (orig, rt) in blocks.iter().zip(parsed.iter()) {
            assert_eq!(rt.kind, orig.kind);
            assert_eq!(rt.text, orig.text);
        }

        // Also check bare "*" marker parses as Bullet
        let star_parsed = parse_body_blocks("*");
        assert_eq!(star_parsed.len(), 1);
        assert_eq!(star_parsed[0].kind, BlockKind::Bullet);
        assert_eq!(star_parsed[0].text, "");
    }

    #[test]
    fn note_templates_parse_into_rich_blocks_and_valid_visuals() {
        let templates = note_templates();
        assert_eq!(templates.len(), 4);
        for (name, icon, cover, body) in templates {
            assert!(!name.is_empty());
            assert!(!icon.is_empty());
            assert!(!cover.is_empty());
            let blocks = parse_body_blocks(body);
            assert!(blocks.len() >= 4, "template {name} should have rich blocks");
            for b in &blocks {
                if let BlockKind::Code { lang } = &b.kind {
                    if lang == "chart" {
                        assert!(crate::visuals::parse_chart_spec(&b.text).is_some());
                    } else if lang == "mermaid" {
                        assert!(crate::visuals::parse_mermaid_diagram(&b.text).is_some());
                    }
                }
            }
        }
    }
}
