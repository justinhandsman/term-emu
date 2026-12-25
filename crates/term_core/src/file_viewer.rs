//! Pure GPUI-free Glim-inspired multi-format file inspector.
//!
//! Classifies 50+ file formats and extracts rich structured previews safely
//! without external crates:
//! - CSV / TSV / JSON arrays -> [`crate::data_grid::DataGridModel`]
//! - JSON documents -> collapsible flattened [`GlimJsonNode`] tree
//! - PNG / GIF / JPEG / WebP / BMP / SVG -> pure-Rust [`GlimImageMeta`] dimension & format parser
//! - PDF -> pure-Rust page-count/title scanner + optional `mdls` / `pdftotext` bounded preview
//! - SQLite -> read-only [`GlimSqlitePreview`] via `sqlite3`

use crate::data_grid::DataGridModel;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

/// Maximum bytes read for general text / code / markdown previews (256 KiB).
pub const MAX_GLIM_TEXT_BYTES: usize = 256 * 1024;

/// Maximum bytes read for CSV / TSV / JSON structured inspection (512 KiB).
pub const MAX_GLIM_STRUCTURED_BYTES: usize = 512 * 1024;

/// Maximum header bytes read for image metadata parsing (64 KiB).
pub const MAX_GLIM_IMAGE_HEADER_BYTES: usize = 64 * 1024;

/// Maximum bytes scanned for pure-Rust PDF metadata extraction (512 KiB).
pub const MAX_GLIM_PDF_SCAN_BYTES: usize = 512 * 1024;

/// Maximum stdout bytes captured from `pdftotext` (16 KiB).
pub const MAX_GLIM_PDF_TEXT_BYTES: usize = 16 * 1024;

/// Default maximum nodes emitted by [`flatten_json_tree`] during inspection.
pub const DEFAULT_MAX_JSON_NODES: usize = 1000;

const MAX_JSON_DEPTH: usize = 64;
const MAX_SUBPROCESS_STDERR_BYTES: usize = 16 * 1024;

// ============================================================================
// Format Classification
// ============================================================================

/// High-level format category used by the Glim multi-format file inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlimFileKind {
    Markdown,
    Csv,
    Tsv,
    Json,
    StructuredConfig,
    Image,
    Sqlite,
    Pdf,
    Code,
    Binary,
}

impl GlimFileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Csv => "CSV",
            Self::Tsv => "TSV",
            Self::Json => "JSON",
            Self::StructuredConfig => "Config",
            Self::Image => "Image",
            Self::Sqlite => "SQLite",
            Self::Pdf => "PDF",
            Self::Code => "Code",
            Self::Binary => "Binary",
        }
    }
}

/// Classifies `path` into a [`GlimFileKind`] based on extension and well-known filenames
/// across 50+ common developer, data, document, image, and binary formats.
pub fn classify_file_kind(path: &Path) -> GlimFileKind {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            ".env" | ".editorconfig" | ".npmrc" | ".yarnrc" | ".gitconfig"
        ) || lower.starts_with(".env.")
        {
            return GlimFileKind::StructuredConfig;
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    if let Some(ext_str) = ext.as_deref() {
        return match ext_str {
            // Markdown
            "md" | "markdown" | "mdx" | "mkd" | "mdown" | "rmd" => GlimFileKind::Markdown,
            // Delimited tabular data
            "csv" => GlimFileKind::Csv,
            "tsv" | "tab" => GlimFileKind::Tsv,
            // JSON
            "json" | "jsonc" | "jsonl" | "ndjson" | "geojson" | "webmanifest" | "ipynb" => {
                GlimFileKind::Json
            }
            // Structured config formats
            "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "properties" | "hcl"
            | "tf" | "tfvars" | "nix" | "plist" | "editorconfig" | "ron" | "kdl" => {
                GlimFileKind::StructuredConfig
            }
            // Images
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" | "tiff"
            | "tif" | "heic" | "heif" | "qoi" => GlimFileKind::Image,
            // SQLite databases
            "db" | "sqlite" | "sqlite3" | "db3" | "s3db" | "sl3" => GlimFileKind::Sqlite,
            // PDF documents
            "pdf" => GlimFileKind::Pdf,
            // Binary archives, media, fonts, compiled objects, office docs
            "bin" | "exe" | "dll" | "so" | "dylib" | "a" | "o" | "obj" | "wasm" | "class"
            | "jar" | "war" | "pyc" | "pyo" | "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz"
            | "zst" | "7z" | "rar" | "dmg" | "iso" | "pkg" | "deb" | "rpm" | "mp3" | "wav"
            | "flac" | "ogg" | "m4a" | "mp4" | "mov" | "mkv" | "avi" | "webm" | "ttf" | "otf"
            | "woff" | "woff2" | "eot" | "parquet" | "arrow" | "feather" | "duckdb" | "doc"
            | "docx" | "xls" | "xlsx" | "ppt" | "pptx" => GlimFileKind::Binary,
            // Source code, markup, scripts, shaders, plain text
            "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "pyi" | "go" | "c"
            | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "java" | "kt" | "kts"
            | "swift" | "rb" | "php" | "cs" | "fs" | "fsx" | "scala" | "zig" | "nim" | "lua"
            | "r" | "dart" | "ex" | "exs" | "erl" | "hrl" | "hs" | "ml" | "mli" | "clj"
            | "cljs" | "el" | "lisp" | "scm" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat"
            | "cmd" | "sql" | "html" | "htm" | "xml" | "xhtml" | "css" | "scss" | "sass"
            | "less" | "vue" | "svelte" | "astro" | "graphql" | "gql" | "proto" | "thrift"
            | "dockerfile" | "makefile" | "cmake" | "gradle" | "groovy" | "pl" | "pm" | "awk"
            | "sed" | "vim" | "tex" | "bib" | "rst" | "adoc" | "txt" | "log" | "diff" | "patch"
            | "wgsl" | "glsl" | "hlsl" | "metal" | "asm" | "s" | "sol" | "move" | "cairo"
            | "v" | "sv" | "vhd" | "vhdl" | "jl" | "m" | "mm" | "lock" => GlimFileKind::Code,
            _ => GlimFileKind::Code,
        };
    }

    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "makefile"
                | "dockerfile"
                | "containerfile"
                | "justfile"
                | "rakefile"
                | "gemfile"
                | "procfile"
                | "vagrantfile"
                | "brewfile"
                | "readme"
                | "license"
                | "changelog"
                | "authors"
                | "notice"
                | ".gitignore"
                | ".gitattributes"
                | ".gitmodules"
                | ".dockerignore"
                | ".bashrc"
                | ".zshrc"
                | ".profile"
        ) {
            return GlimFileKind::Code;
        }
    }

    GlimFileKind::Code
}

// ============================================================================
// Structured Inspection Types
// ============================================================================

/// A flattened JSON tree entry suitable for collapsible/indented inspection in a UI list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlimJsonNode {
    pub depth: usize,
    pub key: String,
    pub value_preview: String,
    pub value_kind: String,
    pub child_count: Option<usize>,
}

/// Pure-Rust extracted image metadata (dimensions and format).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlimImageMeta {
    pub format: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_size: u64,
}

/// PDF document metadata and optional bounded text preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlimPdfInfo {
    pub file_size: u64,
    pub page_count: Option<u32>,
    pub title: Option<String>,
    pub text_preview: Option<String>,
}

/// Read-only SQLite database schema summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlimSqlitePreview {
    pub file_size: u64,
    pub tables: Vec<(String, Option<u64>)>,
}

/// Complete multi-format inspection result returned by [`inspect_glim_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlimFileInspection {
    pub kind: GlimFileKind,
    pub file_size: u64,
    pub truncated: bool,
    pub text_preview: Option<String>,
    pub data_grid: Option<DataGridModel>,
    pub json_nodes: Option<Vec<GlimJsonNode>>,
    pub image_meta: Option<GlimImageMeta>,
    pub pdf_info: Option<GlimPdfInfo>,
    pub sqlite_preview: Option<GlimSqlitePreview>,
    pub error: Option<String>,
}

// ============================================================================
// JSON Tree Flattener
// ============================================================================

/// Parses `raw` JSON and flattens it into at most `max_nodes` indented [`GlimJsonNode`] rows.
pub fn flatten_json_tree(raw: &str, max_nodes: usize) -> Result<Vec<GlimJsonNode>, String> {
    let value: Value =
        serde_json::from_str(raw).map_err(|err| format!("Invalid JSON document: {err}"))?;
    if max_nodes == 0 {
        return Ok(Vec::new());
    }
    let mut nodes = Vec::new();
    flatten_json_value("$", &value, 0, max_nodes, &mut nodes);
    Ok(nodes)
}

fn flatten_json_value(
    key: &str,
    value: &Value,
    depth: usize,
    max_nodes: usize,
    out: &mut Vec<GlimJsonNode>,
) {
    if out.len() >= max_nodes {
        return;
    }

    match value {
        Value::Object(map) => {
            let count = map.len();
            let noun = if count == 1 { "key" } else { "keys" };
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: format!("{{{count} {noun}}}"),
                value_kind: "object".to_string(),
                child_count: Some(count),
            });
            if depth < MAX_JSON_DEPTH {
                for (child_key, child_val) in map {
                    if out.len() >= max_nodes {
                        break;
                    }
                    flatten_json_value(child_key, child_val, depth + 1, max_nodes, out);
                }
            }
        }
        Value::Array(arr) => {
            let count = arr.len();
            let noun = if count == 1 { "item" } else { "items" };
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: format!("[{count} {noun}]"),
                value_kind: "array".to_string(),
                child_count: Some(count),
            });
            if depth < MAX_JSON_DEPTH {
                for (idx, child_val) in arr.iter().enumerate() {
                    if out.len() >= max_nodes {
                        break;
                    }
                    let item_key = format!("[{idx}]");
                    flatten_json_value(&item_key, child_val, depth + 1, max_nodes, out);
                }
            }
        }
        Value::String(s) => {
            let preview = truncate_chars(s, 120);
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: format!("\"{preview}\""),
                value_kind: "string".to_string(),
                child_count: None,
            });
        }
        Value::Number(n) => {
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: n.to_string(),
                value_kind: "number".to_string(),
                child_count: None,
            });
        }
        Value::Bool(b) => {
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: b.to_string(),
                value_kind: "boolean".to_string(),
                child_count: None,
            });
        }
        Value::Null => {
            out.push(GlimJsonNode {
                depth,
                key: key.to_string(),
                value_preview: "null".to_string(),
                value_kind: "null".to_string(),
                child_count: None,
            });
        }
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

// ============================================================================
// Pure-Rust Image Header Parser
// ============================================================================

/// Extracts image format and pixel dimensions from header bytes without external crates.
///
/// Supports PNG (IHDR), GIF (GIF87a/GIF89a), JPEG (SOF0/SOF2/etc.), WebP (VP8/VP8L/VP8X),
/// BMP, and SVG (`viewBox` or `width`/`height`).
pub fn parse_image_meta_from_bytes(
    bytes: &[u8],
    file_size: u64,
    ext_hint: Option<&str>,
) -> GlimImageMeta {
    // PNG: 8-byte signature + 4-byte len + "IHDR" + 4-byte width + 4-byte height
    if bytes.len() >= 24
        && &bytes[0..8] == b"\x89PNG\r\n\x1a\n"
        && &bytes[12..16] == b"IHDR"
    {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return GlimImageMeta {
            format: "PNG".to_string(),
            width: Some(width),
            height: Some(height),
            file_size,
        };
    }

    // GIF: "GIF87a" or "GIF89a" + 2-byte LE width + 2-byte LE height
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return GlimImageMeta {
            format: "GIF".to_string(),
            width: Some(width),
            height: Some(height),
            file_size,
        };
    }

    // JPEG: SOI (FF D8) + SOF0/SOF1/SOF2/... marker scan
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let dims = parse_jpeg_dimensions(bytes);
        return GlimImageMeta {
            format: "JPEG".to_string(),
            width: dims.map(|(w, _)| w),
            height: dims.map(|(_, h)| h),
            file_size,
        };
    }

    // WebP: "RIFF" <size> "WEBP" + ("VP8 " | "VP8L" | "VP8X")
    if bytes.len() >= 16 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let dims = parse_webp_dimensions(bytes);
        return GlimImageMeta {
            format: "WebP".to_string(),
            width: dims.map(|(w, _)| w),
            height: dims.map(|(_, h)| h),
            file_size,
        };
    }

    // BMP: "BM" + DIB header
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let width = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let height =
            i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return GlimImageMeta {
            format: "BMP".to_string(),
            width: (width > 0).then_some(width),
            height: (height > 0).then_some(height),
            file_size,
        };
    }

    // SVG: XML text with <svg ... viewBox="..." or width/height>
    let is_svg_hint = ext_hint.is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if let Some(text) = utf8_prefix_strict(bytes)
        && (is_svg_hint || text.contains("<svg"))
    {
        let dims = parse_svg_dimensions(text);
        return GlimImageMeta {
            format: "SVG".to_string(),
            width: dims.map(|(w, _)| w),
            height: dims.map(|(_, h)| h),
            file_size,
        };
    }

    let format = ext_hint
        .map(|e| e.to_ascii_uppercase())
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "Image".to_string());
    GlimImageMeta {
        format,
        width: None,
        height: None,
        file_size,
    }
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        // Seek next 0xFF marker prefix.
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        // Skip fill 0xFF bytes.
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;

        // Standalone markers without length field.
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        // EOI or Start of Scan ends header metadata.
        if marker == 0xD9 || marker == 0xDA {
            break;
        }

        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }

        // SOF markers (Baseline SOF0 = 0xC0, Extended SOF1 = 0xC1, Progressive SOF2 = 0xC2, etc.)
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 7 && pos + 7 <= bytes.len() {
            let height = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            return Some((width, height));
        }

        pos += seg_len;
    }
    None
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
            let w_minus_1 =
                u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16);
            let h_minus_1 =
                u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16);
            Some((w_minus_1 + 1, h_minus_1 + 1))
        }
        b"VP8 " if bytes.len() >= 30 => {
            // Keyframe start code 0x9D 0x01 0x2A at byte 23..26.
            if bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A {
                let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
                let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
                Some((width, height))
            } else {
                None
            }
        }
        b"VP8L" if bytes.len() >= 25 => {
            if bytes[20] == 0x2F {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let width = (bits & 0x3FFF) + 1;
                let height = ((bits >> 14) & 0x3FFF) + 1;
                Some((width, height))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_svg_dimensions(svg_text: &str) -> Option<(u32, u32)> {
    let svg_start = svg_text.find("<svg")?;
    let rest = &svg_text[svg_start..];
    let tag_end = rest.find('>')?;
    let tag = &rest[..tag_end];

    if let Some(vb) = extract_xml_attr(tag, "viewBox") {
        let nums: Vec<f64> = vb
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .collect();
        if nums.len() >= 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            return Some((
                nums[2].round().clamp(1.0, u32::MAX as f64) as u32,
                nums[3].round().clamp(1.0, u32::MAX as f64) as u32,
            ));
        }
    }

    let w = extract_xml_attr(tag, "width").and_then(parse_svg_length);
    let h = extract_xml_attr(tag, "height").and_then(parse_svg_length);
    match (w, h) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    }
}

fn extract_xml_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let mut search_from = 0usize;
    while let Some(rel) = tag[search_from..].find(attr) {
        let idx = search_from + rel;
        let boundary_ok = idx == 0
            || tag.as_bytes()[idx - 1].is_ascii_whitespace()
            || tag.as_bytes()[idx - 1] == b'<';
        let after_name = &tag[idx + attr.len()..];
        let trimmed = after_name.trim_start();
        if boundary_ok && let Some(after_eq) = trimmed.strip_prefix('=') {
            let val_start = after_eq.trim_start();
            let quote = val_start.chars().next()?;
            if quote == '"' || quote == '\'' {
                let inner = &val_start[1..];
                if let Some(end) = inner.find(quote) {
                    return Some(&inner[..end]);
                }
            }
        }
        search_from = idx + attr.len();
    }
    None
}

fn parse_svg_length(raw: &str) -> Option<u32> {
    let cleaned = raw
        .trim()
        .trim_end_matches("px")
        .trim_end_matches("pt")
        .trim();
    let val = cleaned.parse::<f64>().ok()?;
    if val.is_finite() && val > 0.0 {
        Some(val.round().clamp(1.0, u32::MAX as f64) as u32)
    } else {
        None
    }
}

// ============================================================================
// PDF Metadata & Bounded Text Preview
// ============================================================================

fn inspect_pdf_file(path: &Path, file_size: u64) -> GlimPdfInfo {
    let mut page_count = None;
    let mut title = None;

    // 1. Pure-Rust bounded scan of PDF bytes.
    if let Ok((bytes, _)) = read_bounded_bytes(path, MAX_GLIM_PDF_SCAN_BYTES) {
        page_count = count_pdf_page_objects(&bytes);
        title = extract_pdf_title_literal(&bytes);
    }

    // 2. Optional macOS `mdls` enrichment when available.
    if (page_count.is_none() || title.is_none())
        && let Some((mdls_pages, mdls_title)) = probe_pdf_with_mdls(path)
    {
        if page_count.is_none() {
            page_count = mdls_pages;
        }
        if title.is_none() {
            title = mdls_title;
        }
    }

    // 3. Optional `pdftotext` bounded preview of first 3 pages when installed.
    let text_preview = extract_pdf_text_preview(path);

    GlimPdfInfo {
        file_size,
        page_count,
        title,
        text_preview,
    }
}

fn count_pdf_page_objects(bytes: &[u8]) -> Option<u32> {
    let needle = b"/Type";
    let mut count = 0u32;
    let mut i = 0usize;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j + 5 <= bytes.len() && &bytes[j..j + 5] == b"/Page" {
                let next_byte = bytes.get(j + 5).copied();
                // Distinguish `/Page` from `/Pages` or `/PageLabels`.
                let is_exact_page =
                    next_byte.is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'_');
                if is_exact_page {
                    count = count.saturating_add(1);
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    (count > 0).then_some(count)
}

fn extract_pdf_title_literal(bytes: &[u8]) -> Option<String> {
    let needle = b"/Title";
    let mut i = 0usize;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'(') {
                j += 1;
                let mut out = Vec::new();
                let mut depth = 1usize;
                while j < bytes.len() && out.len() < 256 {
                    let b = bytes[j];
                    if b == b'\\' && j + 1 < bytes.len() {
                        out.push(bytes[j + 1]);
                        j += 2;
                        continue;
                    }
                    if b == b'(' {
                        depth += 1;
                        out.push(b);
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        out.push(b);
                    } else {
                        out.push(b);
                    }
                    j += 1;
                }
                if let Ok(text) = std::str::from_utf8(&out) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                        return Some(trimmed.to_string());
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

fn resolve_tool_binary(name: &str) -> Option<PathBuf> {
    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_os) = env::var_os("PATH") {
        candidate_dirs.extend(env::split_paths(&path_os));
    }
    for standard in ["/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"] {
        let p = PathBuf::from(standard);
        if !candidate_dirs.contains(&p) {
            candidate_dirs.push(p);
        }
    }
    for dir in candidate_dirs {
        let full = dir.join(name);
        if is_executable_file(&full) {
            return Some(full);
        }
    }
    None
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

fn validate_safe_file_arg(path: &Path) -> Option<String> {
    let s = path.to_str()?;
    if s.is_empty() || s.contains('\0') || s.contains('\r') || s.contains('\n') {
        return None;
    }
    if s.starts_with('-') {
        Some(format!("./{s}"))
    } else {
        Some(s.to_string())
    }
}

fn run_bounded_subprocess(
    program: &Path,
    args: &[String],
    max_stdout: usize,
) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || -> Vec<u8> {
        let Some(mut reader) = stdout_pipe else {
            return Vec::new();
        };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = max_stdout.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let stderr_handle = thread::spawn(move || {
        let Some(mut reader) = stderr_pipe else {
            return;
        };
        let mut discarded = 0usize;
        let mut chunk = [0u8; 2048];
        while let Ok(n) = reader.read(&mut chunk) {
            if n == 0 {
                break;
            }
            discarded = discarded.saturating_add(n);
            if discarded > MAX_SUBPROCESS_STDERR_BYTES {
                // Keep draining without retaining memory.
                continue;
            }
        }
    });

    let status = child.wait().ok()?;
    let stdout = stdout_handle.join().unwrap_or_default();
    let _ = stderr_handle.join();

    status.success().then_some(stdout)
}

fn probe_pdf_with_mdls(path: &Path) -> Option<(Option<u32>, Option<String>)> {
    let mdls_bin = resolve_tool_binary("mdls")?;
    let path_arg = validate_safe_file_arg(path)?;
    let args = vec![
        "-name".to_string(),
        "kMDItemNumberOfPages".to_string(),
        "-name".to_string(),
        "kMDItemTitle".to_string(),
        "--".to_string(),
        path_arg,
    ];
    let stdout = run_bounded_subprocess(&mdls_bin, &args, 16 * 1024)?;
    let text = String::from_utf8_lossy(&stdout);

    let mut pages = None;
    let mut title = None;
    for line in text.lines() {
        let Some((key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = raw_val.trim();
        if val.is_empty() || val == "(null)" {
            continue;
        }
        if key == "kMDItemNumberOfPages" {
            pages = val.parse::<u32>().ok().filter(|&n| n > 0);
        } else if key == "kMDItemTitle" {
            let cleaned = val.trim_matches('"').trim();
            if !cleaned.is_empty() {
                title = Some(cleaned.to_string());
            }
        }
    }

    Some((pages, title))
}

fn extract_pdf_text_preview(path: &Path) -> Option<String> {
    let pdftotext_bin = resolve_tool_binary("pdftotext")?;
    let path_arg = validate_safe_file_arg(path)?;
    let args = vec![
        "-f".to_string(),
        "1".to_string(),
        "-l".to_string(),
        "3".to_string(),
        "-enc".to_string(),
        "UTF-8".to_string(),
        path_arg,
        "-".to_string(),
    ];
    let stdout = run_bounded_subprocess(&pdftotext_bin, &args, MAX_GLIM_PDF_TEXT_BYTES)?;
    let text = utf8_prefix_lossy(&stdout, stdout.len() >= MAX_GLIM_PDF_TEXT_BYTES);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

// ============================================================================
// SQLite Schema Preview
// ============================================================================

fn inspect_sqlite_file(path: &Path, file_size: u64) -> (Option<GlimSqlitePreview>, Option<String>) {
    let Some(sqlite_bin) = resolve_tool_binary("sqlite3") else {
        return (
            Some(GlimSqlitePreview {
                file_size,
                tables: Vec::new(),
            }),
            Some("sqlite3 CLI not found on PATH".to_string()),
        );
    };
    let Some(path_arg) = validate_safe_file_arg(path) else {
        return (
            Some(GlimSqlitePreview {
                file_size,
                tables: Vec::new(),
            }),
            Some("Invalid SQLite database path".to_string()),
        );
    };
    let list_args = vec![
        "-readonly".to_string(),
        path_arg.clone(),
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name;"
            .to_string(),
    ];
    let Some(stdout) = run_bounded_subprocess(&sqlite_bin, &list_args, 64 * 1024) else {
        return (
            Some(GlimSqlitePreview {
                file_size,
                tables: Vec::new(),
            }),
            Some("Failed to inspect SQLite schema".to_string()),
        );
    };
    let mut tables = Vec::new();
    for raw_name in String::from_utf8_lossy(&stdout).lines() {
        let name = raw_name.trim();
        if name.is_empty() {
            continue;
        }
        let escaped = name.replace('"', "\"\"");
        let count_args = vec![
            "-readonly".to_string(),
            path_arg.clone(),
            format!("SELECT COUNT(*) FROM \"{escaped}\";"),
        ];
        let row_count = run_bounded_subprocess(&sqlite_bin, &count_args, 1024).and_then(|out| {
            String::from_utf8_lossy(&out)
                .trim()
                .parse::<u64>()
                .ok()
        });
        tables.push((name.to_string(), row_count));
        if tables.len() >= 256 {
            break;
        }
    }
    (Some(GlimSqlitePreview { file_size, tables }), None)
}

// ============================================================================
// Bounded File Reading & Unified Inspector
// ============================================================================

fn read_bounded_bytes(path: &Path, max_bytes: usize) -> Result<(Vec<u8>, bool), String> {
    let file = File::open(path)
        .map_err(|err| format!("Failed to open '{}': {err}", path.display()))?;
    let read_cap = max_bytes.saturating_add(1);
    let mut buf = Vec::new();
    file.take(read_cap as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("Failed to read '{}': {err}", path.display()))?;
    let truncated = buf.len() > max_bytes;
    if truncated {
        buf.truncate(max_bytes);
    }
    Ok((buf, truncated))
}

fn looks_binary(bytes: &[u8]) -> bool {
    let probe_len = bytes.len().min(4096);
    bytes[..probe_len].contains(&0)
}

fn utf8_prefix_lossy(bytes: &[u8], truncated: bool) -> String {
    let safe_slice = if truncated {
        match std::str::from_utf8(bytes) {
            Ok(_) => bytes,
            Err(err) if err.error_len().is_none() => &bytes[..err.valid_up_to()],
            Err(_) => bytes,
        }
    } else {
        bytes
    };
    String::from_utf8_lossy(safe_slice).into_owned()
}

fn utf8_prefix_strict(bytes: &[u8]) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s),
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok(),
        Err(_) => None,
    }
}

/// Inspects `path` safely with bounded I/O and returns a structured [`GlimFileInspection`]
/// tailored to its detected [`GlimFileKind`].
pub fn inspect_glim_file(path: &Path) -> GlimFileInspection {
    let mut kind = classify_file_kind(path);
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(err) => {
            return GlimFileInspection {
                kind,
                file_size: 0,
                truncated: false,
                text_preview: None,
                data_grid: None,
                json_nodes: None,
                image_meta: None,
                pdf_info: None,
                sqlite_preview: None,
                error: Some(format!("Failed to stat '{}': {err}", path.display())),
            };
        }
    };

    let file_size = meta.len();
    if !meta.is_file() {
        let error_msg = if meta.is_dir() {
            format!("'{}' is a directory, not a file.", path.display())
        } else {
            format!("'{}' is not a regular file.", path.display())
        };
        return GlimFileInspection {
            kind,
            file_size,
            truncated: false,
            text_preview: None,
            data_grid: None,
            json_nodes: None,
            image_meta: None,
            pdf_info: None,
            sqlite_preview: None,
            error: Some(error_msg),
        };
    }

    match kind {
        GlimFileKind::Csv | GlimFileKind::Tsv => {
            let delimiter = if kind == GlimFileKind::Csv { ',' } else { '\t' };
            match read_bounded_bytes(path, MAX_GLIM_STRUCTURED_BYTES) {
                Ok((bytes, truncated)) => {
                    let text = utf8_prefix_lossy(&bytes, truncated);
                    let grid = DataGridModel::parse_delimited(&text, delimiter);
                    let data_grid = (!grid.columns.is_empty()).then_some(grid);
                    GlimFileInspection {
                        kind,
                        file_size,
                        truncated: truncated || file_size > MAX_GLIM_STRUCTURED_BYTES as u64,
                        text_preview: Some(text),
                        data_grid,
                        json_nodes: None,
                        image_meta: None,
                        pdf_info: None,
                        sqlite_preview: None,
                        error: None,
                    }
                }
                Err(err) => empty_inspection_error(kind, file_size, err),
            }
        }
        GlimFileKind::Json => match read_bounded_bytes(path, MAX_GLIM_STRUCTURED_BYTES) {
            Ok((bytes, truncated)) => {
                let text = utf8_prefix_lossy(&bytes, truncated);
                let mut json_nodes = None;
                let mut data_grid = None;
                let mut parse_error = None;
                if !truncated {
                    match flatten_json_tree(&text, DEFAULT_MAX_JSON_NODES) {
                        Ok(nodes) => json_nodes = Some(nodes),
                        Err(err) => parse_error = Some(err),
                    }
                    data_grid = DataGridModel::from_json_array(&text);
                }
                GlimFileInspection {
                    kind,
                    file_size,
                    truncated: truncated || file_size > MAX_GLIM_STRUCTURED_BYTES as u64,
                    text_preview: Some(text),
                    data_grid,
                    json_nodes,
                    image_meta: None,
                    pdf_info: None,
                    sqlite_preview: None,
                    error: parse_error,
                }
            }
            Err(err) => empty_inspection_error(kind, file_size, err),
        },
        GlimFileKind::Image => match read_bounded_bytes(path, MAX_GLIM_IMAGE_HEADER_BYTES) {
            Ok((bytes, truncated)) => {
                let ext = path.extension().and_then(|e| e.to_str());
                let image_meta = parse_image_meta_from_bytes(&bytes, file_size, ext);
                let text_preview = if image_meta.format == "SVG" {
                    utf8_prefix_strict(&bytes).map(ToString::to_string)
                } else {
                    None
                };
                GlimFileInspection {
                    kind,
                    file_size,
                    truncated,
                    text_preview,
                    data_grid: None,
                    json_nodes: None,
                    image_meta: Some(image_meta),
                    pdf_info: None,
                    sqlite_preview: None,
                    error: None,
                }
            }
            Err(err) => empty_inspection_error(kind, file_size, err),
        },
        GlimFileKind::Pdf => {
            let pdf_info = inspect_pdf_file(path, file_size);
            GlimFileInspection {
                kind,
                file_size,
                truncated: false,
                text_preview: pdf_info.text_preview.clone(),
                data_grid: None,
                json_nodes: None,
                image_meta: None,
                pdf_info: Some(pdf_info),
                sqlite_preview: None,
                error: None,
            }
        }
        GlimFileKind::Sqlite => {
            let (sqlite_preview, error) = inspect_sqlite_file(path, file_size);
            GlimFileInspection {
                kind,
                file_size,
                truncated: false,
                text_preview: None,
                data_grid: None,
                json_nodes: None,
                image_meta: None,
                pdf_info: None,
                sqlite_preview,
                error,
            }
        }
        GlimFileKind::Binary => GlimFileInspection {
            kind,
            file_size,
            truncated: false,
            text_preview: None,
            data_grid: None,
            json_nodes: None,
            image_meta: None,
            pdf_info: None,
            sqlite_preview: None,
            error: None,
        },
        GlimFileKind::Markdown | GlimFileKind::StructuredConfig | GlimFileKind::Code => {
            match read_bounded_bytes(path, MAX_GLIM_TEXT_BYTES) {
                Ok((bytes, truncated)) => {
                    if looks_binary(&bytes) {
                        kind = GlimFileKind::Binary;
                        return GlimFileInspection {
                            kind,
                            file_size,
                            truncated: false,
                            text_preview: None,
                            data_grid: None,
                            json_nodes: None,
                            image_meta: None,
                            pdf_info: None,
                            sqlite_preview: None,
                            error: None,
                        };
                    }
                    let text = utf8_prefix_lossy(&bytes, truncated);
                    GlimFileInspection {
                        kind,
                        file_size,
                        truncated: truncated || file_size > MAX_GLIM_TEXT_BYTES as u64,
                        text_preview: Some(text),
                        data_grid: None,
                        json_nodes: None,
                        image_meta: None,
                        pdf_info: None,
                        sqlite_preview: None,
                        error: None,
                    }
                }
                Err(err) => empty_inspection_error(kind, file_size, err),
            }
        }
    }
}

fn empty_inspection_error(kind: GlimFileKind, file_size: u64, error: String) -> GlimFileInspection {
    GlimFileInspection {
        kind,
        file_size,
        truncated: false,
        text_preview: None,
        data_grid: None,
        json_nodes: None,
        image_meta: None,
        pdf_info: None,
        sqlite_preview: None,
        error: Some(error),
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_file_kind_covers_twenty_plus_extensions_and_special_names() {
        let cases = [
            ("README.md", GlimFileKind::Markdown),
            ("docs/guide.mdx", GlimFileKind::Markdown),
            ("metrics.csv", GlimFileKind::Csv),
            ("events.tsv", GlimFileKind::Tsv),
            ("package.json", GlimFileKind::Json),
            ("notebook.ipynb", GlimFileKind::Json),
            ("config.yaml", GlimFileKind::StructuredConfig),
            ("Cargo.toml", GlimFileKind::StructuredConfig),
            ("settings.ini", GlimFileKind::StructuredConfig),
            ("main.tf", GlimFileKind::StructuredConfig),
            (".env.local", GlimFileKind::StructuredConfig),
            ("banner.png", GlimFileKind::Image),
            ("photo.JPG", GlimFileKind::Image),
            ("anim.gif", GlimFileKind::Image),
            ("hero.webp", GlimFileKind::Image),
            ("logo.svg", GlimFileKind::Image),
            ("favicon.ico", GlimFileKind::Image),
            ("app.sqlite3", GlimFileKind::Sqlite),
            ("cache.db", GlimFileKind::Sqlite),
            ("spec.pdf", GlimFileKind::Pdf),
            ("src/lib.rs", GlimFileKind::Code),
            ("web/App.tsx", GlimFileKind::Code),
            ("script.py", GlimFileKind::Code),
            ("Makefile", GlimFileKind::Code),
            ("Dockerfile", GlimFileKind::Code),
            ("archive.tar.gz", GlimFileKind::Binary),
            ("module.wasm", GlimFileKind::Binary),
            ("font.woff2", GlimFileKind::Binary),
        ];

        for (path, expected) in cases {
            assert_eq!(
                classify_file_kind(Path::new(path)),
                expected,
                "classification mismatch for {path}"
            );
        }
    }

    #[test]
    fn flatten_json_tree_preserves_hierarchy_and_respects_node_cap() {
        let raw = r#"{
            "service": "term-emu",
            "version": 2,
            "enabled": true,
            "deprecated": null,
            "tags": ["gpu", "diff"],
            "nested": { "retries": 3 }
        }"#;

        let nodes = flatten_json_tree(raw, 100).expect("flatten json");
        assert_eq!(nodes[0].depth, 0);
        assert_eq!(nodes[0].key, "$");
        assert_eq!(nodes[0].value_kind, "object");
        assert_eq!(nodes[0].child_count, Some(6));

        assert!(nodes.iter().any(|n| {
            n.depth == 1 && n.key == "service" && n.value_kind == "string" && n.value_preview == "\"term-emu\""
        }));
        assert!(nodes.iter().any(|n| {
            n.depth == 1 && n.key == "tags" && n.value_kind == "array" && n.child_count == Some(2)
        }));
        assert!(nodes.iter().any(|n| {
            n.depth == 2 && n.key == "[0]" && n.value_preview == "\"gpu\""
        }));
        assert!(nodes.iter().any(|n| {
            n.depth == 2 && n.key == "retries" && n.value_kind == "number" && n.value_preview == "3"
        }));

        let capped = flatten_json_tree(raw, 3).expect("capped flatten");
        assert_eq!(capped.len(), 3);
        assert!(flatten_json_tree("{bad json", 10).is_err());
    }

    #[test]
    fn pure_rust_image_header_parser_decodes_png_gif_jpeg_webp_and_svg() {
        // Minimal PNG header (1280 x 720)
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1280u32.to_be_bytes());
        png.extend_from_slice(&720u32.to_be_bytes());
        let png_meta = parse_image_meta_from_bytes(&png, 4096, Some("png"));
        assert_eq!(png_meta.format, "PNG");
        assert_eq!(png_meta.width, Some(1280));
        assert_eq!(png_meta.height, Some(720));
        assert_eq!(png_meta.file_size, 4096);

        // Minimal GIF89a header (640 x 480)
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&640u16.to_le_bytes());
        gif.extend_from_slice(&480u16.to_le_bytes());
        let gif_meta = parse_image_meta_from_bytes(&gif, 1024, Some("gif"));
        assert_eq!(gif_meta.format, "GIF");
        assert_eq!(gif_meta.width, Some(640));
        assert_eq!(gif_meta.height, Some(480));

        // Minimal JPEG SOI + SOF0 (800 x 600)
        let jpeg = vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, // dummy APP0 segment
            0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, precision=8
            0x02, 0x58, // height = 600
            0x03, 0x20, // width = 800
            0x03, 0x01, 0x11, 0x00,
        ];
        let jpeg_meta = parse_image_meta_from_bytes(&jpeg, 2048, Some("jpg"));
        assert_eq!(jpeg_meta.format, "JPEG");
        assert_eq!(jpeg_meta.width, Some(800));
        assert_eq!(jpeg_meta.height, Some(600));

        // Minimal WebP VP8X (1920 x 1080)
        let mut webp = vec![0u8; 30];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        webp[12..16].copy_from_slice(b"VP8X");
        let w = 1920u32 - 1;
        let h = 1080u32 - 1;
        webp[24] = (w & 0xFF) as u8;
        webp[25] = ((w >> 8) & 0xFF) as u8;
        webp[26] = ((w >> 16) & 0xFF) as u8;
        webp[27] = (h & 0xFF) as u8;
        webp[28] = ((h >> 8) & 0xFF) as u8;
        webp[29] = ((h >> 16) & 0xFF) as u8;
        let webp_meta = parse_image_meta_from_bytes(&webp, 8192, Some("webp"));
        assert_eq!(webp_meta.format, "WebP");
        assert_eq!(webp_meta.width, Some(1920));
        assert_eq!(webp_meta.height, Some(1080));

        // SVG viewBox
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 128"><rect/></svg>"#;
        let svg_meta = parse_image_meta_from_bytes(svg, svg.len() as u64, Some("svg"));
        assert_eq!(svg_meta.format, "SVG");
        assert_eq!(svg_meta.width, Some(256));
        assert_eq!(svg_meta.height, Some(128));
    }

    #[test]
    fn inspect_glim_file_parses_csv_tsv_json_and_pdf() {
        let dir = tempfile::tempdir().expect("tempdir");

        // CSV
        let csv_path = dir.path().join("users.csv");
        fs::write(&csv_path, "id,name,score\n1,Alice,95\n2,Bob,88\n").expect("write csv");
        let csv_insp = inspect_glim_file(&csv_path);
        assert_eq!(csv_insp.kind, GlimFileKind::Csv);
        let grid = csv_insp.data_grid.expect("csv grid");
        assert_eq!(grid.columns, vec!["id", "name", "score"]);
        assert_eq!(grid.rows.len(), 2);

        // TSV
        let tsv_path = dir.path().join("metrics.tsv");
        fs::write(&tsv_path, "metric\tvalue\nlatency\t12.5\n").expect("write tsv");
        let tsv_insp = inspect_glim_file(&tsv_path);
        assert_eq!(tsv_insp.kind, GlimFileKind::Tsv);
        let tsv_grid = tsv_insp.data_grid.expect("tsv grid");
        assert_eq!(tsv_grid.columns, vec!["metric", "value"]);
        assert_eq!(tsv_grid.rows, vec![vec!["latency", "12.5"]]);

        // JSON array of objects gets both tree and DataGridModel
        let json_path = dir.path().join("records.json");
        fs::write(
            &json_path,
            r#"[{"id":1,"lang":"Rust"},{"id":2,"lang":"TypeScript"}]"#,
        )
        .expect("write json");
        let json_insp = inspect_glim_file(&json_path);
        assert_eq!(json_insp.kind, GlimFileKind::Json);
        assert!(json_insp.json_nodes.as_ref().is_some_and(|n| !n.is_empty()));
        let json_grid = json_insp.data_grid.expect("json array grid");
        assert_eq!(json_grid.columns, vec!["id", "lang"]);
        assert_eq!(json_grid.rows.len(), 2);

        // Minimal synthetic PDF for pure-Rust page count + title extraction
        let pdf_path = dir.path().join("sample.pdf");
        fs::write(
            &pdf_path,
            b"%PDF-1.4\n1 0 obj << /Type /Pages /Count 2 >> endobj\n2 0 obj << /Type /Page >> endobj\n3 0 obj << /Type /Page >> endobj\n4 0 obj << /Title (Sprint 2 Architecture) >> endobj\n%%EOF\n",
        )
        .expect("write pdf");
        let pdf_insp = inspect_glim_file(&pdf_path);
        assert_eq!(pdf_insp.kind, GlimFileKind::Pdf);
        let pdf_info = pdf_insp.pdf_info.expect("pdf info");
        assert_eq!(pdf_info.page_count, Some(2));
        assert_eq!(pdf_info.title.as_deref(), Some("Sprint 2 Architecture"));
    }

    #[test]
    fn inspect_glim_file_previews_sqlite_tables() {
        let Some(sqlite_bin) = resolve_tool_binary("sqlite3") else {
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("demo.sqlite3");

        let status = Command::new(&sqlite_bin)
            .arg(&db_path)
            .arg(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT); \
                 INSERT INTO items (label) VALUES ('alpha'), ('beta'), ('gamma');",
            )
            .status()
            .expect("run sqlite3");
        assert!(status.success(), "seed sqlite failed: {status}");

        let insp = inspect_glim_file(&db_path);
        assert_eq!(insp.kind, GlimFileKind::Sqlite);
        assert!(insp.error.is_none(), "unexpected error: {:?}", insp.error);
        let preview = insp.sqlite_preview.expect("sqlite preview");
        assert!(preview.file_size > 0);
        assert!(
            preview
                .tables
                .iter()
                .any(|(name, count)| name == "items" && *count == Some(3)),
            "expected items table with 3 rows, got {:?}",
            preview.tables
        );
    }

    #[test]
    fn svg_truncated_mid_utf8_and_subpixel_viewbox_parse_cleanly() {
        // Sub-pixel viewBox clamps cleanly to at least 1x1 rather than 0x0.
        let subpixel_svg =
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 0.4 0.3"><rect/></svg>"#;
        let subpixel_meta =
            parse_image_meta_from_bytes(subpixel_svg, subpixel_svg.len() as u64, Some("svg"));
        assert_eq!(subpixel_meta.format, "SVG");
        assert_eq!(subpixel_meta.width, Some(1));
        assert_eq!(subpixel_meta.height, Some(1));

        // Sub-pixel width/height attributes also clamp cleanly to at least 1x1.
        let subpixel_wh =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="0.2px" height="0.49"><rect/></svg>"#;
        let subpixel_wh_meta =
            parse_image_meta_from_bytes(subpixel_wh, subpixel_wh.len() as u64, Some("svg"));
        assert_eq!(subpixel_wh_meta.width, Some(1));
        assert_eq!(subpixel_wh_meta.height, Some(1));

        // >64 KiB SVG whose 65536-byte boundary cuts inside a 4-byte UTF-8 character (`🚀`).
        let header = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 256"><!-- "#;
        let pad_len = MAX_GLIM_IMAGE_HEADER_BYTES - header.len() - 2;
        let mut large_svg = String::with_capacity(MAX_GLIM_IMAGE_HEADER_BYTES + 64);
        large_svg.push_str(header);
        for _ in 0..pad_len {
            large_svg.push('a');
        }
        // 4-byte UTF-8 emoji straddles bytes 65534..65538, so the 64 KiB prefix ends mid-char.
        large_svg.push('🚀');
        large_svg.push_str(" --></svg>");
        assert!(large_svg.len() > MAX_GLIM_IMAGE_HEADER_BYTES);
        assert!(std::str::from_utf8(&large_svg.as_bytes()[..MAX_GLIM_IMAGE_HEADER_BYTES]).is_err());

        let dir = tempfile::tempdir().expect("tempdir");
        let svg_path = dir.path().join("huge.svg");
        fs::write(&svg_path, large_svg.as_bytes()).expect("write large svg");

        let insp = inspect_glim_file(&svg_path);
        assert_eq!(insp.kind, GlimFileKind::Image);
        assert!(insp.truncated);
        let meta = insp.image_meta.expect("image meta");
        assert_eq!(meta.format, "SVG");
        assert_eq!(meta.width, Some(512));
        assert_eq!(meta.height, Some(256));
        assert!(
            insp.text_preview
                .as_deref()
                .is_some_and(|t| t.starts_with("<svg"))
        );
    }
}
