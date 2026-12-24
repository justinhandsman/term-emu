use crate::activity::now_unix_ms;
use crate::security::redact_secrets;
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

const MAX_PARSED_BLOCKS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInlineLink {
    pub ref_id: usize,
    pub text: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrowserBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        text: String,
    },
    Blockquote {
        text: String,
    },
    ListItem {
        text: String,
    },
    Code {
        text: String,
    },
    Link {
        ref_id: usize,
        text: String,
        href: String,
    },
    InlineLinks {
        links: Vec<BrowserInlineLink>,
    },
    Input {
        ref_id: usize,
        name: String,
        input_type: String,
        placeholder: String,
        value: String,
    },
    Button {
        ref_id: usize,
        label: String,
        href: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserInteractiveElement {
    pub ref_id: usize,
    pub role: String,
    pub label: String,
    pub href: Option<String>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserActionLog {
    pub timestamp_ms: u64,
    pub actor: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserTab {
    pub id: Uuid,
    pub url: String,
    pub title: String,
    pub status_code: Option<u16>,
    pub loading: bool,
    pub history: Vec<String>,
    pub history_index: usize,
    pub blocks: Vec<BrowserBlock>,
    pub interactive: Vec<BrowserInteractiveElement>,
    pub raw_html: String,
    pub error: Option<String>,
    #[serde(default)]
    pub webview_can_go_back: Option<bool>,
    #[serde(default)]
    pub webview_can_go_forward: Option<bool>,
}

impl BrowserTab {
    pub fn new_blank() -> Self {
        Self {
            id: Uuid::new_v4(),
            url: "about:meridian".to_string(),
            title: "Start".to_string(),
            status_code: Some(200),
            loading: false,
            history: vec!["about:meridian".to_string()],
            history_index: 0,
            blocks: vec![
                BrowserBlock::Heading {
                    level: 1,
                    text: "Meridian Browser".to_string(),
                },
                BrowserBlock::Paragraph {
                    text: "Enter a URL, search the web, or let a Coding Agent drive this pane via TERM_EMU_BROWSER_URL.".to_string(),
                },
            ],
            interactive: Vec::new(),
            raw_html: String::new(),
            error: None,
            webview_can_go_back: None,
            webview_can_go_forward: None,
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.webview_can_go_back.unwrap_or(self.history_index > 0)
    }

    pub fn can_go_forward(&self) -> bool {
        self.webview_can_go_forward
            .unwrap_or(self.history_index + 1 < self.history.len())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserSessionState {
    pub tabs: Vec<BrowserTab>,
    pub active_tab_id: Uuid,
    pub action_log: Vec<BrowserActionLog>,
    pub revision: u64,
}

impl Default for BrowserSessionState {
    fn default() -> Self {
        let initial = BrowserTab::new_blank();
        let active_tab_id = initial.id;
        Self {
            tabs: vec![initial],
            active_tab_id,
            action_log: Vec::new(),
            revision: 1,
        }
    }
}

impl BrowserSessionState {
    pub fn active_tab(&self) -> Option<&BrowserTab> {
        self.tabs
            .iter()
            .find(|t| t.id == self.active_tab_id)
            .or_else(|| self.tabs.first())
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut BrowserTab> {
        let active_id = self.active_tab_id;
        if let Some(pos) = self.tabs.iter().position(|t| t.id == active_id) {
            return self.tabs.get_mut(pos);
        }
        self.tabs.first_mut()
    }

    pub fn push_log(&mut self, actor: &str, summary: impl Into<String>) {
        self.action_log.push(BrowserActionLog {
            timestamp_ms: now_unix_ms(),
            actor: actor.to_string(),
            summary: redact_secrets(&summary.into()),
        });
        if self.action_log.len() > 40 {
            let drop_n = self.action_log.len() - 40;
            self.action_log.drain(0..drop_n);
        }
        self.revision = self.revision.saturating_add(1);
    }

    pub fn agent_state_json(&self) -> Value {
        self.agent_state_json_with_host(false)
    }

    pub fn agent_state_json_with_host(&self, webview_attached: bool) -> Value {
        let Some(tab) = self.active_tab() else {
            return json!({
                "error": "no active browser tab",
                "webview_attached": webview_attached,
                "tabs": [],
            });
        };
        let text_preview: String = tab
            .blocks
            .iter()
            .filter_map(|b| match b {
                BrowserBlock::Heading { text, .. }
                | BrowserBlock::Paragraph { text }
                | BrowserBlock::Blockquote { text }
                | BrowserBlock::ListItem { text }
                | BrowserBlock::Code { text } => Some(text.as_str()),
                _ => None,
            })
            .take(40)
            .collect::<Vec<_>>()
            .join("\n");

        let tabs_json: Vec<Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, t)| {
                json!({
                    "id": t.id.to_string(),
                    "index": index,
                    "title": t.title,
                    "url": t.url,
                    "active": t.id == self.active_tab_id,
                    "loading": t.loading,
                })
            })
            .collect();

        json!({
            "webview_attached": webview_attached,
            "active_tab_id": tab.id.to_string(),
            "tab_count": self.tabs.len(),
            "tabs": tabs_json,
            "url": tab.url,
            "title": tab.title,
            "status_code": tab.status_code,
            "loading": tab.loading,
            "can_go_back": tab.can_go_back(),
            "can_go_forward": tab.can_go_forward(),
            "error": tab.error,
            "interactive": tab.interactive,
            "text_preview": text_preview,
        })
    }
}

fn normalize_http_scheme(trimmed: &str) -> Option<String> {
    if let Some(prefix) = trimmed.get(..7)
        && prefix.eq_ignore_ascii_case("http://")
    {
        return Some(format!("http://{}", &trimmed[7..]));
    }
    if let Some(prefix) = trimmed.get(..8)
        && prefix.eq_ignore_ascii_case("https://")
    {
        return Some(format!("https://{}", &trimmed[8..]));
    }
    None
}

fn is_about_scheme(trimmed: &str) -> bool {
    trimmed
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("about:"))
}

/// Normalizes user/agent URL input (auto-adding `http://` for localhost or `https://` for domains).
pub fn normalize_browser_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_about_scheme(trimmed) {
        return "about:meridian".to_string();
    }
    if let Some(normalized) = normalize_http_scheme(trimmed) {
        return normalized;
    }
    if is_local_host_input(trimmed) {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    }
}

/// Smart omnibox URL-vs-search resolver:
/// - `about:...` or blank -> `about:meridian`
/// - Explicit `http://` / `https://` (case-insensitive) -> pass through with canonical lowercase scheme
/// - `localhost`, `127.0.0.1`, `0.0.0.0`, `[::1]` -> `http://...`
/// - Domain/host-like input (no spaces, contains `.` in host) -> `https://...`
/// - Anything else (plain search query) -> `https://www.google.com/search?q=<percent_encoded>`
pub fn resolve_omnibox_input(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_about_scheme(trimmed) {
        return "about:meridian".to_string();
    }
    if let Some(normalized) = normalize_http_scheme(trimmed) {
        return normalized;
    }
    if is_local_host_input(trimmed) {
        return format!("http://{trimmed}");
    }
    if looks_like_domain_input(trimmed) {
        return format!("https://{trimmed}");
    }
    format!(
        "https://www.google.com/search?q={}",
        percent_encode_query_component(trimmed)
    )
}

fn has_host_delimiter_boundary(rest: &str) -> bool {
    rest.is_empty()
        || rest.starts_with(':')
        || rest.starts_with('/')
        || rest.starts_with('?')
        || rest.starts_with('#')
}

fn is_local_host_input(trimmed: &str) -> bool {
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return has_host_delimiter_boundary(rest);
        }
    }
    false
}

fn looks_like_domain_input(trimmed: &str) -> bool {
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let authority = trimmed.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(port) = port_opt
        && (port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.contains('.')
}

/// Resolves a relative `<a href>` against the current page URL.
pub fn resolve_href(base_url: &str, href: &str) -> String {
    let h = href.trim();
    if let Some(normalized) = normalize_http_scheme(h) {
        return normalized;
    }
    if h.starts_with("//") {
        let scheme = if base_url.starts_with("http://") {
            "http:"
        } else {
            "https:"
        };
        return format!("{scheme}{h}");
    }
    let origin = extract_origin(base_url);
    if h.starts_with('/') {
        return format!("{origin}{h}");
    }
    let base_dir = base_url
        .strip_prefix(&origin)
        .and_then(|path| path.rsplit_once('/').map(|(p, _)| format!("{origin}{p}")))
        .unwrap_or(origin);
    format!("{base_dir}/{h}")
}

fn extract_origin(url: &str) -> String {
    if let Some(scheme_end) = url.find("://")
        && let Some(rest) = url.get(scheme_end + 3..)
    {
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(origin) = url.get(..scheme_end + 3 + host_end) {
            return origin.to_string();
        }
    }
    url.to_string()
}

fn percent_encode_query_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 0x0F)]));
        }
    }
    out
}

fn build_get_query_url(current_url: &str, param_name: &str, value: &str) -> String {
    let without_frag = current_url.split('#').next().unwrap_or(current_url);
    let encoded_name = percent_encode_query_component(param_name);
    let encoded_value = percent_encode_query_component(value);
    let (base, existing_query) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };
    let mut pairs: Vec<String> = existing_query
        .map(|q| {
            q.split('&')
                .filter(|pair| !pair.is_empty())
                .filter(|pair| {
                    let key = pair.split('=').next().unwrap_or("");
                    key != encoded_name && key != param_name
                })
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    pairs.push(format!("{encoded_name}={encoded_value}"));
    format!("{base}?{}", pairs.join("&"))
}

/// Parsed page representation produced from raw HTML.
#[derive(Debug, Clone)]
pub struct ParsedWebPage {
    pub title: String,
    pub blocks: Vec<BrowserBlock>,
    pub interactive: Vec<BrowserInteractiveElement>,
}

/// Pure-Rust HTML DOM extractor turning any web page into structured GPUI blocks + numbered interactive refs.
pub fn parse_html_document(base_url: &str, html: &str) -> ParsedWebPage {
    let title = extract_tag_text(html, "title")
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| base_url.to_string());

    // Strip HTML comments, script, and style bodies so JS/CSS noise never pollutes page text.
    let without_comments = strip_html_comments(html);
    let cleaned = strip_tag_blocks(&strip_tag_blocks(&without_comments, "script"), "style");

    let mut blocks = Vec::new();
    let mut interactive = Vec::new();
    let mut next_ref = 1usize;

    // `to_ascii_lowercase` preserves exact byte offsets and UTF-8 char boundaries for all Unicode text.
    let lower = cleaned.to_ascii_lowercase();
    let bytes = cleaned.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && blocks.len() < MAX_PARSED_BLOCKS {
        if bytes.get(i).copied() != Some(b'<') {
            i += 1;
            continue;
        }
        let Some(rest) = cleaned.get(i..) else {
            break;
        };
        let Some(tag_end_rel) = rest.find('>') else {
            break;
        };
        let tag_end = i + tag_end_rel;
        let Some(tag_inner) = cleaned.get(i + 1..tag_end).map(str::trim) else {
            i = tag_end + 1;
            continue;
        };
        let Some(tag_lower) = lower.get(i + 1..tag_end).map(str::trim) else {
            i = tag_end + 1;
            continue;
        };

        if tag_lower.starts_with('/') || tag_lower.starts_with('!') {
            i = tag_end + 1;
            continue;
        }

        let tag_name = tag_lower
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        match tag_name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = match tag_name {
                    "h1" => 1,
                    "h2" => 2,
                    "h3" => 3,
                    "h4" => 4,
                    "h5" => 5,
                    _ => 6,
                };
                if let Some((content, after)) =
                    read_until_close(&cleaned, &lower, tag_end + 1, tag_name)
                {
                    let text = decode_entities(&strip_tags(&content));
                    if !text.is_empty() {
                        blocks.push(BrowserBlock::Heading { level, text });
                    }
                    let inline_links =
                        harvest_links_in_fragment(base_url, &content, &mut interactive, &mut next_ref);
                    if !inline_links.is_empty() && blocks.len() < MAX_PARSED_BLOCKS {
                        blocks.push(BrowserBlock::InlineLinks {
                            links: inline_links,
                        });
                    }
                    i = after;
                    continue;
                }
            }
            "p" => {
                if let Some((content, after)) = read_until_close(&cleaned, &lower, tag_end + 1, "p")
                {
                    let text = decode_entities(&strip_tags(&content));
                    let inline_links =
                        harvest_links_in_fragment(base_url, &content, &mut interactive, &mut next_ref);
                    push_text_and_inline_links(
                        text,
                        2,
                        inline_links,
                        |t| BrowserBlock::Paragraph { text: t },
                        &mut blocks,
                    );
                    i = after;
                    continue;
                }
            }
            "blockquote" => {
                if let Some((content, after)) =
                    read_until_close(&cleaned, &lower, tag_end + 1, "blockquote")
                {
                    let text = decode_entities(&strip_tags(&content));
                    let inline_links =
                        harvest_links_in_fragment(base_url, &content, &mut interactive, &mut next_ref);
                    push_text_and_inline_links(
                        text,
                        1,
                        inline_links,
                        |t| BrowserBlock::Blockquote { text: t },
                        &mut blocks,
                    );
                    i = after;
                    continue;
                }
            }
            "li" => {
                if let Some((content, after)) =
                    read_until_close(&cleaned, &lower, tag_end + 1, "li")
                {
                    let text = decode_entities(&strip_tags(&content));
                    let inline_links =
                        harvest_links_in_fragment(base_url, &content, &mut interactive, &mut next_ref);
                    push_text_and_inline_links(
                        text,
                        1,
                        inline_links,
                        |t| BrowserBlock::ListItem { text: t },
                        &mut blocks,
                    );
                    i = after;
                    continue;
                }
            }
            "pre" => {
                if let Some((content, after)) =
                    read_until_close(&cleaned, &lower, tag_end + 1, "pre")
                {
                    let text = decode_entities(&strip_tags_preserve_lines(&content));
                    if !text.trim().is_empty() {
                        blocks.push(BrowserBlock::Code { text });
                    }
                    i = after;
                    continue;
                }
            }
            "a" => {
                let href = extract_attr(tag_inner, "href");
                if let Some((content, after)) = read_until_close(&cleaned, &lower, tag_end + 1, "a")
                {
                    let label = decode_entities(&strip_tags(&content));
                    if let Some(raw_href) = href
                        && is_navigable_href(&raw_href)
                        && !label.is_empty()
                    {
                        let resolved = resolve_href(base_url, &raw_href);
                        let ref_id = next_ref;
                        next_ref += 1;
                        interactive.push(BrowserInteractiveElement {
                            ref_id,
                            role: "link".to_string(),
                            label: label.clone(),
                            href: Some(resolved.clone()),
                            value: String::new(),
                        });
                        blocks.push(BrowserBlock::Link {
                            ref_id,
                            text: label,
                            href: resolved,
                        });
                    }
                    i = after;
                    continue;
                }
            }
            "button" => {
                if let Some((content, after)) =
                    read_until_close(&cleaned, &lower, tag_end + 1, "button")
                {
                    let label = decode_entities(&strip_tags(&content));
                    if !label.is_empty() {
                        let ref_id = next_ref;
                        next_ref += 1;
                        interactive.push(BrowserInteractiveElement {
                            ref_id,
                            role: "button".to_string(),
                            label: label.clone(),
                            href: None,
                            value: String::new(),
                        });
                        blocks.push(BrowserBlock::Button {
                            ref_id,
                            label,
                            href: None,
                        });
                    }
                    i = after;
                    continue;
                }
            }
            "input" | "textarea" => {
                let input_type =
                    extract_attr(tag_inner, "type").unwrap_or_else(|| "text".to_string());
                if input_type.eq_ignore_ascii_case("hidden") {
                    i = tag_end + 1;
                    continue;
                }
                let name = extract_attr(tag_inner, "name")
                    .or_else(|| extract_attr(tag_inner, "id"))
                    .unwrap_or_default();
                let placeholder = extract_attr(tag_inner, "placeholder").unwrap_or_default();
                let value = extract_attr(tag_inner, "value").unwrap_or_default();
                let ref_id = next_ref;
                next_ref += 1;
                let label = if !placeholder.is_empty() {
                    placeholder.clone()
                } else if !name.is_empty() {
                    name.clone()
                } else {
                    input_type.clone()
                };
                interactive.push(BrowserInteractiveElement {
                    ref_id,
                    role: format!("input[{input_type}]"),
                    label,
                    href: None,
                    value: value.clone(),
                });
                blocks.push(BrowserBlock::Input {
                    ref_id,
                    name,
                    input_type,
                    placeholder,
                    value,
                });
            }
            _ => {}
        }
        i = tag_end + 1;
    }

    if blocks.is_empty() {
        let fallback = decode_entities(&strip_tags(&cleaned));
        if !fallback.is_empty() {
            let truncated: String = fallback.chars().take(4000).collect();
            blocks.push(BrowserBlock::Paragraph { text: truncated });
        }
    }

    ParsedWebPage {
        title,
        blocks,
        interactive,
    }
}

fn push_text_and_inline_links(
    text: String,
    min_text_len: usize,
    inline_links: Vec<BrowserInlineLink>,
    make_block: impl FnOnce(String) -> BrowserBlock,
    blocks: &mut Vec<BrowserBlock>,
) {
    // If a paragraph or list item contains only a single link with identical text,
    // emit a single clean Link block rather than duplicating the label twice.
    if inline_links.len() == 1
        && let Some(only) = inline_links.first()
        && only.text == text
    {
        if blocks.len() < MAX_PARSED_BLOCKS {
            blocks.push(BrowserBlock::Link {
                ref_id: only.ref_id,
                text: only.text.clone(),
                href: only.href.clone(),
            });
        }
        return;
    }

    if text.len() >= min_text_len && blocks.len() < MAX_PARSED_BLOCKS {
        blocks.push(make_block(text));
    }
    if !inline_links.is_empty() && blocks.len() < MAX_PARSED_BLOCKS {
        blocks.push(BrowserBlock::InlineLinks {
            links: inline_links,
        });
    }
}

fn is_navigable_href(raw_href: &str) -> bool {
    let trimmed = raw_href.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('#')
        && !trimmed
            .get(..11)
            .is_some_and(|p| p.eq_ignore_ascii_case("javascript:"))
}

fn harvest_links_in_fragment(
    base_url: &str,
    fragment: &str,
    interactive: &mut Vec<BrowserInteractiveElement>,
    next_ref: &mut usize,
) -> Vec<BrowserInlineLink> {
    let lower = fragment.to_ascii_lowercase();
    let mut inline_links = Vec::new();
    let mut cursor = 0usize;
    while let Some(rest_lower) = lower.get(cursor..) {
        let Some(rel) = rest_lower.find("<a") else {
            break;
        };
        let start = cursor + rel;
        let next_byte = lower.as_bytes().get(start + 2).copied();
        if !matches!(next_byte, Some(b' ' | b'\t' | b'\n' | b'\r' | b'>')) {
            cursor = start + 2;
            continue;
        }
        let Some(tag_rest) = fragment.get(start..) else {
            break;
        };
        let Some(gt_rel) = tag_rest.find('>') else {
            break;
        };
        let gt = start + gt_rel;
        let Some(tag_inner) = fragment.get(start + 1..gt) else {
            cursor = gt + 1;
            continue;
        };
        let href = extract_attr(tag_inner, "href");
        if let Some((inner, after)) = read_until_close(fragment, &lower, gt + 1, "a") {
            let label = decode_entities(&strip_tags(&inner));
            if let Some(raw_href) = href
                && is_navigable_href(&raw_href)
                && !label.is_empty()
            {
                let resolved = resolve_href(base_url, &raw_href);
                let ref_id = *next_ref;
                *next_ref += 1;
                interactive.push(BrowserInteractiveElement {
                    ref_id,
                    role: "link".to_string(),
                    label: label.clone(),
                    href: Some(resolved.clone()),
                    value: String::new(),
                });
                inline_links.push(BrowserInlineLink {
                    ref_id,
                    text: label,
                    href: resolved,
                });
            }
            cursor = after;
        } else {
            cursor = gt + 1;
        }
    }
    inline_links
}

fn read_until_close(
    source: &str,
    lower: &str,
    content_start: usize,
    tag_name: &str,
) -> Option<(String, usize)> {
    let close_pat = format!("</{tag_name}");
    let rest_lower = lower.get(content_start..)?;
    let rel = rest_lower.find(&close_pat)?;
    let close_start = content_start + rel;
    let close_tail = lower.get(close_start..)?;
    let close_end_rel = close_tail.find('>')?;
    let content = source.get(content_start..close_start)?;
    Some((content.to_string(), close_start + close_end_rel + 1))
}

fn extract_tag_text(html: &str, tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let start = lower.find(&open)?;
    let gt = start + lower.get(start..)?.find('>')?;
    let (content, _) = read_until_close(html, &lower, gt + 1, tag)?;
    Some(decode_entities(&strip_tags(&content)))
}

fn strip_html_comments(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(rest) = html.get(cursor..) {
        if let Some(rel) = rest.find("<!--") {
            let start = cursor + rel;
            if let Some(prefix) = html.get(cursor..start) {
                out.push_str(prefix);
            }
            if let Some(after_open) = html.get(start + 4..)
                && let Some(end_rel) = after_open.find("-->")
            {
                cursor = start + 4 + end_rel + 3;
            } else {
                return out;
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

fn strip_tag_blocks(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(rest_lower) = lower.get(cursor..) {
        let Some(rel) = rest_lower.find(&open) else {
            if let Some(tail) = html.get(cursor..) {
                out.push_str(tail);
            }
            break;
        };
        let start = cursor + rel;
        if let Some(prefix) = html.get(cursor..start) {
            out.push_str(prefix);
        }
        if let Some(from_open) = lower.get(start..)
            && let Some(end_rel) = from_open.find(&close)
        {
            cursor = start + end_rel + close.len();
        } else {
            return out;
        }
    }
    out
}

fn extract_attr(tag_inner: &str, attr_name: &str) -> Option<String> {
    let lower = tag_inner.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = lower.find(&needle)?;
    let rest = tag_inner.get(pos + needle.len()..)?.trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        Some(decode_entities(stripped.get(..end)?))
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        Some(decode_entities(stripped.get(..end)?))
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(decode_entities(rest.get(..end)?))
    }
}

fn strip_tags(input: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags_preserve_lines(input: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&hellip;", "…")
        .replace("&rsquo;", "’")
        .replace("&lsquo;", "‘")
        .replace("&rdquo;", "”")
        .replace("&ldquo;", "“")
        .replace("&copy;", "©")
        .replace("&amp;", "&")
}

/// Fetches a URL over HTTP/HTTPS via `curl` and parses it into a `ParsedWebPage`.
pub fn fetch_web_page(url: &str) -> Result<(u16, String, ParsedWebPage)> {
    let normalized = normalize_browser_url(url);
    if normalized == "about:meridian" {
        let blank = BrowserTab::new_blank();
        return Ok((
            200,
            String::new(),
            ParsedWebPage {
                title: blank.title,
                blocks: blank.blocks,
                interactive: blank.interactive,
            },
        ));
    }

    let output = Command::new("curl")
        .args([
            "-sS",
            "-L",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "--max-time",
            "15",
            "-A",
            "Meridian-GPUI/1.0 (term-emu)",
            "-w",
            "\n%{http_code}",
            &normalized,
        ])
        .output()
        .context("failed to execute curl for Meridian browser fetch")?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(anyhow!(if err.is_empty() {
            format!("Failed to load {normalized}")
        } else {
            err
        }));
    }

    let raw = String::from_utf8_lossy(&output.stdout).to_string();
    let (body, code_str) = raw
        .rsplit_once('\n')
        .map(|(b, s)| (b.to_string(), s.trim().to_string()))
        .unwrap_or((raw, "200".to_string()));
    let status = code_str.parse::<u16>().unwrap_or(200);
    let parsed = parse_html_document(&normalized, &body);
    Ok((status, body, parsed))
}

/// Command queued by the Agent Control Bridge for execution inside a live native WebView.
#[derive(Debug)]
pub enum BrowserWebViewCommand {
    Navigate {
        tab_id: Uuid,
        url: String,
    },
    ClickRef {
        tab_id: Uuid,
        ref_id: usize,
        label: String,
        href: Option<String>,
    },
    TypeRef {
        tab_id: Uuid,
        ref_id: usize,
        text: String,
    },
    SubmitRef {
        tab_id: Uuid,
        ref_id: usize,
        text: String,
        fallback_url: Option<String>,
    },
    GoBack {
        tab_id: Uuid,
    },
    GoForward {
        tab_id: Uuid,
    },
    Reload {
        tab_id: Uuid,
    },
    CloseTab {
        tab_id: Uuid,
    },
    Eval {
        tab_id: Uuid,
        script: String,
        respond: mpsc::SyncSender<Result<String, String>>,
    },
    Screenshot {
        tab_id: Uuid,
        path: PathBuf,
        respond: mpsc::SyncSender<Result<(u32, u32), String>>,
    },
}

/// Shared live Browser Controller + local loopback HTTP server so Coding Agents can drive
/// the native Browser Pane directly (`GET /state`, `POST /navigate`, `/click`, `/type`, `/submit`, etc.).
pub struct BrowserControlBridge {
    pub state: Arc<Mutex<BrowserSessionState>>,
    pub endpoint_url: String,
    pub auth_token: String,
    pending_commands: Arc<Mutex<Vec<BrowserWebViewCommand>>>,
    webview_hosts: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
}

impl BrowserControlBridge {
    pub fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .context("failed to bind local agent browser control bridge")?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let state = Arc::new(Mutex::new(BrowserSessionState::default()));
        let auth_token = Uuid::new_v4().to_string();
        let pending_commands = Arc::new(Mutex::new(Vec::new()));
        let webview_hosts = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let endpoint_url = format!("http://127.0.0.1:{}", addr.port());

        let state_bg = Arc::clone(&state);
        let token_bg = auth_token.clone();
        let cmds_bg = Arc::clone(&pending_commands);
        let hosts_bg = Arc::clone(&webview_hosts);
        let shutdown_bg = Arc::clone(&shutdown);

        thread::spawn(move || {
            while !shutdown_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&state_bg);
                        let tok = token_bg.clone();
                        let cmds = Arc::clone(&cmds_bg);
                        let hosts = Arc::clone(&hosts_bg);
                        thread::spawn(move || {
                            let _ = handle_http_request(stream, &st, &tok, &cmds, &hosts);
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(35));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            state,
            endpoint_url,
            auth_token,
            pending_commands,
            webview_hosts,
            shutdown,
        })
    }

    pub fn attach_webview_host(&self) {
        self.webview_hosts.fetch_add(1, Ordering::Relaxed);
    }

    pub fn detach_webview_host(&self) {
        let _ = self
            .webview_hosts
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(1))
            });
    }

    pub fn drain_webview_commands(&self) -> Vec<BrowserWebViewCommand> {
        let mut guard = self.pending_commands.lock();
        std::mem::take(&mut *guard)
    }

    /// Records the start of a live WebView navigation in `BrowserSessionState` without running `curl`.
    pub fn begin_webview_navigation(&self, tab_id: Uuid, url: &str, actor: &str) {
        begin_webview_navigation_shared(&self.state, tab_id, url, actor);
    }

    /// Synchronizes live `WKWebView` metadata (URL, title, loading state, back/forward history flags)
    /// into `BrowserSessionState`. Returns `true` only if at least one field changed.
    pub fn sync_live_tab_metadata(
        &self,
        tab_id: Uuid,
        url: &str,
        title: &str,
        is_loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    ) -> bool {
        let mut guard = self.state.lock();
        let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };

        let mut changed = false;
        let clean_url = url.trim();
        if !clean_url.is_empty() && tab.url != clean_url {
            tab.url = clean_url.to_string();
            tab.status_code = None;
            if tab.history.last().map(String::as_str) != Some(clean_url) {
                let keep = (tab.history_index + 1).min(tab.history.len());
                tab.history.truncate(keep);
                tab.history.push(clean_url.to_string());
                tab.history_index = tab.history.len().saturating_sub(1);
            }
            changed = true;
        }

        let clean_title = title.trim();
        let next_title = if !clean_title.is_empty() {
            Some(clean_title.to_string())
        } else if (tab.title.is_empty() || tab.title == "Start") && !tab.url.is_empty() {
            Some(fallback_title_from_url(&tab.url))
        } else {
            None
        };
        if let Some(t) = next_title
            && tab.title != t
        {
            tab.title = t;
            changed = true;
        }

        if tab.loading != is_loading {
            tab.loading = is_loading;
            changed = true;
        }
        if tab.webview_can_go_back != Some(can_go_back) {
            tab.webview_can_go_back = Some(can_go_back);
            changed = true;
        }
        if tab.webview_can_go_forward != Some(can_go_forward) {
            tab.webview_can_go_forward = Some(can_go_forward);
            changed = true;
        }
        if tab.error.is_some() && !clean_url.is_empty() && clean_url != "about:meridian" {
            tab.error = None;
            changed = true;
        }

        if changed {
            guard.revision = guard.revision.saturating_add(1);
        }
        changed
    }

    /// Records a load error for `tab_id` and clears its `loading` flag.
    pub fn set_tab_error(&self, tab_id: Uuid, message: impl Into<String>) {
        let msg = message.into();
        let mut guard = self.state.lock();
        if let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.loading = false;
            tab.error = Some(msg.clone());
            guard.push_log("browser", format!("error: {msg}"));
        }
    }

    /// Clears the `loading` flag on `tab_id` if currently set. Returns `true` if state changed.
    pub fn clear_tab_loading(&self, tab_id: Uuid) -> bool {
        let mut guard = self.state.lock();
        if let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == tab_id)
            && tab.loading
        {
            tab.loading = false;
            guard.revision = guard.revision.saturating_add(1);
            return true;
        }
        false
    }

    /// Synchronizes a live rendered HTML snapshot captured from `WKWebView` so `Refs`, `Source`,
    /// and Agent `GET /state` reflect the actual post-JavaScript DOM.
    pub fn sync_live_dom_snapshot(
        &self,
        tab_id: Uuid,
        url: &str,
        title: &str,
        raw_html: &str,
    ) -> bool {
        let parsed = parse_html_document(url, raw_html);
        let mut guard = self.state.lock();
        let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };
        if tab.url != url {
            return false;
        }
        let resolved_title = if !title.trim().is_empty() {
            title.trim().to_string()
        } else {
            parsed.title
        };
        tab.title = resolved_title;
        tab.blocks = parsed.blocks;
        tab.interactive = parsed.interactive;
        tab.raw_html = raw_html.to_string();
        tab.error = None;
        guard.revision = guard.revision.saturating_add(1);
        true
    }

    /// Lightweight revision check without cloning the full `BrowserSessionState`.
    pub fn revision(&self) -> u64 {
        self.state.lock().revision
    }

    pub fn snapshot(&self) -> BrowserSessionState {
        self.state.lock().clone()
    }

    /// Generates an actionable prompt snippet telling a Coding Agent how to control this live Browser Pane.
    pub fn agent_instructions_prompt(&self) -> String {
        format!(
            "You can control the live Meridian Browser Pane via local HTTP API at {}:\n\
             - Inspect current page & interactive element refs:\n  curl -sS -H \"Authorization: Bearer {}\" {}/state\n\
             - Navigate to URL:\n  curl -sS -X POST -H \"Authorization: Bearer {}\" -H \"Content-Type: application/json\" -d '{{\"url\":\"http://localhost:3000\"}}' {}/navigate\n\
             - Click link/button by ref or label:\n  curl -sS -X POST -H \"Authorization: Bearer {}\" -H \"Content-Type: application/json\" -d '{{\"ref\":1}}' {}/click\n\
             - Type into an input by ref:\n  curl -sS -X POST -H \"Authorization: Bearer {}\" -H \"Content-Type: application/json\" -d '{{\"ref\":2,\"text\":\"hello\"}}' {}/type\n\
             - Submit an input as GET query:\n  curl -sS -X POST -H \"Authorization: Bearer {}\" -H \"Content-Type: application/json\" -d '{{\"ref\":2,\"text\":\"hello\"}}' {}/submit",
            self.endpoint_url,
            self.auth_token,
            self.endpoint_url,
            self.auth_token,
            self.endpoint_url,
            self.auth_token,
            self.endpoint_url,
            self.auth_token,
            self.endpoint_url,
            self.auth_token,
            self.endpoint_url,
        )
    }

    pub fn navigate(&self, url: &str, actor: &str) -> Result<()> {
        navigate_shared(&self.state, url, actor)
    }

    pub fn click_ref(&self, ref_id: usize, actor: &str) -> Result<String> {
        click_shared(&self.state, Some(ref_id), None, actor)
    }

    pub fn type_into_ref(&self, ref_id: usize, text: &str, actor: &str) -> Result<()> {
        type_shared(&self.state, ref_id, text, actor)
    }

    /// Updates the input value for `ref_id`, and when on an HTTP(S) page navigates via
    /// a percent-encoded GET query parameter using the input's `name` (falling back to `"q"`).
    pub fn submit_input_ref(&self, ref_id: usize, text: &str, actor: &str) -> Result<String> {
        submit_input_shared(&self.state, ref_id, text, actor)
    }

    pub fn go_back(&self, actor: &str) -> Result<()> {
        let target = {
            let mut guard = self.state.lock();
            let Some(tab) = guard.active_tab_mut() else {
                return Err(anyhow!("no active tab"));
            };
            if !tab.can_go_back() {
                None
            } else {
                let next_index = tab.history_index.saturating_sub(1);
                if let Some(url) = tab.history.get(next_index).cloned() {
                    tab.history_index = next_index;
                    Some((tab.id, url))
                } else {
                    None
                }
            }
        };
        let Some((tab_id, url)) = target else {
            return Ok(());
        };
        load_into_tab(&self.state, tab_id, &url, actor, false)
    }

    pub fn go_forward(&self, actor: &str) -> Result<()> {
        let target = {
            let mut guard = self.state.lock();
            let Some(tab) = guard.active_tab_mut() else {
                return Err(anyhow!("no active tab"));
            };
            if !tab.can_go_forward() {
                None
            } else {
                let next_index = tab.history_index + 1;
                if let Some(url) = tab.history.get(next_index).cloned() {
                    tab.history_index = next_index;
                    Some((tab.id, url))
                } else {
                    None
                }
            }
        };
        let Some((tab_id, url)) = target else {
            return Ok(());
        };
        load_into_tab(&self.state, tab_id, &url, actor, false)
    }

    pub fn reload(&self, actor: &str) -> Result<()> {
        let (tab_id, url) = {
            let guard = self.state.lock();
            let Some(tab) = guard.active_tab() else {
                return Err(anyhow!("no active tab"));
            };
            (tab.id, tab.url.clone())
        };
        load_into_tab(&self.state, tab_id, &url, actor, false)
    }

    pub fn new_tab(&self, url: Option<&str>, actor: &str) -> Uuid {
        let tab = BrowserTab::new_blank();
        let id = tab.id;
        {
            let mut guard = self.state.lock();
            guard.tabs.push(tab);
            guard.active_tab_id = id;
            guard.push_log(actor, "Opened new browser tab");
        }
        if let Some(target) = url
            && !target.trim().is_empty()
        {
            let normalized = normalize_browser_url(target);
            let _ = load_into_tab(&self.state, id, &normalized, actor, true);
        }
        id
    }

    pub fn select_tab(&self, tab_id: Uuid) {
        let mut guard = self.state.lock();
        if guard.tabs.iter().any(|t| t.id == tab_id) {
            guard.active_tab_id = tab_id;
            guard.revision = guard.revision.saturating_add(1);
        }
    }

    pub fn close_tab(&self, tab_id: Uuid) {
        let mut guard = self.state.lock();
        if guard.tabs.len() <= 1 {
            let blank = BrowserTab::new_blank();
            let id = blank.id;
            guard.tabs = vec![blank];
            guard.active_tab_id = id;
            guard.revision = guard.revision.saturating_add(1);
            return;
        }
        if let Some(pos) = guard.tabs.iter().position(|t| t.id == tab_id) {
            guard.tabs.remove(pos);
            if guard.active_tab_id == tab_id {
                let next_idx = pos.min(guard.tabs.len().saturating_sub(1));
                if let Some(next_tab) = guard.tabs.get(next_idx) {
                    guard.active_tab_id = next_tab.id;
                }
            }
            guard.revision = guard.revision.saturating_add(1);
        }
    }
}

impl Drop for BrowserControlBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

fn navigate_shared(state: &Arc<Mutex<BrowserSessionState>>, raw_url: &str, actor: &str) -> Result<()> {
    let url = normalize_browser_url(raw_url);
    let target_tab_id = {
        let guard = state.lock();
        guard
            .active_tab()
            .map(|t| t.id)
            .ok_or_else(|| anyhow!("no active browser tab"))?
    };
    load_into_tab(state, target_tab_id, &url, actor, true)
}

fn load_into_tab(
    state: &Arc<Mutex<BrowserSessionState>>,
    target_tab_id: Uuid,
    url: &str,
    actor: &str,
    push_history: bool,
) -> Result<()> {
    load_into_tab_with(state, target_tab_id, url, actor, push_history, fetch_web_page)
}

fn load_into_tab_with<F>(
    state: &Arc<Mutex<BrowserSessionState>>,
    target_tab_id: Uuid,
    url: &str,
    actor: &str,
    push_history: bool,
    fetcher: F,
) -> Result<()>
where
    F: FnOnce(&str) -> Result<(u16, String, ParsedWebPage)>,
{
    {
        let mut guard = state.lock();
        let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == target_tab_id) else {
            return Err(anyhow!("target browser tab no longer exists"));
        };
        tab.url = url.to_string();
        tab.loading = true;
        tab.error = None;
        if push_history {
            let keep = (tab.history_index + 1).min(tab.history.len());
            tab.history.truncate(keep);
            if tab.history.last().map(String::as_str) != Some(url) {
                tab.history.push(url.to_string());
            }
            tab.history_index = tab.history.len().saturating_sub(1);
        }
        guard.push_log(actor, format!("navigate → {url}"));
    }

    match fetcher(url) {
        Ok((status, raw_html, parsed)) => {
            let mut guard = state.lock();
            if let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == target_tab_id)
                && tab.url == url
            {
                tab.status_code = Some(status);
                tab.title = parsed.title;
                tab.blocks = parsed.blocks;
                tab.interactive = parsed.interactive;
                tab.raw_html = raw_html;
                tab.loading = false;
                tab.error = None;
                guard.revision = guard.revision.saturating_add(1);
            }
            Ok(())
        }
        Err(err) => {
            let msg = err.to_string();
            let mut guard = state.lock();
            if let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == target_tab_id)
                && tab.url == url
            {
                tab.loading = false;
                tab.error = Some(msg.clone());
                guard.push_log(actor, format!("error: {msg}"));
            }
            Err(err)
        }
    }
}

fn click_shared(
    state: &Arc<Mutex<BrowserSessionState>>,
    ref_id: Option<usize>,
    text_match: Option<&str>,
    actor: &str,
) -> Result<String> {
    let (target_tab_id, found) = {
        let guard = state.lock();
        let tab = guard.active_tab().ok_or_else(|| anyhow!("no active tab"))?;
        let elem = if let Some(rid) = ref_id {
            tab.interactive.iter().find(|e| e.ref_id == rid).cloned()
        } else if let Some(q) = text_match {
            let lower = q.to_lowercase();
            tab.interactive
                .iter()
                .find(|e| e.label.to_lowercase().contains(&lower))
                .cloned()
        } else {
            None
        };
        (tab.id, elem)
    };

    let elem = found.ok_or_else(|| anyhow!("interactive element not found"))?;
    if let Some(href) = &elem.href {
        let normalized = normalize_browser_url(href);
        load_into_tab(state, target_tab_id, &normalized, actor, true)?;
        Ok(format!("Clicked [{}] {} → {}", elem.ref_id, elem.label, href))
    } else {
        let mut guard = state.lock();
        guard.push_log(actor, format!("click [{}] {}", elem.ref_id, elem.label));
        Ok(format!("Clicked [{}] {}", elem.ref_id, elem.label))
    }
}

fn type_shared(
    state: &Arc<Mutex<BrowserSessionState>>,
    ref_id: usize,
    text: &str,
    actor: &str,
) -> Result<()> {
    let mut guard = state.lock();
    let tab = guard
        .active_tab_mut()
        .ok_or_else(|| anyhow!("no active tab"))?;
    let mut matched = false;
    for el in &mut tab.interactive {
        if el.ref_id == ref_id {
            el.value = text.to_string();
            matched = true;
        }
    }
    for blk in &mut tab.blocks {
        if let BrowserBlock::Input {
            ref_id: bid, value, ..
        } = blk
            && *bid == ref_id
        {
            *value = text.to_string();
            matched = true;
        }
    }
    if !matched {
        return Err(anyhow!("input ref [{ref_id}] not found"));
    }
    guard.push_log(actor, format!("type [{ref_id}] ← \"{text}\""));
    Ok(())
}

fn submit_input_shared(
    state: &Arc<Mutex<BrowserSessionState>>,
    ref_id: usize,
    text: &str,
    actor: &str,
) -> Result<String> {
    submit_input_shared_with(state, ref_id, text, actor, fetch_web_page)
}

fn submit_input_shared_with<F>(
    state: &Arc<Mutex<BrowserSessionState>>,
    ref_id: usize,
    text: &str,
    actor: &str,
    fetcher: F,
) -> Result<String>
where
    F: FnOnce(&str) -> Result<(u16, String, ParsedWebPage)>,
{
    let nav_target: Option<(Uuid, String)> = {
        let mut guard = state.lock();
        let tab = guard
            .active_tab_mut()
            .ok_or_else(|| anyhow!("no active tab"))?;
        let tab_id = tab.id;
        let current_url = tab.url.clone();
        let mut matched = false;
        let mut input_name: Option<String> = None;

        for el in &mut tab.interactive {
            if el.ref_id == ref_id {
                el.value = text.to_string();
                matched = true;
            }
        }
        for blk in &mut tab.blocks {
            if let BrowserBlock::Input {
                ref_id: bid,
                name,
                value,
                ..
            } = blk
                && *bid == ref_id
            {
                *value = text.to_string();
                input_name = Some(name.clone());
                matched = true;
            }
        }
        if !matched {
            return Err(anyhow!("input ref [{ref_id}] not found"));
        }

        if current_url.starts_with("http://") || current_url.starts_with("https://") {
            let param = input_name
                .and_then(|n| {
                    let trimmed = n.trim().to_string();
                    (!trimmed.is_empty()).then_some(trimmed)
                })
                .unwrap_or_else(|| "q".to_string());
            let query_url = build_get_query_url(&current_url, &param, text);
            Some((tab_id, query_url))
        } else {
            guard.push_log(actor, format!("submit [{ref_id}] ← \"{text}\""));
            None
        }
    };

    if let Some((tab_id, query_url)) = nav_target {
        load_into_tab_with(state, tab_id, &query_url, actor, true, fetcher)?;
        Ok(format!("Submitted [{ref_id}] → {query_url}"))
    } else {
        Ok(format!("Updated [{ref_id}] = {text}"))
    }
}

fn fallback_title_from_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed == "about:meridian" || trimmed.is_empty() {
        return "Start".to_string();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    if host.is_empty() {
        trimmed.to_string()
    } else {
        host.to_string()
    }
}

fn begin_webview_navigation_shared(
    state: &Arc<Mutex<BrowserSessionState>>,
    target_tab_id: Uuid,
    url: &str,
    actor: &str,
) {
    let mut guard = state.lock();
    let Some(tab) = guard.tabs.iter_mut().find(|t| t.id == target_tab_id) else {
        return;
    };
    if url == "about:meridian" {
        let blank = BrowserTab::new_blank();
        tab.url = blank.url;
        tab.title = blank.title;
        tab.status_code = Some(200);
        tab.loading = false;
        tab.history = blank.history;
        tab.history_index = blank.history_index;
        tab.blocks = blank.blocks;
        tab.interactive = blank.interactive;
        tab.raw_html.clear();
        tab.error = None;
        tab.webview_can_go_back = None;
        tab.webview_can_go_forward = None;
        guard.push_log(actor, "navigate → about:meridian");
        return;
    }

    tab.url = url.to_string();
    tab.title = fallback_title_from_url(url);
    tab.status_code = None;
    tab.loading = true;
    tab.error = None;
    let keep = (tab.history_index + 1).min(tab.history.len());
    tab.history.truncate(keep);
    if tab.history.last().map(String::as_str) != Some(url) {
        tab.history.push(url.to_string());
    }
    tab.history_index = tab.history.len().saturating_sub(1);
    guard.push_log(actor, format!("navigate → {url}"));
}

fn handle_http_request(
    mut stream: TcpStream,
    state: &Arc<Mutex<BrowserSessionState>>,
    expected_token: &str,
    pending_commands: &Arc<Mutex<Vec<BrowserWebViewCommand>>>,
    webview_hosts: &Arc<AtomicUsize>,
) -> Result<()> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let (Some(method), Some(path)) = (parts.first().copied(), parts.get(1).copied()) else {
        return Ok(());
    };

    let mut content_length = 0usize;
    let mut auth_header = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_header = v.trim().to_string();
            }
        }
    }

    let expected_bearer = format!("Bearer {expected_token}");
    if auth_header != expected_bearer && auth_header != expected_token {
        write_http_json(&mut stream, 401, &json!({ "error": "unauthorized" }))?;
        return Ok(());
    }

    let mut body_bytes = vec![0u8; content_length.min(512 * 1024)];
    if !body_bytes.is_empty() {
        reader.read_exact(&mut body_bytes)?;
    }
    let body_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
    let (status, payload) = dispatch_browser_bridge_request(
        method,
        path,
        &body_json,
        state,
        pending_commands,
        webview_hosts,
    );
    write_http_json(&mut stream, status, &payload)
}

fn dispatch_browser_bridge_request(
    method: &str,
    path: &str,
    body_json: &Value,
    state: &Arc<Mutex<BrowserSessionState>>,
    pending_commands: &Arc<Mutex<Vec<BrowserWebViewCommand>>>,
    webview_hosts: &Arc<AtomicUsize>,
) -> (u16, Value) {
    let use_live_webview = webview_hosts.load(Ordering::Relaxed) > 0;

    match (method, path) {
        ("GET", "/state") => (200, state.lock().agent_state_json_with_host(use_live_webview)),
        ("GET", "/tabs") => {
            let guard = state.lock();
            let tabs: Vec<Value> = guard
                .tabs
                .iter()
                .enumerate()
                .map(|(index, t)| {
                    json!({
                        "id": t.id.to_string(),
                        "index": index,
                        "title": t.title,
                        "url": t.url,
                        "active": t.id == guard.active_tab_id,
                        "loading": t.loading,
                    })
                })
                .collect();
            (
                200,
                json!({
                    "webview_attached": use_live_webview,
                    "active_tab_id": guard.active_tab_id.to_string(),
                    "tabs": tabs,
                }),
            )
        }
        ("POST", "/eval") => {
            let Some(script) = body_json
                .get("script")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            else {
                return (400, json!({ "ok": false, "error": "missing 'script' field" }));
            };
            if !use_live_webview {
                (
                    503,
                    json!({
                        "ok": false,
                        "error": "Meridian Browser WebView is not attached yet — open a browser pane first",
                        "webview_attached": false,
                    }),
                )
            } else {
                let active_tab_id = state.lock().active_tab().map(|t| t.id);
                if let Some(tab_id) = active_tab_id {
                    let timeout_ms = body_json
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .unwrap_or(12_000)
                        .clamp(500, 30_000);
                    let (tx, rx) = mpsc::sync_channel(1);
                    pending_commands.lock().push(BrowserWebViewCommand::Eval {
                        tab_id,
                        script: script.to_string(),
                        respond: tx,
                    });
                    match rx.recv_timeout(Duration::from_millis(timeout_ms)) {
                        Ok(Ok(raw)) => {
                            let parsed = serde_json::from_str::<Value>(&raw)
                                .unwrap_or_else(|_| Value::String(raw));
                            let (url, title) = {
                                let guard = state.lock();
                                guard
                                    .active_tab()
                                    .map(|t| (t.url.clone(), t.title.clone()))
                                    .unwrap_or_default()
                            };
                            (200, json!({ "ok": true, "result": parsed, "url": url, "title": title }))
                        }
                        Ok(Err(err)) => (500, json!({ "ok": false, "error": err })),
                        Err(_) => (
                            504,
                            json!({
                                "ok": false,
                                "error": format!("Meridian Browser JS evaluation timed out after {timeout_ms}ms"),
                            }),
                        ),
                    }
                } else {
                    (404, json!({ "ok": false, "error": "no active browser tab" }))
                }
            }
        }
        ("POST", "/screenshot") => {
            if !use_live_webview {
                (
                    503,
                    json!({
                        "ok": false,
                        "error": "Meridian Browser WebView is not attached yet — open a browser pane first",
                        "webview_attached": false,
                    }),
                )
            } else {
                let active_tab_id = state.lock().active_tab().map(|t| t.id);
                if let Some(tab_id) = active_tab_id {
                    let target_path = if let Some(raw_path) = body_json
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let p = PathBuf::from(raw_path);
                        if !p.is_absolute() {
                            return (
                                400,
                                json!({ "ok": false, "error": "screenshot path must be absolute" }),
                            );
                        }
                        p
                    } else {
                        std::env::temp_dir()
                            .join(format!("meridian-screenshot-{}.png", Uuid::new_v4()))
                    };
                    let (tx, rx) = mpsc::sync_channel(1);
                    pending_commands
                        .lock()
                        .push(BrowserWebViewCommand::Screenshot {
                            tab_id,
                            path: target_path.clone(),
                            respond: tx,
                        });
                    match rx.recv_timeout(Duration::from_secs(15)) {
                        Ok(Ok((width, height))) => {
                            let (url, title) = {
                                let mut guard = state.lock();
                                guard.push_log("agent", format!("screenshot → {}", target_path.display()));
                                guard
                                    .active_tab()
                                    .map(|t| (t.url.clone(), t.title.clone()))
                                    .unwrap_or_default()
                            };
                            (
                                200,
                                json!({
                                    "ok": true,
                                    "path": target_path.display().to_string(),
                                    "width": width,
                                    "height": height,
                                    "url": url,
                                    "title": title,
                                }),
                            )
                        }
                        Ok(Err(err)) => (500, json!({ "ok": false, "error": err })),
                        Err(_) => (
                            504,
                            json!({ "ok": false, "error": "Meridian Browser screenshot timed out after 15s" }),
                        ),
                    }
                } else {
                    (404, json!({ "ok": false, "error": "no active browser tab" }))
                }
            }
        }
        ("POST", "/back") => {
            let active_tab_id = state.lock().active_tab().map(|t| t.id);
            if let Some(tab_id) = active_tab_id {
                state.lock().push_log("agent", "back");
                if use_live_webview {
                    pending_commands
                        .lock()
                        .push(BrowserWebViewCommand::GoBack { tab_id });
                }
                (200, state.lock().agent_state_json_with_host(use_live_webview))
            } else {
                (404, json!({ "error": "no active browser tab" }))
            }
        }
        ("POST", "/forward") => {
            let active_tab_id = state.lock().active_tab().map(|t| t.id);
            if let Some(tab_id) = active_tab_id {
                state.lock().push_log("agent", "forward");
                if use_live_webview {
                    pending_commands
                        .lock()
                        .push(BrowserWebViewCommand::GoForward { tab_id });
                }
                (200, state.lock().agent_state_json_with_host(use_live_webview))
            } else {
                (404, json!({ "error": "no active browser tab" }))
            }
        }
        ("POST", "/reload") => {
            let active_tab_id = state.lock().active_tab().map(|t| t.id);
            if let Some(tab_id) = active_tab_id {
                state.lock().push_log("agent", "reload");
                if use_live_webview {
                    pending_commands
                        .lock()
                        .push(BrowserWebViewCommand::Reload { tab_id });
                }
                (200, state.lock().agent_state_json_with_host(use_live_webview))
            } else {
                (404, json!({ "error": "no active browser tab" }))
            }
        }
        ("POST", "/select_tab") => {
            let target_id = resolve_tab_target(&state.lock(), body_json);
            if let Some(tid) = target_id {
                let mut guard = state.lock();
                guard.active_tab_id = tid;
                guard.push_log("agent", format!("select_tab {tid}"));
                (200, guard.agent_state_json_with_host(use_live_webview))
            } else {
                (404, json!({ "error": "matching browser tab not found" }))
            }
        }
        ("POST", "/close_tab") => {
            let target_id = resolve_tab_target(&state.lock(), body_json)
                .or_else(|| state.lock().active_tab().map(|t| t.id));
            if let Some(tid) = target_id {
                {
                    let mut guard = state.lock();
                    guard.tabs.retain(|t| t.id != tid);
                    if guard.tabs.is_empty() {
                        let fresh = BrowserTab::new_blank();
                        guard.active_tab_id = fresh.id;
                        guard.tabs.push(fresh);
                    } else if guard.active_tab_id == tid {
                        guard.active_tab_id = guard.tabs[0].id;
                    }
                    guard.push_log("agent", format!("close_tab {tid}"));
                }
                if use_live_webview {
                    pending_commands
                        .lock()
                        .push(BrowserWebViewCommand::CloseTab { tab_id: tid });
                }
                (200, state.lock().agent_state_json_with_host(use_live_webview))
            } else {
                (404, json!({ "error": "no browser tab to close" }))
            }
        }
        ("POST", "/navigate") => {
            if let Some(raw_url) = body_json.get("url").and_then(Value::as_str) {
                if use_live_webview {
                    let resolved = resolve_omnibox_input(raw_url);
                    let active_tab_id = state.lock().active_tab().map(|t| t.id);
                    if let Some(tab_id) = active_tab_id {
                        begin_webview_navigation_shared(state, tab_id, &resolved, "agent");
                        pending_commands.lock().push(BrowserWebViewCommand::Navigate {
                            tab_id,
                            url: resolved,
                        });
                        (200, state.lock().agent_state_json_with_host(use_live_webview))
                    } else {
                        (502, json!({ "error": "no active browser tab" }))
                    }
                } else {
                    match navigate_shared(state, raw_url, "agent") {
                        Ok(()) => (200, state.lock().agent_state_json_with_host(use_live_webview)),
                        Err(err) => (502, json!({ "error": err.to_string() })),
                    }
                }
            } else {
                (400, json!({ "error": "missing 'url' field" }))
            }
        }
        ("POST", "/click") => {
            let rid = body_json
                .get("ref")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let txt = body_json.get("text").and_then(Value::as_str);
            if use_live_webview {
                let target = {
                    let guard = state.lock();
                    guard.active_tab().and_then(|tab| {
                        let elem = if let Some(r) = rid {
                            tab.interactive.iter().find(|e| e.ref_id == r).cloned()
                        } else if let Some(q) = txt {
                            let lower = q.to_lowercase();
                            tab.interactive
                                .iter()
                                .find(|e| e.label.to_lowercase().contains(&lower))
                                .cloned()
                        } else {
                            None
                        };
                        elem.map(|e| (tab.id, e))
                    })
                };
                if let Some((tab_id, elem)) = target {
                    let msg = if let Some(href) = &elem.href {
                        format!("Clicked [{}] {} → {}", elem.ref_id, elem.label, href)
                    } else {
                        format!("Clicked [{}] {}", elem.ref_id, elem.label)
                    };
                    state.lock().push_log("agent", &msg);
                    pending_commands.lock().push(BrowserWebViewCommand::ClickRef {
                        tab_id,
                        ref_id: elem.ref_id,
                        label: elem.label,
                        href: elem.href,
                    });
                    (
                        200,
                        json!({ "ok": true, "message": msg, "state": state.lock().agent_state_json_with_host(use_live_webview) }),
                    )
                } else {
                    (404, json!({ "error": "interactive element not found" }))
                }
            } else {
                match click_shared(state, rid, txt, "agent") {
                    Ok(msg) => (
                        200,
                        json!({ "ok": true, "message": msg, "state": state.lock().agent_state_json_with_host(use_live_webview) }),
                    ),
                    Err(err) => (404, json!({ "error": err.to_string() })),
                }
            }
        }
        ("POST", "/type") => {
            let rid = body_json
                .get("ref")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let txt = body_json.get("text").and_then(Value::as_str).unwrap_or("");
            if let Some(r) = rid {
                match type_shared(state, r, txt, "agent") {
                    Ok(()) => {
                        if use_live_webview
                            && let Some(tab_id) = state.lock().active_tab().map(|t| t.id)
                        {
                            pending_commands.lock().push(BrowserWebViewCommand::TypeRef {
                                tab_id,
                                ref_id: r,
                                text: txt.to_string(),
                            });
                        }
                        (200, state.lock().agent_state_json_with_host(use_live_webview))
                    }
                    Err(err) => (404, json!({ "error": err.to_string() })),
                }
            } else {
                (400, json!({ "error": "missing 'ref' field" }))
            }
        }
        ("POST", "/submit") => {
            let rid = body_json
                .get("ref")
                .and_then(Value::as_u64)
                .map(|v| v as usize);
            let txt = body_json.get("text").and_then(Value::as_str).unwrap_or("");
            if let Some(r) = rid {
                if use_live_webview {
                    let submit_info = {
                        let mut guard = state.lock();
                        if let Some(tab) = guard.active_tab_mut() {
                            let tab_id = tab.id;
                            let current_url = tab.url.clone();
                            let mut matched = false;
                            let mut input_name: Option<String> = None;
                            for el in &mut tab.interactive {
                                if el.ref_id == r {
                                    el.value = txt.to_string();
                                    matched = true;
                                }
                            }
                            for blk in &mut tab.blocks {
                                if let BrowserBlock::Input {
                                    ref_id: bid,
                                    name,
                                    value,
                                    ..
                                } = blk
                                    && *bid == r
                                {
                                    *value = txt.to_string();
                                    input_name = Some(name.clone());
                                    matched = true;
                                }
                            }
                            if matched {
                                let fallback_url = if current_url.starts_with("http://")
                                    || current_url.starts_with("https://")
                                {
                                    let param = input_name
                                        .and_then(|n| {
                                            let t = n.trim().to_string();
                                            (!t.is_empty()).then_some(t)
                                        })
                                        .unwrap_or_else(|| "q".to_string());
                                    Some(build_get_query_url(&current_url, &param, txt))
                                } else {
                                    None
                                };
                                guard.push_log("agent", format!("submit [{r}] ← \"{txt}\""));
                                Ok((tab_id, fallback_url))
                            } else {
                                Err(anyhow!("input ref [{r}] not found"))
                            }
                        } else {
                            Err(anyhow!("no active tab"))
                        }
                    };
                    match submit_info {
                        Ok((tab_id, fallback_url)) => {
                            pending_commands.lock().push(BrowserWebViewCommand::SubmitRef {
                                tab_id,
                                ref_id: r,
                                text: txt.to_string(),
                                fallback_url,
                            });
                            let msg = format!("Submitted [{r}] ← \"{txt}\"");
                            (
                                200,
                                json!({ "ok": true, "message": msg, "state": state.lock().agent_state_json_with_host(use_live_webview) }),
                            )
                        }
                        Err(err) => (404, json!({ "error": err.to_string() })),
                    }
                } else {
                    match submit_input_shared(state, r, txt, "agent") {
                        Ok(msg) => (
                            200,
                            json!({ "ok": true, "message": msg, "state": state.lock().agent_state_json_with_host(use_live_webview) }),
                        ),
                        Err(err) => (404, json!({ "error": err.to_string() })),
                    }
                }
            } else {
                (400, json!({ "error": "missing 'ref' field" }))
            }
        }
        ("POST", "/new_tab") => {
            let url = body_json.get("url").and_then(Value::as_str);
            let tab = BrowserTab::new_blank();
            let id = tab.id;
            {
                let mut guard = state.lock();
                guard.tabs.push(tab);
                guard.active_tab_id = id;
                guard.push_log("agent", "new_tab");
            }
            if let Some(u) = url
                && !u.trim().is_empty()
            {
                if use_live_webview {
                    let resolved = resolve_omnibox_input(u);
                    begin_webview_navigation_shared(state, id, &resolved, "agent");
                    pending_commands.lock().push(BrowserWebViewCommand::Navigate {
                        tab_id: id,
                        url: resolved,
                    });
                } else {
                    let normalized = normalize_browser_url(u);
                    let _ = load_into_tab(state, id, &normalized, "agent", true);
                }
            }
            (200, state.lock().agent_state_json_with_host(use_live_webview))
        }
        _ => (404, json!({ "error": "unknown endpoint" })),
    }
}

fn resolve_tab_target(state: &BrowserSessionState, body: &Value) -> Option<Uuid> {
    if let Some(raw_id) = body.get("tab_id").or_else(|| body.get("id")).and_then(Value::as_str) {
        let trimmed = raw_id.trim();
        if let Some(tab) = state.tabs.iter().find(|t| t.id.to_string() == trimmed) {
            return Some(tab.id);
        }
        if let Some(num) = trimmed.strip_prefix('p').and_then(|s| s.parse::<usize>().ok())
            && num > 0
            && let Some(tab) = state.tabs.get(num - 1)
        {
            return Some(tab.id);
        }
    }
    if let Some(idx) = body.get("index").and_then(Value::as_u64) {
        return state.tabs.get(idx as usize).map(|t| t.id);
    }
    None
}

fn write_http_json(stream: &mut TcpStream, status: u16, body: &Value) -> Result<()> {
    let encoded = serde_json::to_string(body)?;
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{encoded}",
        encoded.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}

// ============================================================================
// Browser Bookmarks Persistence & Query Engine
// ============================================================================

fn default_bookmark_pinned() -> bool {
    true
}

/// Persisted browser bookmark entry with optional folder and bookmarks-bar pin flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserBookmark {
    pub id: Uuid,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default = "default_bookmark_pinned")]
    pub pinned_to_bar: bool,
    #[serde(default)]
    pub created_ms: u64,
}

/// Default on-disk path for browser bookmarks: `<config_dir>/term-emu/bookmarks.json`.
pub fn default_bookmarks_path() -> Option<PathBuf> {
    dirs::config_dir()
        .or_else(dirs::data_dir)
        .map(|base| base.join("term-emu").join("bookmarks.json"))
}

/// Loads browser bookmarks from `path`, returning an empty list if missing or unreadable.
pub fn load_browser_bookmarks(path: &Path) -> Vec<BrowserBookmark> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<BrowserBookmark>>(&raw).unwrap_or_default()
}

/// Atomically persists browser bookmarks to `path` via temp file + rename.
pub fn save_browser_bookmarks(path: &Path, bookmarks: &[BrowserBookmark]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create bookmarks dir {}", parent.display()))?;
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("bookmarks.json");
    let tmp_name = format!(".{file_name}.{}.tmp", Uuid::new_v4());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    let json =
        serde_json::to_string_pretty(bookmarks).context("failed to serialize browser bookmarks")?;
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write temp bookmarks {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to rename bookmarks into {}", path.display()));
    }
    Ok(())
}

/// Normalizes a bookmark URL for canonical comparison and storage:
/// - Trims surrounding whitespace
/// - Lowercases scheme and host (preserving path/query/fragment case)
/// - Normalizes trailing slashes on the path (stripping trailing `/` on both root and non-root paths)
pub fn normalize_bookmark_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_about_scheme(trimmed) {
        return trimmed.to_ascii_lowercase();
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else if let Some((scheme, rest)) = trimmed.split_once(':') {
        let is_non_http_scheme = !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && !rest.is_empty()
            && !rest
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .chars()
                .all(|c| c.is_ascii_digit());
        if is_non_http_scheme {
            return format!("{}:{rest}", scheme.to_ascii_lowercase());
        }
        normalize_browser_url(trimmed)
    } else {
        normalize_browser_url(trimmed)
    };

    let Some((scheme, rest)) = candidate.split_once("://") else {
        return candidate;
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);

    let authority_norm = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => format!("{userinfo}@{}", hostport.to_ascii_lowercase()),
        None => authority.to_ascii_lowercase(),
    };

    let query_frag_start = tail.find(['?', '#']).unwrap_or(tail.len());
    let (path, query_frag) = tail.split_at(query_frag_start);
    let path_norm = if scheme_lower == "file" {
        if path.len() > 1 {
            path.trim_end_matches('/')
        } else {
            path
        }
    } else {
        path.trim_end_matches('/')
    };

    format!("{scheme_lower}://{authority_norm}{path_norm}{query_frag}")
}

/// Finds the first bookmark whose normalized URL matches `url`.
pub fn find_bookmark_by_url<'a>(
    bookmarks: &'a [BrowserBookmark],
    url: &str,
) -> Option<&'a BrowserBookmark> {
    let needle = normalize_bookmark_url(url);
    if needle.is_empty() {
        return None;
    }
    bookmarks
        .iter()
        .find(|bookmark| normalize_bookmark_url(&bookmark.url) == needle)
}

/// Returns distinct, non-empty, sorted bookmark folder names.
pub fn extract_bookmark_folders(bookmarks: &[BrowserBookmark]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut folders = Vec::new();
    for bookmark in bookmarks {
        let trimmed = bookmark.folder.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            folders.push(trimmed.to_string());
        }
    }
    folders.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    folders
}

/// Filters bookmarks by case-insensitive multi-token `query`, optional `folder`, and `pinned_only`.
pub fn filter_bookmarks<'a>(
    bookmarks: &'a [BrowserBookmark],
    query: &str,
    folder: Option<&str>,
    pinned_only: bool,
) -> Vec<&'a BrowserBookmark> {
    let active_folder = folder.map(str::trim).filter(|f| !f.is_empty());
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    bookmarks
        .iter()
        .filter(|bookmark| {
            if pinned_only && !bookmark.pinned_to_bar {
                return false;
            }
            if let Some(target_folder) = active_folder
                && !bookmark.folder.trim().eq_ignore_ascii_case(target_folder)
            {
                return false;
            }
            if tokens.is_empty() {
                return true;
            }
            let title_lower = bookmark.title.to_ascii_lowercase();
            let url_lower = bookmark.url.to_ascii_lowercase();
            let folder_lower = bookmark.folder.to_ascii_lowercase();
            tokens.iter().all(|tok| {
                title_lower.contains(tok)
                    || url_lower.contains(tok)
                    || folder_lower.contains(tok)
            })
        })
        .collect()
}

/// Extracts the lowercase host from a URL without port, stripping a leading `www.`.
pub fn host_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    let authority = if let Some((_, rest)) = trimmed.split_once("://") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        &rest[..end]
    } else if trimmed.starts_with('[') {
        let end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
        &trimmed[..end]
    } else {
        let end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
        let candidate = &trimmed[..end];
        if let Some((_, after_colon)) = candidate.split_once(':')
            && (after_colon.is_empty() || !after_colon.chars().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        candidate
    };

    if authority.is_empty() {
        return None;
    }

    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host_port.is_empty() {
        return None;
    }

    let raw_host = if let Some(rest) = host_port.strip_prefix('[') {
        let close = rest.find(']')?;
        &host_port[..=close + 1]
    } else {
        host_port.split_once(':').map_or(host_port, |(h, _)| h)
    };

    let mut host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(stripped) = host.strip_prefix("www.")
        && !stripped.is_empty()
    {
        host = stripped.to_string();
    }

    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Extracts the registrable domain from a hostname (e.g. `admin.example.com` -> `example.com`,
/// `portal.bbc.co.uk` -> `bbc.co.uk`, `localhost` -> `localhost`, IPv4/IPv6 -> unchanged).
pub fn registrable_domain(host: &str) -> String {
    let cleaned = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if cleaned.is_empty() {
        return String::new();
    }
    if cleaned.parse::<Ipv4Addr>().is_ok() {
        return cleaned;
    }
    let unbracketed = cleaned.trim_start_matches('[').trim_end_matches(']');
    if unbracketed.parse::<Ipv6Addr>().is_ok() {
        return cleaned;
    }

    let labels: Vec<&str> = cleaned.split('.').filter(|s| !s.is_empty()).collect();
    if labels.len() <= 2 {
        return labels.join(".");
    }

    let n = labels.len();
    let last = labels[n - 1];
    let second_last = labels[n - 2];

    let is_two_part_public_suffix = (last.len() == 2
        && last.bytes().all(|b| b.is_ascii_alphabetic())
        && matches!(
            second_last,
            "co" | "com" | "org" | "net" | "gov" | "edu" | "ac" | "ne" | "or" | "go" | "mil"
        ))
        || (second_last == "me" && last == "uk");

    if is_two_part_public_suffix {
        labels[n - 3..].join(".")
    } else {
        labels[n - 2..].join(".")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_into_tab_does_not_corrupt_switched_or_closed_tab() {
        let state = Arc::new(Mutex::new(BrowserSessionState::default()));
        let tab_a = state.lock().active_tab_id;
        let tab_b = {
            let mut guard = state.lock();
            let mut b = BrowserTab::new_blank();
            b.title = "Tab B".to_string();
            b.url = "https://tab-b.example".to_string();
            let id = b.id;
            guard.tabs.push(b);
            id
        };

        // Switch active tab to B mid-fetch while loading into A.
        let state_ref = Arc::clone(&state);
        load_into_tab_with(
            &state,
            tab_a,
            "https://tab-a.example",
            "user",
            true,
            |url| {
                state_ref.lock().active_tab_id = tab_b;
                Ok((
                    200,
                    "<h1>Loaded A</h1>".to_string(),
                    parse_html_document(url, "<html><head><title>Loaded A</title></head><body><h1>Loaded A</h1></body></html>"),
                ))
            },
        )
        .expect("tab A load should succeed");

        let guard = state.lock();
        assert_eq!(guard.active_tab_id, tab_b);
        let a = guard.tabs.iter().find(|t| t.id == tab_a).expect("tab A present");
        let b = guard.tabs.iter().find(|t| t.id == tab_b).expect("tab B present");
        assert_eq!(a.title, "Loaded A");
        assert!(!a.loading);
        assert_eq!(b.title, "Tab B");
        assert_eq!(b.url, "https://tab-b.example");
        drop(guard);

        // Close tab A mid-fetch and ensure result is discarded cleanly without affecting tab B.
        let state_ref2 = Arc::clone(&state);
        load_into_tab_with(
            &state,
            tab_a,
            "https://tab-a-closing.example",
            "user",
            true,
            |url| {
                state_ref2.lock().tabs.retain(|t| t.id != tab_a);
                Ok((
                    200,
                    "<p>Ghost</p>".to_string(),
                    parse_html_document(url, "<p>Ghost</p>"),
                ))
            },
        )
        .expect("closed tab load should discard cleanly");

        let guard = state.lock();
        assert_eq!(guard.tabs.len(), 1);
        assert_eq!(guard.tabs[0].id, tab_b);
        assert_eq!(guard.tabs[0].title, "Tab B");
    }

    #[test]
    fn parse_html_supports_h4_h6_blockquotes_unicode_and_400_cap() {
        let mut long_html = String::from(
            "<html><head><title>İstanbul Docs</title></head><body>\
             <h4>Section Four</h4><h5>Section Five</h5><h6>Section Six</h6>\
             <blockquote>Quote about İstanbul &amp; Rust</blockquote>\
             <p>See <a href=\"/guide\">Guide</a> and <a href=\"/api\">API</a></p>\
             <li><a href=\"/only-link\">Only Link</a></li>",
        );
        for n in 0..220 {
            long_html.push_str(&format!("<p>Paragraph entry number {n}</p>"));
        }
        long_html.push_str("</body></html>");

        let parsed = parse_html_document("https://docs.example.com/start", &long_html);
        assert_eq!(parsed.title, "İstanbul Docs");
        assert!(parsed.blocks.len() > 200);
        assert!(parsed.blocks.len() <= MAX_PARSED_BLOCKS);
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Heading { level: 4, text } if text == "Section Four")));
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Heading { level: 5, text } if text == "Section Five")));
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Heading { level: 6, text } if text == "Section Six")));
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Blockquote { text } if text == "Quote about İstanbul & Rust")));
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::InlineLinks { links } if links.len() == 2)));
        // Single-link list item should emit one clean Link block instead of duplicate ListItem + Link.
        assert!(!parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::ListItem { text } if text == "Only Link")));
        assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Link { text, .. } if text == "Only Link")));
    }

    #[test]
    fn submit_input_ref_percent_encodes_and_uses_fallback_param() {
        assert_eq!(
            build_get_query_url("https://docs.rs/releases/search?q=old&sort=downloads#top", "q", "serde json+100%"),
            "https://docs.rs/releases/search?sort=downloads&q=serde%20json%2B100%25"
        );

        let state = Arc::new(Mutex::new(BrowserSessionState::default()));
        {
            let mut guard = state.lock();
            let tab = guard.active_tab_mut().expect("active tab");
            tab.url = "https://docs.rs/".to_string();
            let parsed = parse_html_document(
                "https://docs.rs/",
                r#"<input placeholder="Search crates" />"#,
            );
            tab.blocks = parsed.blocks;
            tab.interactive = parsed.interactive;
        }

        let mut seen_url = String::new();
        let msg = submit_input_shared_with(&state, 1, "gpui 0.2", "user", |url| {
            seen_url = url.to_string();
            Ok((200, "<p>Results</p>".to_string(), parse_html_document(url, "<title>Results</title><p>Results</p>")))
        })
        .expect("submit should succeed");

        assert_eq!(seen_url, "https://docs.rs/?q=gpui%200.2");
        assert!(msg.contains("https://docs.rs/?q=gpui%200.2"));
    }

    #[test]
    fn bridge_revision_tracks_mutations_without_full_clone() {
        let bridge = BrowserControlBridge::start().expect("bridge starts");
        let r1 = bridge.revision();
        let new_id = bridge.new_tab(None, "user");
        let r2 = bridge.revision();
        assert!(r2 > r1);
        bridge.select_tab(new_id);
        let r3 = bridge.revision();
        assert!(r3 > r2);
    }

    #[test]
    fn resolve_href_handles_root_urls_without_trailing_slash() {
        assert_eq!(
            resolve_href("https://docs.rs", "guide.html"),
            "https://docs.rs/guide.html"
        );
        assert_eq!(
            resolve_href("https://docs.rs/crate/gpui/latest", "index.html"),
            "https://docs.rs/crate/gpui/index.html"
        );
        assert_eq!(
            resolve_href("https://docs.rs/crate/gpui/", "index.html"),
            "https://docs.rs/crate/gpui/index.html"
        );
        assert_eq!(
            resolve_href("https://docs.rs", "/about"),
            "https://docs.rs/about"
        );
    }

    #[test]
    fn resolve_omnibox_input_distinguishes_urls_localhost_domains_and_search_queries() {
        assert_eq!(resolve_omnibox_input(""), "about:meridian");
        assert_eq!(resolve_omnibox_input("about:meridian"), "about:meridian");
        assert_eq!(resolve_omnibox_input("about:blank"), "about:meridian");

        // Explicit schemes pass through unchanged
        assert_eq!(
            resolve_omnibox_input("https://github.com/rust-lang/rust"),
            "https://github.com/rust-lang/rust"
        );
        assert_eq!(
            resolve_omnibox_input("http://example.internal:8080/health"),
            "http://example.internal:8080/health"
        );

        // Localhost / loopback -> http://
        assert_eq!(resolve_omnibox_input("localhost"), "http://localhost");
        assert_eq!(
            resolve_omnibox_input("localhost:3000"),
            "http://localhost:3000"
        );
        assert_eq!(
            resolve_omnibox_input("localhost:5173/dashboard"),
            "http://localhost:5173/dashboard"
        );
        assert_eq!(
            resolve_omnibox_input("127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            resolve_omnibox_input("0.0.0.0:9000"),
            "http://0.0.0.0:9000"
        );
        assert_eq!(resolve_omnibox_input("[::1]:3000"), "http://[::1]:3000");

        // Domain-like inputs -> https://
        assert_eq!(resolve_omnibox_input("docs.rs"), "https://docs.rs");
        assert_eq!(
            resolve_omnibox_input("github.com/rust-lang"),
            "https://github.com/rust-lang"
        );
        assert_eq!(resolve_omnibox_input("google.com"), "https://google.com");

        // Plain search queries (including spaces & UTF-8) -> Google search
        assert_eq!(
            resolve_omnibox_input("gpui rust docs"),
            "https://www.google.com/search?q=gpui%20rust%20docs"
        );
        assert_eq!(
            resolve_omnibox_input("rust traits"),
            "https://www.google.com/search?q=rust%20traits"
        );
        assert_eq!(
            resolve_omnibox_input("meridian"),
            "https://www.google.com/search?q=meridian"
        );
        assert_eq!(
            resolve_omnibox_input("café & rust+gpui"),
            "https://www.google.com/search?q=caf%C3%A9%20%26%20rust%2Bgpui"
        );
        assert_eq!(
            resolve_omnibox_input("localhost tutorial"),
            "https://www.google.com/search?q=localhost%20tutorial"
        );
        // Delimiter boundary checks for numeric/IPv6 loopback prefixes + case-insensitive schemes
        assert_eq!(
            resolve_omnibox_input("127.0.0.1 connection refused"),
            "https://www.google.com/search?q=127.0.0.1%20connection%20refused"
        );
        assert_eq!(
            resolve_omnibox_input("0.0.0.0 bind error"),
            "https://www.google.com/search?q=0.0.0.0%20bind%20error"
        );
        assert_eq!(
            resolve_omnibox_input("[::1] ipv6 loopback"),
            "https://www.google.com/search?q=%5B%3A%3A1%5D%20ipv6%20loopback"
        );
        assert_eq!(
            resolve_omnibox_input("127.0.0.1.example.com"),
            "https://127.0.0.1.example.com"
        );
        assert_eq!(
            resolve_omnibox_input("HTTPS://GitHub.com/Rust"),
            "https://GitHub.com/Rust"
        );
        assert_eq!(
            resolve_omnibox_input("HTTP://localhost:3000/Health"),
            "http://localhost:3000/Health"
        );
        assert_eq!(
            normalize_browser_url("HTTPS://Docs.rs/gpui"),
            "https://Docs.rs/gpui"
        );
    }

    #[test]
    fn sync_live_tab_metadata_and_dom_snapshot_track_changes_cleanly() {
        let bridge = BrowserControlBridge::start().expect("bridge starts");
        let tab_id = bridge.snapshot().active_tab_id;
        let rev0 = bridge.revision();

        let changed = bridge.sync_live_tab_metadata(
            tab_id,
            "https://docs.rs/gpui",
            "gpui - Rust",
            false,
            true,
            false,
        );
        assert!(changed);
        let rev1 = bridge.revision();
        assert!(rev1 > rev0);

        // Identical metadata poll should be a no-op (no revision bump).
        let changed_again = bridge.sync_live_tab_metadata(
            tab_id,
            "https://docs.rs/gpui",
            "gpui - Rust",
            false,
            true,
            false,
        );
        assert!(!changed_again);
        assert_eq!(bridge.revision(), rev1);

        let snap = bridge.snapshot();
        let tab = snap.active_tab().expect("active tab");
        assert_eq!(tab.url, "https://docs.rs/gpui");
        assert_eq!(tab.title, "gpui - Rust");
        assert!(tab.can_go_back());
        assert!(!tab.can_go_forward());

        let dom_ok = bridge.sync_live_dom_snapshot(
            tab_id,
            "https://docs.rs/gpui",
            "gpui - Rust",
            r#"<html><body><h1>GPUI</h1><a href="/gpui/latest">Latest</a></body></html>"#,
        );
        assert!(dom_ok);
        let snap2 = bridge.snapshot();
        let tab2 = snap2.active_tab().expect("active tab");
        assert_eq!(tab2.interactive.len(), 1);
        assert_eq!(tab2.interactive[0].label, "Latest");
        assert!(tab2.raw_html.contains("<h1>GPUI</h1>"));

        // Stale DOM snapshot for an old URL must be rejected without overwriting newer state.
        let rev_before_stale = bridge.revision();
        let stale_ok = bridge.sync_live_dom_snapshot(
            tab_id,
            "https://stale.example.com",
            "Stale Page",
            r#"<html><body><h1>Stale</h1></body></html>"#,
        );
        assert!(!stale_ok);
        assert_eq!(bridge.revision(), rev_before_stale);
        assert_eq!(
            bridge.snapshot().active_tab().expect("active tab").title,
            "gpui - Rust"
        );

        // Navigating to about:meridian resets history/history_index cleanly.
        bridge.begin_webview_navigation(tab_id, "about:meridian", "user");
        let reset_snap = bridge.snapshot();
        let reset_tab = reset_snap.active_tab().expect("active tab");
        assert_eq!(reset_tab.url, "about:meridian");
        assert_eq!(reset_tab.history, vec!["about:meridian".to_string()]);
        assert_eq!(reset_tab.history_index, 0);
        assert!(!reset_tab.can_go_back());
        assert!(!reset_tab.can_go_forward());

        // clear_tab_loading and set_tab_error update tab state cleanly.
        bridge.begin_webview_navigation(tab_id, "https://docs.rs/serde", "user");
        assert!(bridge.snapshot().active_tab().expect("active tab").loading);
        assert!(bridge.clear_tab_loading(tab_id));
        assert!(!bridge.clear_tab_loading(tab_id));
        assert!(!bridge.snapshot().active_tab().expect("active tab").loading);

        bridge.set_tab_error(tab_id, "Invalid URL");
        let err_snap = bridge.snapshot();
        let err_tab = err_snap.active_tab().expect("active tab");
        assert_eq!(err_tab.error.as_deref(), Some("Invalid URL"));
        assert!(!err_tab.loading);
    }

    #[test]
    fn bookmark_url_normalization_and_lookup() {
        assert_eq!(normalize_bookmark_url(""), "");
        assert_eq!(normalize_bookmark_url("   "), "");
        assert_eq!(normalize_bookmark_url("ABOUT:Meridian"), "about:meridian");
        assert_eq!(
            normalize_bookmark_url("  HTTPS://Example.COM/  "),
            "https://example.com"
        );
        assert_eq!(
            normalize_bookmark_url("https://example.com"),
            "https://example.com"
        );
        assert_eq!(
            normalize_bookmark_url("HTTPS://Docs.RS/gpui/latest/"),
            "https://docs.rs/gpui/latest"
        );
        assert_eq!(
            normalize_bookmark_url("HTTP://LOCALHOST:3000/Dashboard/?tab=Overview#Top"),
            "http://localhost:3000/Dashboard?tab=Overview#Top"
        );
        assert_eq!(
            normalize_bookmark_url("GitHub.COM/rust-lang/"),
            "https://github.com/rust-lang"
        );

        let bookmarks = vec![
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "GitHub".to_string(),
                url: "https://github.com/rust-lang/".to_string(),
                folder: "Code".to_string(),
                pinned_to_bar: true,
                created_ms: 100,
            },
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Docs".to_string(),
                url: "https://docs.rs".to_string(),
                folder: "Reference".to_string(),
                pinned_to_bar: false,
                created_ms: 200,
            },
        ];

        let found = find_bookmark_by_url(&bookmarks, "HTTPS://GITHUB.COM/rust-lang")
            .expect("should match normalized bookmark URL");
        assert_eq!(found.title, "GitHub");

        let found_root = find_bookmark_by_url(&bookmarks, "https://docs.rs/")
            .expect("should match root URL with trailing slash");
        assert_eq!(found_root.title, "Docs");

        assert!(find_bookmark_by_url(&bookmarks, "https://docs.rs/serde").is_none());
        assert!(find_bookmark_by_url(&bookmarks, "   ").is_none());
    }

    #[test]
    fn bookmark_folder_extraction_and_filtering() {
        let bookmarks = vec![
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Rust Docs".to_string(),
                url: "https://docs.rs/gpui".to_string(),
                folder: "Work".to_string(),
                pinned_to_bar: true,
                created_ms: 1,
            },
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Local App".to_string(),
                url: "http://localhost:3000".to_string(),
                folder: "  ".to_string(),
                pinned_to_bar: true,
                created_ms: 2,
            },
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Design System".to_string(),
                url: "https://m3.material.io".to_string(),
                folder: "Design".to_string(),
                pinned_to_bar: false,
                created_ms: 3,
            },
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "GitHub PRs".to_string(),
                url: "https://github.com/pulls".to_string(),
                folder: "Work".to_string(),
                pinned_to_bar: false,
                created_ms: 4,
            },
        ];

        assert_eq!(
            extract_bookmark_folders(&bookmarks),
            vec!["Design".to_string(), "Work".to_string()]
        );

        let pinned = filter_bookmarks(&bookmarks, "", None, true);
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].title, "Rust Docs");
        assert_eq!(pinned[1].title, "Local App");

        let work_only = filter_bookmarks(&bookmarks, "", Some("work"), false);
        assert_eq!(work_only.len(), 2);

        let work_pinned = filter_bookmarks(&bookmarks, "", Some("Work"), true);
        assert_eq!(work_pinned.len(), 1);
        assert_eq!(work_pinned[0].title, "Rust Docs");

        let query_multi = filter_bookmarks(&bookmarks, "gpui work", None, false);
        assert_eq!(query_multi.len(), 1);
        assert_eq!(query_multi[0].title, "Rust Docs");

        let query_none = filter_bookmarks(&bookmarks, "gpui design", None, false);
        assert!(query_none.is_empty());
    }

    #[test]
    fn bookmark_atomic_save_load_roundtrip_and_missing_graceful() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("bookmarks.json");

        // Missing file loads gracefully as empty Vec
        assert!(load_browser_bookmarks(&path).is_empty());

        let bookmarks = vec![
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "Meridian".to_string(),
                url: "https://docs.rs".to_string(),
                folder: "Dev".to_string(),
                pinned_to_bar: true,
                created_ms: 1_700_000_000_000,
            },
            BrowserBookmark {
                id: Uuid::new_v4(),
                title: "API Console".to_string(),
                url: "https://admin.example.com/console".to_string(),
                folder: String::new(),
                pinned_to_bar: false,
                created_ms: 1_700_000_001_000,
            },
        ];

        save_browser_bookmarks(&path, &bookmarks).expect("save bookmarks");
        let loaded = load_browser_bookmarks(&path);
        assert_eq!(loaded, bookmarks);

        // Verify serde default for pinned_to_bar = true when omitted
        let minimal_json = format!(
            r#"[{{"id":"{}","title":"Minimal","url":"https://example.com"}}]"#,
            Uuid::new_v4()
        );
        fs::write(&path, minimal_json).expect("write minimal json");
        let parsed = load_browser_bookmarks(&path);
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].pinned_to_bar);
        assert!(parsed[0].folder.is_empty());
        assert_eq!(parsed[0].created_ms, 0);

        // Corrupted JSON degrades gracefully to empty Vec
        fs::write(&path, "{not valid json").expect("write bad json");
        assert!(load_browser_bookmarks(&path).is_empty());
    }

    #[test]
    fn host_from_url_and_registrable_domain_cover_common_cases() {
        assert_eq!(
            host_from_url("https://WWW.GitHub.com:443/rust-lang/rust"),
            Some("github.com".to_string())
        );
        assert_eq!(
            host_from_url("https://admin.example.com/login?next=/"),
            Some("admin.example.com".to_string())
        );
        assert_eq!(
            host_from_url("https://portal.bbc.co.uk/news"),
            Some("portal.bbc.co.uk".to_string())
        );
        assert_eq!(
            host_from_url("http://localhost:3000/dashboard"),
            Some("localhost".to_string())
        );
        assert_eq!(
            host_from_url("http://127.0.0.1:8080/health"),
            Some("127.0.0.1".to_string())
        );
        assert_eq!(
            host_from_url("http://[::1]:5173/"),
            Some("[::1]".to_string())
        );
        assert_eq!(
            host_from_url("www.example.org/docs"),
            Some("example.org".to_string())
        );
        assert_eq!(host_from_url("about:meridian"), None);
        assert_eq!(host_from_url("file:///Users/test/index.html"), None);
        assert_eq!(host_from_url(""), None);

        assert_eq!(registrable_domain("admin.example.com"), "example.com");
        assert_eq!(registrable_domain("a.b.c.example.com"), "example.com");
        assert_eq!(registrable_domain("portal.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(registrable_domain("app.service.com.au"), "service.com.au");
        assert_eq!(registrable_domain("docs.rs"), "docs.rs");
        assert_eq!(registrable_domain("localhost"), "localhost");
        assert_eq!(registrable_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable_domain("192.168.1.5"), "192.168.1.5");
        assert_eq!(registrable_domain("[::1]"), "[::1]");
    }

    #[test]
    fn browser_control_bridge_supports_tabs_eval_and_screenshot_rpc() {
        let state = Arc::new(Mutex::new(BrowserSessionState::default()));
        let pending = Arc::new(Mutex::new(Vec::<BrowserWebViewCommand>::new()));
        let hosts = Arc::new(AtomicUsize::new(1));

        // Open second tab and switch between them.
        let (st_new, body_new) = dispatch_browser_bridge_request(
            "POST",
            "/new_tab",
            &json!({ "url": "http://127.0.0.1:8765" }),
            &state,
            &pending,
            &hosts,
        );
        assert_eq!(st_new, 200);
        assert_eq!(body_new["tab_count"], 2);
        assert_eq!(body_new["webview_attached"], true);
        pending.lock().clear();

        let (st_sel, body_sel) = dispatch_browser_bridge_request(
            "POST",
            "/select_tab",
            &json!({ "index": 0 }),
            &state,
            &pending,
            &hosts,
        );
        assert_eq!(st_sel, 200);
        assert_eq!(body_sel["tabs"][0]["active"], true);

        // Background responder answers Eval and Screenshot commands synchronously.
        let pending_bg = Arc::clone(&pending);
        let handle = thread::spawn(move || {
            let mut handled = 0;
            for _ in 0..80 {
                let cmds = {
                    let mut g = pending_bg.lock();
                    std::mem::take(&mut *g)
                };
                for cmd in cmds {
                    match cmd {
                        BrowserWebViewCommand::Eval { respond, .. } => {
                            let _ = respond.send(Ok(r#"{"count":42,"title":"Daylist"}"#.to_string()));
                            handled += 1;
                        }
                        BrowserWebViewCommand::Screenshot { path, respond, .. } => {
                            let _ = fs::write(&path, b"PNG");
                            let _ = respond.send(Ok((1280, 800)));
                            handled += 1;
                        }
                        _ => {}
                    }
                }
                if handled >= 2 {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });

        let (st_eval, eval_res) = dispatch_browser_bridge_request(
            "POST",
            "/eval",
            &json!({ "script": "JSON.stringify({count:42})" }),
            &state,
            &pending,
            &hosts,
        );
        assert_eq!(st_eval, 200);
        assert_eq!(eval_res["ok"], true);
        assert_eq!(eval_res["result"]["count"], 42);

        let shot_path = std::env::temp_dir().join(format!("meridian-test-{}.png", Uuid::new_v4()));
        let (st_shot, shot_res) = dispatch_browser_bridge_request(
            "POST",
            "/screenshot",
            &json!({ "path": shot_path.display().to_string() }),
            &state,
            &pending,
            &hosts,
        );
        assert_eq!(st_shot, 200);
        assert_eq!(shot_res["ok"], true);
        assert_eq!(shot_res["width"], 1280);
        assert_eq!(shot_res["height"], 800);
        let _ = fs::remove_file(&shot_path);

        // Back / Forward / Reload queue commands without deadlocking
        for ep in ["/back", "/forward", "/reload"] {
            let (st_nav, _) =
                dispatch_browser_bridge_request("POST", ep, &json!({}), &state, &pending, &hosts);
            assert_eq!(st_nav, 200);
        }

        // Close tab falls back cleanly when closing active tab
        let (st_close, close_res) = dispatch_browser_bridge_request(
            "POST",
            "/close_tab",
            &json!({ "index": 0 }),
            &state,
            &pending,
            &hosts,
        );
        assert_eq!(st_close, 200);
        assert_eq!(close_res["tab_count"], 1);

        let _ = handle.join();
    }
}
