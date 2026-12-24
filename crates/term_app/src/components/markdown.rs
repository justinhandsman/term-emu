use crate::components::button::IconButton;
use crate::components::icon::IconName;
use crate::theme::{bezel_theme, ensure_bezel_fonts, px, ui_font_mono, ui_font_sans};
use bezel::theme::{HighlightKind, Metrics, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel_markdown::fence::{fence_band, fence_panel};
use bezel_markdown::{Block, BlockKind, Caption, Doc, Editing, Mark, MarkSpan, Part, Typography};
use gpui::{
    AnyElement, App, BoxShadow, ClipboardItem, ElementId, FontWeight, Hsla, Image, ImageFormat,
    InteractiveElement, IntoElement, ObjectFit, ParentElement, RenderOnce, SharedString, Styled,
    StyledImage as _, StyledText, TextRun, Window, div, font, img, point,
};
use std::ops::Range;
use std::sync::Arc;
use term_core::{ChartKind, ChartSeriesPoint, VisualChartSpec};

pub const MIN_PROSE_FONT_SCALE: f32 = 0.85;
pub const MAX_PROSE_FONT_SCALE: f32 = 1.30;
pub const MIN_CODE_FONT_SCALE: f32 = 0.85;
pub const MAX_CODE_FONT_SCALE: f32 = 1.25;

/// Per-instance rendering options for [`MarkdownView`].
#[derive(Debug, Clone, PartialEq)]
pub struct MarkdownRenderOptions {
    pub prose_font_scale: f32,
    pub code_font_scale: f32,
    pub large_headings: bool,
    pub colorful_markdown: bool,
    pub render_mermaid: bool,
    pub render_svg_figures: bool,
    pub render_embedded_images: bool,
}

impl Default for MarkdownRenderOptions {
    fn default() -> Self {
        Self {
            prose_font_scale: 1.0,
            code_font_scale: 1.0,
            large_headings: true,
            colorful_markdown: true,
            render_mermaid: true,
            render_svg_figures: true,
            render_embedded_images: true,
        }
    }
}

impl MarkdownRenderOptions {
    pub fn clamped_prose_scale(&self) -> f32 {
        if self.prose_font_scale.is_finite() {
            self.prose_font_scale
                .clamp(MIN_PROSE_FONT_SCALE, MAX_PROSE_FONT_SCALE)
        } else {
            1.0
        }
    }

    pub fn clamped_code_scale(&self) -> f32 {
        if self.code_font_scale.is_finite() {
            self.code_font_scale
                .clamp(MIN_CODE_FONT_SCALE, MAX_CODE_FONT_SCALE)
        } else {
            1.0
        }
    }

    pub fn clamped(mut self) -> Self {
        self.prose_font_scale = self.clamped_prose_scale();
        self.code_font_scale = self.clamped_code_scale();
        self
    }
}

/// Standalone copyable monospace code block built on Bezel's fence panel and tree-sitter
/// `bezel-syntax` highlighting. Reusable across Agent tool outputs, docs previews, and views.
#[derive(IntoElement)]
pub struct CodeBlock {
    id: ElementId,
    language: Option<SharedString>,
    code: SharedString,
    copyable: bool,
    font_scale: f32,
    monochrome: bool,
}

impl CodeBlock {
    pub fn new(id: impl Into<ElementId>, code: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            language: None,
            code: code.into(),
            copyable: true,
            font_scale: 1.0,
            monochrome: false,
        }
    }

    pub fn language(mut self, language: impl Into<SharedString>) -> Self {
        let lang = language.into();
        if !lang.trim().is_empty() {
            self.language = Some(lang);
        }
        self
    }

    pub fn copyable(mut self, copyable: bool) -> Self {
        self.copyable = copyable;
        self
    }

    pub fn font_scale(mut self, scale: f32) -> Self {
        self.font_scale = if scale.is_finite() {
            scale.clamp(MIN_CODE_FONT_SCALE, MAX_CODE_FONT_SCALE)
        } else {
            1.0
        };
        self
    }

    pub fn monochrome(mut self, monochrome: bool) -> Self {
        self.monochrome = monochrome;
        self
    }
}

impl RenderOnce for CodeBlock {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let lang_for_hl = self.language.as_deref();
        let lang_label = self
            .language
            .clone()
            .unwrap_or_else(|| SharedString::from(bezel_markdown::render::PLAIN_LANGUAGE));
        let copy_payload = self.code.to_string();

        let code_element: AnyElement = if let Some(spans) = lang_for_hl
            .and_then(|lang| bezel_syntax::highlight(&self.code, lang))
            .filter(|spans| !spans.is_empty())
        {
            let runs = build_highlighted_runs_styled(&self.code, &spans, &bt, self.monochrome);
            StyledText::new(self.code.clone())
                .with_runs(runs)
                .into_any_element()
        } else {
            div().child(self.code.clone()).into_any_element()
        };

        let mut container = fence_panel(&bt).w_full();

        if self.copyable {
            container = container.child(
                fence_band(&bt)
                    .justify_between()
                    .font_family(ui_font_sans(&bt))
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if self.language.is_some() {
                                bt.text_muted
                            } else {
                                bt.text_faint
                            })
                            .child(lang_label),
                    )
                    .child(
                        IconButton::new(self.id, IconName::Copy)
                            .button_size(px(20.0))
                            .icon_size(px(11.5))
                            .tooltip_with_shortcut("Copy Code", None)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_payload.clone(),
                                ));
                            }),
                    ),
            );
        }

        let code_scale = if self.font_scale.is_finite() {
            self.font_scale
                .clamp(MIN_CODE_FONT_SCALE, MAX_CODE_FONT_SCALE)
        } else {
            1.0
        };
        let mut body = div()
            .px(px(12.0))
            .py(px(10.0))
            .font_family(ui_font_mono(&bt))
            .text_color(bt.text);
        body = if (code_scale - 1.0).abs() < f32::EPSILON {
            body.text_style(TextStyle::Callout).line_height(px(17.5))
        } else {
            body.text_size(px(TextStyle::Callout.size() * code_scale))
                .line_height(px(17.5 * code_scale))
        };
        container.child(body.child(code_element))
    }
}

fn build_highlighted_runs(
    code: &str,
    spans: &[(Range<usize>, HighlightKind)],
    bt: &BezelTheme,
) -> Vec<TextRun> {
    build_highlighted_runs_styled(code, spans, bt, false)
}

fn build_highlighted_runs_styled(
    code: &str,
    spans: &[(Range<usize>, HighlightKind)],
    bt: &BezelTheme,
    monochrome: bool,
) -> Vec<TextRun> {
    let mono = font(ui_font_mono(bt));
    let make_run = |len: usize, color: Hsla| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let total = code.len();
    let mut runs = Vec::new();
    let mut pos = 0usize;

    for (range, kind) in spans {
        let start = range.start.min(total);
        let end = range.end.min(total);
        if end <= pos || start >= end || !code.is_char_boundary(start) || !code.is_char_boundary(end)
        {
            continue;
        }
        let s = start.max(pos);
        if !code.is_char_boundary(s) || s >= end {
            continue;
        }
        if s > pos {
            runs.push(make_run(s - pos, bt.text));
        }
        let token_color = if monochrome {
            match kind {
                HighlightKind::Comment => bt.text_muted,
                HighlightKind::Punctuation | HighlightKind::Operator => bt.text_muted,
                _ => bt.text,
            }
        } else {
            bt.syntax.color(*kind)
        };
        runs.push(make_run(end - s, token_color));
        pos = end;
    }

    if pos < total {
        runs.push(make_run(total - pos, bt.text));
    }
    if runs.is_empty() {
        runs.push(make_run(0, bt.text));
    }
    runs
}

/// Rich Markdown renderer backed directly by [`bezel_markdown::render_with`] — providing native
/// Bezel typography, tree-sitter `bezel-syntax` code highlighting, pure-Rust `bezel-mermaid`
/// diagrams, inline SVG figures, `bezel-blocks` charts & Vega-Lite plots, and legacy JSON `chart`
/// card support, all configurable via [`MarkdownRenderOptions`].
#[derive(IntoElement)]
pub struct MarkdownView {
    id_seed: u64,
    content: SharedString,
    options: MarkdownRenderOptions,
}

impl MarkdownView {
    pub fn new(id_seed: u64, content: impl Into<SharedString>) -> Self {
        Self {
            id_seed,
            content: content.into(),
            options: MarkdownRenderOptions::default(),
        }
    }

    pub fn with_options(mut self, options: MarkdownRenderOptions) -> Self {
        self.options = options.clamped();
        self
    }
}

#[derive(Debug)]
enum MarkdownSegment {
    Markdown(String),
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    SvgFigure {
        svg: String,
    },
    LegacyChart {
        spec: VisualChartSpec,
        raw_json: String,
    },
}

fn parse_fence_opener(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed.get(count..).unwrap_or("");
    // CommonMark: backtick info strings cannot contain backticks.
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count, rest))
}

fn is_fence_closer(line: &str, fence_char: char, min_len: usize) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && trimmed.get(count..).is_some_and(|tail| tail.trim().is_empty())
}

fn looks_like_svg(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let has_open = lower.contains("<svg")
        && lower
            .find("<svg")
            .and_then(|idx| lower.get(idx + 4..))
            .and_then(|rest| rest.chars().next())
            .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '>' || ch == '/');
    has_open && lower.contains("</svg>")
}

fn line_starts_raw_svg(line: &str) -> bool {
    let trimmed = line.trim_start();
    let Some(rest) = trimmed
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("<svg"))
        .and_then(|_| trimmed.get(4..))
    else {
        return false;
    };
    rest.chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_whitespace() || ch == '>' || ch == '/')
}

fn line_ends_raw_svg(line: &str) -> bool {
    line.to_ascii_lowercase().contains("</svg>")
}

pub(crate) fn normalize_svg_for_gpui(raw: &str) -> String {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    let lower = trimmed.to_ascii_lowercase();
    let svg_body = if let Some(svg_pos) = lower.find("<svg") {
        trimmed.get(svg_pos..).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let body_lower = svg_body.to_ascii_lowercase();
    if body_lower.contains("xmlns=") {
        return svg_body.to_string();
    }
    if let Some(svg_pos) = body_lower.find("<svg") {
        let after_tag = svg_pos + 4;
        if let Some(before) = svg_body.get(..after_tag)
            && let Some(after) = svg_body.get(after_tag..)
        {
            return format!("{before} xmlns=\"http://www.w3.org/2000/svg\"{after}");
        }
    }
    svg_body.to_string()
}

fn normalize_svg_markup(svg: &str) -> String {
    normalize_svg_for_gpui(svg)
}

/// Rewrites markdown image references `![alt](url)` outside inline backtick code spans into clean
/// text links `[alt](url)` (falling back to `[url](url)` when alt text is empty).
fn rewrite_embedded_images_to_links(line: &str) -> String {
    if !line.contains("![") {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        // Respect inline backtick code spans verbatim (`...`, ``...``, etc.).
        if bytes[i] == b'`' {
            let tick_start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - tick_start;
            let mut close_pos = None;
            let mut scan = i;
            while scan < len {
                if bytes[scan] == b'`' {
                    let run_start = scan;
                    while scan < len && bytes[scan] == b'`' {
                        scan += 1;
                    }
                    if scan - run_start == tick_len {
                        close_pos = Some(scan);
                        break;
                    }
                } else {
                    scan += 1;
                }
            }
            if let Some(end) = close_pos {
                if let Some(slice) = line.get(tick_start..end) {
                    out.push_str(slice);
                }
                i = end;
            } else {
                if let Some(slice) = line.get(tick_start..i) {
                    out.push_str(slice);
                }
            }
            continue;
        }

        // Preserve escaped `\![...](...)` verbatim.
        if bytes[i] == b'\\' && i + 2 < len && bytes[i + 1] == b'!' && bytes[i + 2] == b'[' {
            out.push_str("\\![");
            i += 3;
            continue;
        }

        // Parse `![alt](dest)`.
        if bytes[i] == b'!'
            && i + 1 < len
            && bytes[i + 1] == b'['
            && let Some((alt, dest_inner, next_idx)) = parse_inline_image(line, i)
        {
            let label = if alt.trim().is_empty() {
                extract_link_url_label(dest_inner)
            } else {
                alt
            };
            out.push('[');
            out.push_str(label);
            out.push_str("](");
            out.push_str(dest_inner);
            out.push(')');
            i = next_idx;
            continue;
        }

        if let Some(ch) = line.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn parse_inline_image(line: &str, start: usize) -> Option<(&str, &str, usize)> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    if start + 2 >= len || bytes[start] != b'!' || bytes[start + 1] != b'[' {
        return None;
    }

    // Find matching `]` for alt text, respecting escapes and nested brackets.
    let alt_start = start + 2;
    let mut scan = alt_start;
    let mut bracket_depth = 1usize;
    while scan < len && bracket_depth > 0 {
        match bytes[scan] {
            b'\\' if scan + 1 < len => scan += 2,
            b'[' => {
                bracket_depth += 1;
                scan += 1;
            }
            b']' => {
                bracket_depth -= 1;
                if bracket_depth == 0 {
                    break;
                }
                scan += 1;
            }
            _ => scan += 1,
        }
    }
    if bracket_depth != 0 || scan + 1 >= len || bytes[scan + 1] != b'(' {
        return None;
    }
    let alt_end = scan;
    let dest_start = scan + 2;

    // Find matching `)` balancing parentheses and respecting angle-bracket URLs and quotes.
    let mut d = dest_start;
    let mut paren_depth = 1usize;
    let mut in_angle = false;
    let mut quote: Option<u8> = None;
    while d < len && paren_depth > 0 {
        let b = bytes[d];
        if b == b'\\' && d + 1 < len {
            d += 2;
            continue;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            d += 1;
            continue;
        }
        if in_angle {
            if b == b'>' {
                in_angle = false;
            }
            d += 1;
            continue;
        }
        match b {
            b'<' if d == dest_start => {
                in_angle = true;
                d += 1;
            }
            b'"' | b'\'' => {
                quote = Some(b);
                d += 1;
            }
            b'(' => {
                paren_depth += 1;
                d += 1;
            }
            b')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    break;
                }
                d += 1;
            }
            _ => d += 1,
        }
    }
    if paren_depth != 0 {
        return None;
    }

    let alt = line.get(alt_start..alt_end)?;
    let dest_inner = line.get(dest_start..d)?;
    if dest_inner.trim().is_empty() {
        return None;
    }
    Some((alt, dest_inner, d + 1))
}

fn extract_link_url_label(dest_inner: &str) -> &str {
    let trimmed = dest_inner.trim();
    if let Some(rest) = trimmed.strip_prefix('<')
        && let Some(end) = rest.find('>')
        && let Some(url) = rest.get(..end)
        && !url.trim().is_empty()
    {
        return url.trim();
    }
    trimmed
        .split_whitespace()
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("image")
}

fn split_markdown_segments(source: &str) -> Vec<MarkdownSegment> {
    split_markdown_segments_with_options(source, &MarkdownRenderOptions::default())
}

fn split_markdown_segments_with_options(
    source: &str,
    options: &MarkdownRenderOptions,
) -> Vec<MarkdownSegment> {
    let mut segments = Vec::new();
    let mut md_buf = String::new();
    let mut fence_state: Option<(char, usize, String, String)> = None;
    let mut fence_buf = String::new();
    let mut raw_svg_buf: Option<String> = None;

    let flush_markdown = |md_buf: &mut String, segments: &mut Vec<MarkdownSegment>| {
        if !md_buf.trim().is_empty() {
            segments.push(MarkdownSegment::Markdown(std::mem::take(md_buf)));
        } else {
            md_buf.clear();
        }
    };

    for line in source.lines() {
        // 1. Inside an open raw <svg>...</svg> block outside fences.
        if let Some(ref mut svg_buf) = raw_svg_buf {
            if !svg_buf.is_empty() {
                svg_buf.push('\n');
            }
            svg_buf.push_str(line);
            if line_ends_raw_svg(line) {
                let completed = raw_svg_buf.take().unwrap_or_default();
                flush_markdown(&mut md_buf, &mut segments);
                if options.render_svg_figures {
                    segments.push(MarkdownSegment::SvgFigure { svg: completed });
                } else {
                    segments.push(MarkdownSegment::CodeBlock {
                        language: Some("svg".to_string()),
                        code: completed,
                    });
                }
            }
            continue;
        }

        // 2. Inside a fenced code block.
        if let Some((fence_char, fence_len, ref raw_lang, ref fence_open_line)) = fence_state {
            if is_fence_closer(line, fence_char, fence_len) {
                let lang_lower = raw_lang.to_ascii_lowercase();
                let raw_lang_owned = raw_lang.clone();
                let open_line_owned = fence_open_line.clone();
                fence_state = None;

                if lang_lower == "chart"
                    && let Some(spec) = term_core::parse_chart_spec(&fence_buf)
                {
                    flush_markdown(&mut md_buf, &mut segments);
                    segments.push(MarkdownSegment::LegacyChart {
                        spec,
                        raw_json: std::mem::take(&mut fence_buf),
                    });
                } else if lang_lower == "mermaid" && !options.render_mermaid {
                    flush_markdown(&mut md_buf, &mut segments);
                    segments.push(MarkdownSegment::CodeBlock {
                        language: Some("mermaid".to_string()),
                        code: std::mem::take(&mut fence_buf),
                    });
                } else if lang_lower == "svg" && looks_like_svg(&fence_buf) {
                    flush_markdown(&mut md_buf, &mut segments);
                    let svg_code = std::mem::take(&mut fence_buf);
                    if options.render_svg_figures {
                        segments.push(MarkdownSegment::SvgFigure { svg: svg_code });
                    } else {
                        segments.push(MarkdownSegment::CodeBlock {
                            language: Some("svg".to_string()),
                            code: svg_code,
                        });
                    }
                } else if !options.colorful_markdown
                    && !(lang_lower == "mermaid" && options.render_mermaid)
                    && lang_lower != "chart"
                    && lang_lower != "vega-lite"
                {
                    flush_markdown(&mut md_buf, &mut segments);
                    segments.push(MarkdownSegment::CodeBlock {
                        language: (!raw_lang_owned.is_empty()).then_some(raw_lang_owned),
                        code: std::mem::take(&mut fence_buf),
                    });
                } else {
                    if !md_buf.is_empty() {
                        md_buf.push('\n');
                    }
                    md_buf.push_str(&open_line_owned);
                    if !fence_buf.is_empty() {
                        md_buf.push('\n');
                        md_buf.push_str(&fence_buf);
                    }
                    md_buf.push('\n');
                    md_buf.push_str(line);
                    fence_buf.clear();
                }
            } else {
                if !fence_buf.is_empty() {
                    fence_buf.push('\n');
                }
                fence_buf.push_str(line);
            }
            continue;
        }

        // 3. Check for fence opener outside fences.
        if let Some((fence_char, fence_len, rest)) = parse_fence_opener(line) {
            let lang = rest.split_whitespace().next().unwrap_or("").to_string();
            fence_state = Some((fence_char, fence_len, lang, line.to_string()));
            fence_buf.clear();
            continue;
        }

        // 4. Check for standalone raw <svg ...> block outside fences.
        if line_starts_raw_svg(line) {
            if line_ends_raw_svg(line) {
                flush_markdown(&mut md_buf, &mut segments);
                let completed = line.trim().to_string();
                if options.render_svg_figures {
                    segments.push(MarkdownSegment::SvgFigure { svg: completed });
                } else {
                    segments.push(MarkdownSegment::CodeBlock {
                        language: Some("svg".to_string()),
                        code: completed,
                    });
                }
            } else {
                raw_svg_buf = Some(line.to_string());
            }
            continue;
        }

        // 5. Ordinary markdown prose line.
        if !md_buf.is_empty() {
            md_buf.push('\n');
        }
        if options.render_embedded_images {
            md_buf.push_str(line);
        } else {
            md_buf.push_str(&rewrite_embedded_images_to_links(line));
        }
    }

    // Flush any unclosed raw SVG or unclosed fence back to markdown so streaming never drops text.
    if let Some(partial_svg) = raw_svg_buf {
        if !md_buf.is_empty() {
            md_buf.push('\n');
        }
        md_buf.push_str(&partial_svg);
    }

    if let Some((_, _, _, fence_open_line)) = fence_state {
        if !md_buf.is_empty() {
            md_buf.push('\n');
        }
        md_buf.push_str(&fence_open_line);
        if !fence_buf.is_empty() {
            md_buf.push('\n');
            md_buf.push_str(&fence_buf);
        }
    }

    flush_markdown(&mut md_buf, &mut segments);
    segments
}

fn build_markdown_typography(base: Typography, options: &MarkdownRenderOptions) -> Typography {
    let prose_scale = options.clamped_prose_scale();
    let code_scale = options.clamped_code_scale();
    let body = base.body.scaled(base.body.scale * prose_scale);
    let (h1, h2, h3, h4) = if options.large_headings {
        (
            base.h1.scaled(base.h1.scale * prose_scale),
            base.h2.scaled(base.h2.scale * prose_scale),
            base.h3.scaled(base.h3.scale * prose_scale),
            base.h4.scaled(base.h4.scale * prose_scale),
        )
    } else {
        let compact = Metrics::new(TextStyle::Headline, base.body.leading, FontWeight::BOLD)
            .scaled(base.body.scale * prose_scale);
        (compact, compact, compact, compact)
    };
    Typography {
        body,
        h1,
        h2,
        h3,
        h4,
        code: base.code.scaled(base.code.scale * code_scale),
        card: base.card.scaled(base.card.scale * prose_scale),
        caption: base.caption.scaled(base.caption.scale * prose_scale),
    }
}

fn blend_hsla(base: Hsla, tint: Hsla, weight: f32) -> Hsla {
    let w = weight.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    let base_rgba: gpui::Rgba = base.into();
    let tint_rgba: gpui::Rgba = tint.into();
    gpui::Rgba {
        r: base_rgba.r * inv + tint_rgba.r * w,
        g: base_rgba.g * inv + tint_rgba.g * w,
        b: base_rgba.b * inv + tint_rgba.b * w,
        a: base_rgba.a * inv + tint_rgba.a * w,
    }
    .into()
}

fn heading_text_color(level: u8, colorful: bool, bt: &BezelTheme) -> Option<Hsla> {
    if !colorful {
        return match level {
            1..=3 => Some(bt.text),
            _ => Some(bt.text_muted),
        };
    }
    if bt.accent.s <= 0.01 {
        return None;
    }
    if bt.appearance.is_dark() {
        match level {
            1 => Some(blend_hsla(bt.text, bt.accent, 0.28)),
            2 | 3 => Some(bt.text),
            _ => None,
        }
    } else {
        match level {
            1 => Some(bt.accent),
            2 => Some(blend_hsla(bt.text, bt.accent, 0.72)),
            3 => Some(blend_hsla(bt.text, bt.accent, 0.45)),
            _ => None,
        }
    }
}

fn neutralize_doc_colors(doc: &mut Doc) {
    let mut prev_alert: Option<(bezel_markdown::QuoteKind, u8)> = None;
    for block in &mut doc.blocks {
        // Strip custom color marks from every text part.
        let parts = block.parts();
        for part in parts {
            if let Some(text) = block.text_at_mut(part) {
                text.marks.retain(|span| !matches!(span.mark, Mark::Custom(_)));
            }
        }

        // Neutralize semantic GFM alert colors while preserving the alert label in bold ink.
        if let Some(ref mut quoted) = block.quote {
            if let Some(alert) = quoted.alert.take() {
                let is_first = prev_alert != Some((alert, block.indent));
                prev_alert = Some((alert, block.indent));
                if is_first
                    && let Some(text) = block.text_at_mut(Part::Body)
                {
                    let prefix = if text.text.is_empty() {
                        alert.label().to_string()
                    } else {
                        format!("{}: ", alert.label())
                    };
                    let shift = prefix.len();
                    for span in &mut text.marks {
                        span.range.start += shift;
                        span.range.end += shift;
                    }
                    text.text.insert_str(0, &prefix);
                    text.marks.insert(
                        0,
                        MarkSpan {
                            range: 0..alert.label().len(),
                            mark: Mark::Bold,
                        },
                    );
                }
            } else {
                prev_alert = None;
            }
        } else {
            prev_alert = None;
        }
    }
}

fn partition_doc_for_headings(
    doc: Doc,
    colorful: bool,
    bt: &BezelTheme,
) -> Vec<(Doc, Option<Hsla>)> {
    let mut chunks: Vec<(Doc, Option<Hsla>)> = Vec::new();
    let mut current_blocks: Vec<Block> = Vec::new();

    for block in doc.blocks {
        if block.quote.is_none()
            && let BlockKind::Heading { level, .. } = block.kind
            && let Some(color) = heading_text_color(level, colorful, bt)
        {
            if !current_blocks.is_empty() {
                chunks.push((
                    Doc {
                        blocks: std::mem::take(&mut current_blocks),
                    },
                    None,
                ));
            }
            chunks.push((Doc { blocks: vec![block] }, Some(color)));
            continue;
        }
        current_blocks.push(block);
    }

    if !current_blocks.is_empty() {
        chunks.push((
            Doc {
                blocks: current_blocks,
            },
            None,
        ));
    }

    chunks
}

struct MarkdownDocRenderCtx<'a> {
    options: &'a MarkdownRenderOptions,
    typography: Typography,
    marks: &'a bezel_markdown::Marks,
    bt: &'a BezelTheme,
}

fn render_markdown_doc(
    seed: u64,
    source: &str,
    render_ctx: &MarkdownDocRenderCtx<'_>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mut doc = bezel_markdown::parse_with(source, render_ctx.marks);
    if !render_ctx.options.colorful_markdown {
        neutralize_doc_colors(&mut doc);
    }
    let chunks = partition_doc_for_headings(doc, render_ctx.options.colorful_markdown, render_ctx.bt);
    if let [(single_doc, text_color)] = chunks.as_slice() {
        return window.with_id(ElementId::from(("markdown-doc", seed)), |window| {
            bezel_markdown::render_with(
                single_doc,
                Editing {
                    caption: Caption::Hidden,
                    typography: Some(render_ctx.typography),
                    text_color: *text_color,
                    ..Editing::default()
                },
                window,
                cx,
            )
        });
    }

    let prose_scale = render_ctx.options.clamped_prose_scale();
    let rendered_chunks: Vec<AnyElement> = chunks
        .into_iter()
        .enumerate()
        .map(|(idx, (chunk_doc, text_color))| {
            let chunk_seed = seed.wrapping_mul(17).wrapping_add(idx as u64 + 1);
            window.with_id(ElementId::from(("markdown-chunk", chunk_seed)), |window| {
                bezel_markdown::render_with(
                    &chunk_doc,
                    Editing {
                        caption: Caption::Hidden,
                        typography: Some(render_ctx.typography),
                        text_color,
                        ..Editing::default()
                    },
                    window,
                    cx,
                )
            })
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(12.0 * prose_scale))
        .children(rendered_chunks)
        .into_any_element()
}

fn render_svg_figure(copy_id: u64, svg_source: &str, bt: &BezelTheme) -> AnyElement {
    let copy_payload = svg_source.to_string();
    let normalized = normalize_svg_markup(svg_source);
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, normalized.into_bytes()));
    let inner_well_bg = if bt.appearance.is_dark() {
        bt.ink(0.025)
    } else {
        bt.surface
    };

    let header = fence_band(bt)
        .justify_between()
        .font_family(ui_font_sans(bt))
        .child(
            div()
                .text_style(TextStyle::Caption)
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_muted)
                .child("SVG"),
        )
        .child(
            IconButton::new(("md-svg-copy", copy_id), IconName::Copy)
                .button_size(px(20.0))
                .icon_size(px(11.5))
                .tooltip_with_shortcut("Copy SVG", None)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                }),
        );

    fence_panel(bt)
        .w_full()
        .flex()
        .flex_col()
        .child(header)
        .child(
            div()
                .m(px(10.0))
                .p(px(12.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(inner_well_bg)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    img(image)
                        .max_w_full()
                        .max_h(px(360.0))
                        .object_fit(ObjectFit::Contain),
                ),
        )
        .into_any_element()
}

impl RenderOnce for MarkdownView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        ensure_bezel_fonts(cx);
        if cx.has_global::<BezelTheme>() {
            let bt_mut = cx.global_mut::<BezelTheme>();
            crate::theme::apply_editorial_code_wash(bt_mut);
        }
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let options = self.options.clamped();
        let prose_scale = options.clamped_prose_scale();
        let code_scale = options.clamped_code_scale();

        // If Bezel's Theme global was never installed (e.g. minimal headless test), avoid panicking
        // inside bezel_markdown::render (which expects Theme::of(cx)) and render crisp plain text.
        if cx.try_global::<BezelTheme>().is_none() {
            return div()
                .id(("markdown-view", self.id_seed))
                .w_full()
                .font_family(font_sans)
                .text_size(px(TextStyle::Body.size() * prose_scale))
                .line_height(px(TextStyle::Body.line_height() * prose_scale))
                .text_color(bt.text)
                .child(self.content)
                .into_any_element();
        }

        let segments = split_markdown_segments_with_options(&self.content, &options);
        let marks = bezel_markdown::AppExt::marks(cx);
        let typography =
            build_markdown_typography(bezel_markdown::AppExt::typography(cx), &options);
        let doc_ctx = MarkdownDocRenderCtx {
            options: &options,
            typography,
            marks: &marks,
            bt: &bt,
        };

        // Fast path: pure Bezel markdown document (prose, GFM tables, syntax-highlighted fences,
        // pure-Rust mermaid diagrams, Vega-Lite & key:value charts).
        if segments.len() == 1
            && let MarkdownSegment::Markdown(ref source) = segments[0]
        {
            let rendered = render_markdown_doc(self.id_seed, source, &doc_ctx, window, cx);
            return div()
                .id(("markdown-view", self.id_seed))
                .w_full()
                .font_family(font_sans)
                .child(rendered)
                .into_any_element();
        }

        let mut children: Vec<AnyElement> = Vec::with_capacity(segments.len());
        for (idx, segment) in segments.into_iter().enumerate() {
            let sub_seed = self.id_seed.wrapping_mul(31).wrapping_add(idx as u64 + 1);
            match segment {
                MarkdownSegment::Markdown(source) => {
                    let rendered = render_markdown_doc(sub_seed, &source, &doc_ctx, window, cx);
                    children.push(
                        div()
                            .id(("markdown-seg", sub_seed))
                            .w_full()
                            .child(rendered)
                            .into_any_element(),
                    );
                }
                MarkdownSegment::CodeBlock { language, code } => {
                    let mut block = CodeBlock::new(("md-code-copy", sub_seed), code)
                        .font_scale(code_scale)
                        .monochrome(!options.colorful_markdown);
                    if let Some(lang) = language {
                        block = block.language(lang);
                    }
                    children.push(block.into_any_element());
                }
                MarkdownSegment::SvgFigure { svg } => {
                    children.push(render_svg_figure(sub_seed, &svg, &bt));
                }
                MarkdownSegment::LegacyChart { spec, raw_json } => {
                    children.push(render_native_chart_card(
                        sub_seed,
                        &spec,
                        &raw_json,
                        &bt,
                        options.colorful_markdown,
                    ));
                }
            }
        }

        div()
            .id(("markdown-view", self.id_seed))
            .w_full()
            .font_family(font_sans)
            .flex()
            .flex_col()
            .gap(px(12.0 * prose_scale))
            .children(children)
            .into_any_element()
    }
}

fn chart_kind_label(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::Bar => "Bar",
        ChartKind::Line => "Line",
        ChartKind::Area => "Area",
        ChartKind::Stat => "Stat",
    }
}

fn compute_chart_max(points: &[ChartSeriesPoint]) -> f64 {
    let max_pos = points
        .iter()
        .map(|p| p.value)
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    if max_pos > 0.0 { max_pos } else { 1.0 }
}

fn compute_chart_peak(points: &[ChartSeriesPoint]) -> f64 {
    let peak = points
        .iter()
        .map(|p| p.value)
        .filter(|v| v.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    if peak.is_finite() { peak } else { 0.0 }
}

fn format_chart_value(value: f64, unit: Option<&str>) -> String {
    let num = if !value.is_finite() {
        "0".to_string()
    } else if value.abs() >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value.abs() >= 10_000.0 {
        format!("{:.1}k", value / 1_000.0)
    } else if (value - value.round()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else if value.abs() >= 100.0 {
        format!("{:.1}", value)
    } else {
        let s = format!("{:.2}", value);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };

    match unit.map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) if u.starts_with('%') => format!("{num}{u}"),
        Some(u) => format!("{num} {u}"),
        None => num,
    }
}

fn truncate_label(label: &str, max_chars: usize) -> String {
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = label.chars().take(keep).collect();
    out.push('…');
    out
}

fn render_native_chart_card(
    copy_id: u64,
    spec: &VisualChartSpec,
    raw_json: &str,
    bt: &BezelTheme,
    colorful: bool,
) -> AnyElement {
    let copy_payload = raw_json.to_string();
    let unit = spec.unit.as_deref().map(str::trim).filter(|u| !u.is_empty());
    let primary_series = if !colorful {
        bt.text_muted
    } else if bt.accent.s > 0.01 {
        bt.accent
    } else {
        bt.categorical(1)
    };
    let secondary_series = if !colorful {
        bt.text_faint
    } else {
        bt.categorical(4)
    };
    let inner_well_bg = if bt.appearance.is_dark() {
        bt.ink(0.025)
    } else {
        bt.surface
    };

    let mut header_left = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_style(TextStyle::Callout)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(bt.text)
                .truncate()
                .child(spec.title.clone()),
        );

    if let Some(subtitle) = spec
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        header_left = header_left.child(
            div()
                .text_style(TextStyle::Caption)
                .text_color(bt.text_muted)
                .truncate()
                .child(subtitle.to_string()),
        );
    }

    let header = fence_band(bt)
        .justify_between()
        .py(px(7.0))
        .gap(px(8.0))
        .child(header_left)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(5.0))
                        .bg(bt.ink(0.06))
                        .border_1()
                        .border_color(bt.border)
                        .text_style(TextStyle::Caption)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(chart_kind_label(spec.kind)),
                )
                .child(
                    IconButton::new(("md-chart-copy", copy_id), IconName::Copy)
                        .button_size(px(22.0))
                        .icon_size(px(11.5))
                        .tooltip_with_shortcut("Copy Chart JSON", None)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
                        }),
                ),
        );

    let mut card = fence_panel(bt)
        .w_full()
        .flex()
        .flex_col()
        .font_family(ui_font_sans(bt))
        .child(header);

    match spec.kind {
        ChartKind::Stat => {
            let tiles = spec.points.iter().map(|pt| {
                div()
                    .flex_1()
                    .min_w(px(112.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(BezelTheme::button_radius()))
                    .bg(inner_well_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_style(TextStyle::Title2)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .truncate()
                            .child(format_chart_value(pt.value, unit)),
                    )
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(pt.label.clone()),
                    )
            });

            card = card.child(
                div()
                    .w_full()
                    .p(px(10.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .children(tiles),
            );
        }
        ChartKind::Bar | ChartKind::Area => {
            let max_val = compute_chart_max(&spec.points);
            let is_area = matches!(spec.kind, ChartKind::Area);

            let plot_body: AnyElement = if spec.points.len() <= 12 {
                let columns = spec.points.iter().enumerate().map(|(idx, pt)| {
                    let ratio = (pt.value / max_val).clamp(0.04, 1.0) as f32;
                    let bar_h = ratio * 110.0;
                    let bar_fill = if is_area {
                        primary_series.opacity(0.22)
                    } else if idx.is_multiple_of(2) {
                        primary_series
                    } else {
                        secondary_series
                    };

                    let mut bar = div()
                        .w_full()
                        .max_w(px(32.0))
                        .h(px(bar_h))
                        .rounded_tl(px(4.0))
                        .rounded_tr(px(4.0))
                        .bg(bar_fill);

                    if is_area {
                        bar = bar.border_t_2().border_color(primary_series);
                    }

                    div()
                        .flex_1()
                        .min_w(px(28.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(format_chart_value(pt.value, None)),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(112.0))
                                .flex()
                                .items_end()
                                .justify_center()
                                .border_b_1()
                                .border_color(bt.border)
                                .child(bar),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .justify_center()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(truncate_label(&pt.label, 12)),
                        )
                });

                div()
                    .w_full()
                    .pt(px(4.0))
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(6.0))
                    .children(columns)
                    .into_any_element()
            } else {
                let rows = spec.points.iter().enumerate().map(|(idx, pt)| {
                    let ratio = (pt.value / max_val).clamp(0.04, 1.0) as f32;
                    let bar_fill = if !is_area && idx.is_multiple_of(2) {
                        primary_series
                    } else {
                        secondary_series
                    };

                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(truncate_label(&pt.label, 16)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(8.0))
                                .rounded(px(4.0))
                                .bg(bt.ink(0.08))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(ratio))
                                        .rounded(px(4.0))
                                        .bg(bar_fill),
                                ),
                        )
                        .child(
                            div()
                                .w(px(60.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .font_family(ui_font_mono(bt))
                                .text_style(TextStyle::Caption)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .child(format_chart_value(pt.value, unit)),
                        )
                });

                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(rows)
                    .into_any_element()
            };

            let peak_val = compute_chart_peak(&spec.points);
            let point_word = if spec.points.len() == 1 {
                "point"
            } else {
                "points"
            };
            let footer_text = format!(
                "Peak: {} · {} {}",
                format_chart_value(peak_val, unit),
                spec.points.len(),
                point_word
            );

            card = card
                .child(
                    div()
                        .mx(px(10.0))
                        .mt(px(10.0))
                        .p(px(10.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(inner_well_bg)
                        .border_1()
                        .border_color(bt.border_faint)
                        .child(plot_body),
                )
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(7.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(footer_text),
                );
        }
        ChartKind::Line => {
            let max_val = compute_chart_max(&spec.points);
            let show_value_labels = spec.points.len() <= 14;
            let dot_ring = primary_series.opacity(0.32);

            let columns = spec.points.iter().map(|pt| {
                let ratio = (pt.value / max_val).clamp(0.04, 1.0) as f32;
                let stem_h = (ratio * 96.0).max(4.0);

                let mut plot_slot = div()
                    .w_full()
                    .h(px(124.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_end()
                    .border_b_1()
                    .border_color(bt.border);

                if show_value_labels {
                    plot_slot = plot_slot.child(
                        div()
                            .pb(px(3.0))
                            .text_style(TextStyle::Caption)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(format_chart_value(pt.value, None)),
                    );
                }

                plot_slot = plot_slot
                    .child(
                        div()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded_full()
                            .bg(primary_series)
                            .border_2()
                            .border_color(bt.surface_card)
                            .shadow(vec![BoxShadow {
                                color: dot_ring,
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(4.0),
                                spread_radius: px(1.0),
                                inset: false,
                            }]),
                    )
                    .child(div().w(px(1.5)).h(px(stem_h)).bg(primary_series.opacity(0.38)));

                div()
                    .flex_1()
                    .min_w(px(20.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(plot_slot)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(truncate_label(&pt.label, 10)),
                    )
            });

            let peak_val = compute_chart_peak(&spec.points);
            let point_word = if spec.points.len() == 1 {
                "point"
            } else {
                "points"
            };
            let footer_text = format!(
                "Peak: {} · {} {}",
                format_chart_value(peak_val, unit),
                spec.points.len(),
                point_word
            );

            card = card
                .child(
                    div()
                        .mx(px(10.0))
                        .mt(px(10.0))
                        .p(px(10.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(inner_well_bg)
                        .border_1()
                        .border_color(bt.border_faint)
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .pt(px(4.0))
                                .flex()
                                .items_end()
                                .justify_between()
                                .gap(px(4.0))
                                .children(columns),
                        ),
                )
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(7.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(footer_text),
                );
        }
    }

    card.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_helpers_format_and_bound_safely() {
        assert_eq!(compute_chart_max(&[]), 1.0);
        assert_eq!(
            compute_chart_max(&[ChartSeriesPoint {
                label: "neg".to_string(),
                value: -5.0,
            }]),
            1.0
        );
        assert_eq!(
            compute_chart_max(&[
                ChartSeriesPoint {
                    label: "a".to_string(),
                    value: 12.0,
                },
                ChartSeriesPoint {
                    label: "b".to_string(),
                    value: 42.5,
                },
            ]),
            42.5
        );
        assert_eq!(format_chart_value(42.0, Some("%")), "42%");
        assert_eq!(format_chart_value(12.5, Some("ms")), "12.5 ms");
        assert_eq!(format_chart_value(25_400.0, None), "25.4k");
        assert_eq!(truncate_label("short", 10), "short");
        assert_eq!(truncate_label("abcdefghijkl", 6), "abcde…");
    }

    #[test]
    fn split_segments_keeps_mermaid_and_bezel_charts_in_markdown_and_extracts_json_charts() {
        let md_only = "# Heading\n\n```mermaid\ngraph TD\n  A --> B\n```\n\n```chart\nMon: 10\nTue: 20\n```";
        let segs = split_markdown_segments(md_only);
        assert_eq!(segs.len(), 1);
        assert!(matches!(segs[0], MarkdownSegment::Markdown(_)));

        let with_json = "Intro\n\n```chart\n{\"kind\":\"bar\",\"title\":\"Latency\",\"points\":[{\"label\":\"p50\",\"value\":12}]}\n```\n\nOutro";
        let segs = split_markdown_segments(with_json);
        assert_eq!(segs.len(), 3);
        assert!(matches!(segs[0], MarkdownSegment::Markdown(_)));
        assert!(matches!(segs[1], MarkdownSegment::LegacyChart { .. }));
        assert!(matches!(segs[2], MarkdownSegment::Markdown(_)));
    }

    #[test]
    fn build_highlighted_runs_covers_exact_utf8_byte_length() {
        let bt = BezelTheme::dark();
        let code = "let greeting = \"héllo\";";
        let spans = vec![
            (0..3, HighlightKind::Keyword),
            (15..23, HighlightKind::String),
            // Overlapping / invalid UTF-8 range should be safely skipped
            (16..18, HighlightKind::Comment),
        ];
        let runs = build_highlighted_runs(code, &spans, &bt);
        let covered: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(covered, code.len());
    }

    #[test]
    fn markdown_view_scopes_distinct_seeds_per_message_and_pane() {
        let pane_a: u64 = 101;
        let pane_b: u64 = 202;
        let item_1: u64 = 11;
        let item_2: u64 = 22;

        let mv_a1 = MarkdownView::new(pane_a.wrapping_mul(31) ^ item_1, "Hello");
        let mv_a2 = MarkdownView::new(pane_a.wrapping_mul(31) ^ item_2, "Hello");
        let mv_b1 = MarkdownView::new(pane_b.wrapping_mul(31) ^ item_1, "Hello");

        assert_ne!(mv_a1.id_seed, mv_a2.id_seed);
        assert_ne!(mv_a1.id_seed, mv_b1.id_seed);
        assert_ne!(mv_a2.id_seed, mv_b1.id_seed);
    }

    #[test]
    fn markdown_render_options_defaults_and_clamping() {
        let defaults = MarkdownRenderOptions::default();
        assert_eq!(defaults.prose_font_scale, 1.0);
        assert_eq!(defaults.code_font_scale, 1.0);
        assert!(defaults.large_headings);
        assert!(defaults.colorful_markdown);
        assert!(defaults.render_mermaid);
        assert!(defaults.render_svg_figures);
        assert!(defaults.render_embedded_images);

        let extreme_low = MarkdownRenderOptions {
            prose_font_scale: 0.25,
            code_font_scale: 0.10,
            ..MarkdownRenderOptions::default()
        }
        .clamped();
        assert_eq!(extreme_low.prose_font_scale, MIN_PROSE_FONT_SCALE);
        assert_eq!(extreme_low.code_font_scale, MIN_CODE_FONT_SCALE);

        let extreme_high = MarkdownRenderOptions {
            prose_font_scale: 4.5,
            code_font_scale: 3.0,
            ..MarkdownRenderOptions::default()
        }
        .clamped();
        assert_eq!(extreme_high.prose_font_scale, MAX_PROSE_FONT_SCALE);
        assert_eq!(extreme_high.code_font_scale, MAX_CODE_FONT_SCALE);

        let non_finite = MarkdownRenderOptions {
            prose_font_scale: f32::NAN,
            code_font_scale: f32::INFINITY,
            ..MarkdownRenderOptions::default()
        }
        .clamped();
        assert_eq!(non_finite.prose_font_scale, 1.0);
        assert_eq!(non_finite.code_font_scale, 1.0);

        let mv = MarkdownView::new(7, "hello").with_options(MarkdownRenderOptions {
            prose_font_scale: 2.0,
            code_font_scale: 0.5,
            large_headings: false,
            ..MarkdownRenderOptions::default()
        });
        assert_eq!(mv.options.prose_font_scale, MAX_PROSE_FONT_SCALE);
        assert_eq!(mv.options.code_font_scale, MIN_CODE_FONT_SCALE);
        assert!(!mv.options.large_headings);
    }

    #[test]
    fn typography_scales_prose_code_and_heading_hierarchy() {
        let base = Typography::default();

        let large = build_markdown_typography(
            base,
            &MarkdownRenderOptions {
                prose_font_scale: 1.2,
                code_font_scale: 0.9,
                large_headings: true,
                ..MarkdownRenderOptions::default()
            },
        );
        assert!(large.h1.size() > large.h2.size());
        assert!(large.h2.size() > large.h3.size());
        assert!(large.h3.size() > large.h4.size());
        assert!((large.body.size() / base.body.size() - 1.2).abs() < 1e-4);
        assert!((large.body.line_height() / base.body.line_height() - 1.2).abs() < 1e-4);
        assert!((large.code.size() / base.code.size() - 0.9).abs() < 1e-4);

        let compact = build_markdown_typography(
            base,
            &MarkdownRenderOptions {
                prose_font_scale: 1.0,
                code_font_scale: 1.15,
                large_headings: false,
                ..MarkdownRenderOptions::default()
            },
        );
        assert_eq!(compact.h1, compact.h2);
        assert_eq!(compact.h2, compact.h3);
        assert_eq!(compact.h3, compact.h4);
        assert_eq!(compact.h1.weight, FontWeight::BOLD);
        assert!(compact.h1.size() < large.h1.size());
        assert!((compact.code.size() / base.code.size() - 1.15).abs() < 1e-4);
    }

    #[test]
    fn mermaid_and_svg_options_toggle_between_rendered_blocks_and_code() {
        let doc = "Intro\n\n```mermaid\ngraph TD\n  A --> B\n```\n\n```svg\n<svg width=\"10\" height=\"10\"><circle cx=\"5\" cy=\"5\" r=\"4\"/></svg>\n```\n\n<svg viewBox=\"0 0 20 20\">\n  <rect width=\"20\" height=\"20\"/>\n</svg>\n";

        let rendered_segs =
            split_markdown_segments_with_options(doc, &MarkdownRenderOptions::default());
        // Mermaid stays in Markdown for bezel-mermaid, both SVGs become SvgFigure segments.
        assert!(rendered_segs.iter().any(|s| matches!(s, MarkdownSegment::Markdown(m) if m.contains("```mermaid"))));
        assert_eq!(
            rendered_segs
                .iter()
                .filter(|s| matches!(s, MarkdownSegment::SvgFigure { .. }))
                .count(),
            2
        );

        let code_only_opts = MarkdownRenderOptions {
            render_mermaid: false,
            render_svg_figures: false,
            ..MarkdownRenderOptions::default()
        };
        let code_segs = split_markdown_segments_with_options(doc, &code_only_opts);
        assert!(code_segs.iter().any(|s| matches!(
            s,
            MarkdownSegment::CodeBlock {
                language: Some(lang),
                code
            } if lang == "mermaid" && code.contains("A --> B")
        )));
        assert_eq!(
            code_segs
                .iter()
                .filter(|s| matches!(
                    s,
                    MarkdownSegment::CodeBlock {
                        language: Some(lang),
                        ..
                    } if lang == "svg"
                ))
                .count(),
            2
        );
        assert!(!code_segs.iter().any(|s| matches!(s, MarkdownSegment::SvgFigure { .. })));
    }

    #[test]
    fn embedded_image_option_rewrites_images_to_links_outside_code() {
        assert_eq!(
            rewrite_embedded_images_to_links("See ![Diagram](https://example.com/a.png)"),
            "See [Diagram](https://example.com/a.png)"
        );
        assert_eq!(
            rewrite_embedded_images_to_links("Empty alt ![](https://example.com/pic.png)"),
            "Empty alt [https://example.com/pic.png](https://example.com/pic.png)"
        );
        assert_eq!(
            rewrite_embedded_images_to_links("Parens ![Wiki](https://en.example.org/A_(B).png \"cap\")"),
            "Parens [Wiki](https://en.example.org/A_(B).png \"cap\")"
        );
        // Inline code spans and escaped images stay untouched.
        assert_eq!(
            rewrite_embedded_images_to_links("Keep `![inline](a.png)` and \\![escaped](b.png)"),
            "Keep `![inline](a.png)` and \\![escaped](b.png)"
        );

        let md = "Pic ![Logo](logo.png)\n\n```md\n![InsideFence](fence.png)\n```\n";
        let no_images = MarkdownRenderOptions {
            render_embedded_images: false,
            ..MarkdownRenderOptions::default()
        };
        let segs = split_markdown_segments_with_options(md, &no_images);
        let joined = segs
            .iter()
            .filter_map(|s| match s {
                MarkdownSegment::Markdown(m) => Some(m.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("Pic [Logo](logo.png)"));
        assert!(joined.contains("![InsideFence](fence.png)"));
    }

    #[test]
    fn colorful_markdown_false_neutralizes_alerts_headings_and_code_blocks() {
        let mut bt = BezelTheme::dark();
        bt.accent = gpui::hsla(0.6, 0.8, 0.65, 1.0);
        assert_eq!(
            heading_text_color(1, true, &bt),
            Some(blend_hsla(bt.text, bt.accent, 0.28))
        );
        assert_eq!(heading_text_color(2, true, &bt), Some(bt.text));
        assert_eq!(heading_text_color(3, true, &bt), Some(bt.text));
        assert_eq!(heading_text_color(1, false, &bt), Some(bt.text));
        assert_eq!(heading_text_color(4, false, &bt), Some(bt.text_muted));

        let mut doc = bezel_markdown::parse("> [!WARNING]\n> Check disk space");
        neutralize_doc_colors(&mut doc);
        let quote_block = doc.blocks.first().expect("parsed warning block");
        assert_eq!(quote_block.quote.and_then(|q| q.alert), None);
        let body = quote_block.text_at(Part::Body).expect("warning text");
        assert!(body.text.starts_with("Warning: "));
        assert!(body.marks.iter().any(|m| m.mark == Mark::Bold));

        // Monochrome mode extracts ordinary code fences into monochrome CodeBlock segments.
        let src = "Hello\n\n```rust\nlet x = 1;\n```\n";
        let mono_opts = MarkdownRenderOptions {
            colorful_markdown: false,
            ..MarkdownRenderOptions::default()
        };
        let segs = split_markdown_segments_with_options(src, &mono_opts);
        assert!(segs.iter().any(|s| matches!(
            s,
            MarkdownSegment::CodeBlock {
                language: Some(lang),
                code
            } if lang == "rust" && code.contains("let x = 1;")
        )));
    }
}
