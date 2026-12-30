//! Rich inline chat content parsing & deterministic layout for TermEmu's OMP Agent:
//! - Markdown segment splitting (prose vs. interactive charts, diagrams, and reusable script/code blocks)
//! - Flexible JSON chart specification parser (`bar`, `horizontal-bar`, `line`, `area`, `pie`, `donut`, `radar`, `sankey`)
//! - Mermaid & JSON diagram parser + cycle-safe layered flowchart & sequence layout engines.

use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

// ── Markdown Segmentation ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum RichMarkdownSegment {
    Markdown(String),
    Chart(ChartBlock),
    Diagram(DiagramBlock),
    Code(CodeBlockSpec),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChartBlock {
    Ready { spec: ChartSpec, raw: String },
    Streaming { title_hint: Option<String>, kind_hint: Option<ChartKind> },
    Invalid { raw: String, error: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiagramBlock {
    Ready { spec: DiagramSpec, raw: String },
    Streaming { kind_hint: DiagramKind },
    Invalid { raw: String, error: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptRunner {
    Python,
    Shell,
    JavaScript,
    TypeScript,
    Ruby,
}

impl ScriptRunner {
    pub fn from_lang(lang: &str) -> Option<Self> {
        match lang.trim().to_ascii_lowercase().as_str() {
            "py" | "python" | "python3" => Some(Self::Python),
            "sh" | "bash" | "zsh" | "shell" | "console" => Some(Self::Shell),
            "js" | "javascript" | "mjs" | "cjs" | "node" => Some(Self::JavaScript),
            "ts" | "typescript" => Some(Self::TypeScript),
            "rb" | "ruby" => Some(Self::Ruby),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Python => "py",
            Self::Shell => "sh",
            Self::JavaScript => "mjs",
            Self::TypeScript => "ts",
            Self::Ruby => "rb",
        }
    }

    pub fn run_label(self) -> &'static str {
        match self {
            Self::Python => "Run Python",
            Self::Shell => "Run Shell",
            Self::JavaScript => "Run JS",
            Self::TypeScript => "Run TS",
            Self::Ruby => "Run Ruby",
        }
    }

    pub fn terminal_command_for_file(self, rel_path: &str) -> String {
        match self {
            Self::Python => format!("python3 {rel_path}"),
            Self::Shell => format!("bash {rel_path}"),
            Self::JavaScript => format!("node {rel_path}"),
            Self::TypeScript => format!("bun run {rel_path}"),
            Self::Ruby => format!("ruby {rel_path}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockSpec {
    pub language: String,
    pub display_language: String,
    pub title: Option<String>,
    pub code: String,
    pub line_count: usize,
    pub runner: Option<ScriptRunner>,
    pub reusable_script: bool,
    pub is_streaming: bool,
}

impl CodeBlockSpec {
    pub fn from_fence(info: &str, code: &str, is_streaming: bool) -> Self {
        let trimmed_info = info.trim();
        let raw_lang = trimmed_info
            .split(|c: char| c.is_whitespace() || c == '{' || c == ':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let language = normalize_code_language(&raw_lang);
        let display_language = display_language_name(&language);
        let title = extract_fence_title(trimmed_info, code);
        let runner = ScriptRunner::from_lang(&language);
        let line_count = if code.is_empty() {
            0
        } else {
            code.lines().count()
        };
        let reusable_script = is_reusable_script(&language, code, line_count, runner.is_some());
        Self {
            language,
            display_language,
            title,
            code: code.to_string(),
            line_count,
            runner,
            reusable_script,
            is_streaming,
        }
    }

    pub fn suggested_filename(&self) -> String {
        if let Some(title) = &self.title {
            let clean = title.trim();
            if clean.contains('.') && !clean.contains(' ') && clean.len() <= 64 {
                return clean
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
                    .collect();
            }
            let slug: String = clean
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let slug = slug
                .split('_')
                .filter(|s| !s.is_empty())
                .take(5)
                .collect::<Vec<_>>()
                .join("_");
            if !slug.is_empty() {
                return format!("{slug}.{}", language_file_extension(&self.language));
            }
        }
        format!("script.{}", language_file_extension(&self.language))
    }

    pub fn first_meaningful_line(&self) -> String {
        for line in self.code.lines() {
            let t = line.trim();
            if !t.is_empty() {
                return t.chars().take(72).collect();
            }
        }
        String::new()
    }
}

pub fn normalize_code_language(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "py" | "python3" | "py3" => "python".to_string(),
        "sh" | "zsh" | "shell" | "console" => "bash".to_string(),
        "js" | "mjs" | "cjs" | "node" => "javascript".to_string(),
        "ts" => "typescript".to_string(),
        "rs" => "rust".to_string(),
        "rb" => "ruby".to_string(),
        "yml" => "yaml".to_string(),
        "md" => "markdown".to_string(),
        "c++" | "cc" | "cxx" => "cpp".to_string(),
        "" => "text".to_string(),
        other => other.to_string(),
    }
}

pub fn display_language_name(lang: &str) -> String {
    match lang.trim().to_ascii_lowercase().as_str() {
        "python" | "py" => "Python".to_string(),
        "bash" | "sh" | "zsh" | "shell" => "Bash".to_string(),
        "javascript" | "js" => "JavaScript".to_string(),
        "typescript" | "ts" => "TypeScript".to_string(),
        "tsx" => "TSX".to_string(),
        "jsx" => "JSX".to_string(),
        "rust" | "rs" => "Rust".to_string(),
        "sql" => "SQL".to_string(),
        "json" | "jsonc" => "JSON".to_string(),
        "yaml" | "yml" => "YAML".to_string(),
        "toml" => "TOML".to_string(),
        "go" => "Go".to_string(),
        "ruby" | "rb" => "Ruby".to_string(),
        "c" => "C".to_string(),
        "cpp" => "C++".to_string(),
        "java" => "Java".to_string(),
        "swift" => "Swift".to_string(),
        "html" => "HTML".to_string(),
        "css" => "CSS".to_string(),
        "diff" => "Diff".to_string(),
        "markdown" | "md" => "Markdown".to_string(),
        "text" | "" => "Code".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Code".to_string(),
            }
        }
    }
}

pub fn language_file_extension(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "python" | "py" => "py",
        "bash" | "sh" | "zsh" | "shell" => "sh",
        "javascript" | "js" => "mjs",
        "typescript" | "ts" => "ts",
        "tsx" => "tsx",
        "jsx" => "jsx",
        "rust" | "rs" => "rs",
        "sql" => "sql",
        "json" => "json",
        "yaml" | "yml" => "yml",
        "toml" => "toml",
        "go" => "go",
        "ruby" | "rb" => "rb",
        "c" => "c",
        "cpp" => "cpp",
        "html" => "html",
        "css" => "css",
        "markdown" | "md" => "md",
        _ => "txt",
    }
}

fn extract_fence_title(info: &str, code: &str) -> Option<String> {
    // Support `python title="Analyze commits"`, `python filename=stats.py`, or `python stats.py`
    for key in ["title=", "filename=", "file=", "name="] {
        if let Some(idx) = info.find(key) {
            let rest = info[idx + key.len()..].trim_start();
            let extracted = if let Some(quoted) = rest.strip_prefix('"') {
                quoted.split('"').next().unwrap_or("")
            } else if let Some(quoted) = rest.strip_prefix('\'') {
                quoted.split('\'').next().unwrap_or("")
            } else {
                rest.split_whitespace().next().unwrap_or("")
            };
            let trimmed = extracted.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let mut parts = info.split_whitespace();
    let _lang = parts.next();
    if let Some(second) = parts.next() {
        let cleaned = second.trim_matches(|c| matches!(c, '"' | '\'' | '{' | '}'));
        if !cleaned.is_empty() && !cleaned.contains('=') {
            return Some(cleaned.to_string());
        }
    }
    // Check first-line `# script_name.py` or `// file.ts`
    if let Some(first) = code.lines().next().map(str::trim) {
        if let Some(rest) = first
            .strip_prefix("# ")
            .or_else(|| first.strip_prefix("// "))
            .or_else(|| first.strip_prefix("-- "))
        {
            let rest = rest.trim();
            if !rest.is_empty()
                && rest.len() <= 56
                && !rest.starts_with('!')
                && (rest.contains('.') || !rest.contains("  "))
            {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn is_reusable_script(_lang: &str, code: &str, line_count: usize, is_runnable: bool) -> bool {
    if !is_runnable {
        return false;
    }
    if line_count >= 5 {
        return true;
    }
    let trimmed = code.trim();
    line_count >= 3
        && (trimmed.starts_with("#!")
            || trimmed.contains("def ")
            || trimmed.contains("import ")
            || trimmed.contains("from ")
            || trimmed.contains("function "))
}

// ── Smart Autolinking for Agent Output (Linear, GitHub, Files, URLs) ──────────

/// Workspace context discovered once per working directory so short references like
/// `aira-docs#371`, `#42`, or `AIR-1590` resolve to exact clickable URLs with zero per-frame I/O.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutolinkContext {
    /// Default GitHub org/owner inferred from `cwd` or child git remotes (e.g. `"get-aira"`).
    pub default_github_owner: Option<String>,
    /// Default GitHub repo inferred when `cwd` itself is a GitHub repository.
    pub default_github_repo: Option<String>,
    /// Mapping of lowercase repo directory / name → `"owner/repo"` (for multi-repo workspaces).
    pub subrepo_github_map: Vec<(String, String)>,
    /// Optional Linear workspace slug (when `None`, uses `https://linear.app/issue/<KEY>`).
    pub linear_workspace: Option<String>,
}

fn parse_github_remote_from_git_config(config_path: &Path) -> Option<(String, String)> {
    let text = fs::read_to_string(config_path).ok()?;
    let mut in_origin = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            in_origin = line.eq_ignore_ascii_case("[remote \"origin\"]");
            continue;
        }
        if !in_origin {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if !k.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        if let Some(pair) = parse_github_url_owner_repo(v.trim()) {
            return Some(pair);
        }
    }
    None
}

fn parse_github_url_owner_repo(url: &str) -> Option<(String, String)> {
    let rest = url
        .strip_prefix("git@github.com:")
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .or_else(|| url.strip_prefix("https://github.com/"))
        .or_else(|| url.strip_prefix("http://github.com/"))?;
    let clean = rest.trim().trim_end_matches('/').trim_end_matches(".git");
    let (owner, repo_rest) = clean.split_once('/')?;
    let repo = repo_rest.split('/').next().unwrap_or("");
    if is_valid_github_ident(owner) && is_valid_github_repo(repo) {
        Some((owner.to_string(), repo.to_string()))
    } else {
        None
    }
}

/// Discovers GitHub remote metadata for `cwd` (and 1-level child repos in multi-repo workspaces)
/// using fast direct `.git/config` reads with zero subprocess spawns.
pub fn discover_autolink_context(cwd: &Path) -> AutolinkContext {
    let mut ctx = AutolinkContext::default();
    if let Some((owner, repo)) = parse_github_remote_from_git_config(&cwd.join(".git/config")) {
        ctx.default_github_owner = Some(owner.clone());
        ctx.default_github_repo = Some(repo.clone());
        ctx.subrepo_github_map
            .push((repo.to_ascii_lowercase(), format!("{owner}/{repo}")));
    }

    let mut owner_counts: HashMap<String, usize> = HashMap::new();
    if let Ok(entries) = fs::read_dir(cwd) {
        for entry in entries.flatten().take(48) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if let Some((owner, repo)) =
                parse_github_remote_from_git_config(&path.join(".git/config"))
            {
                *owner_counts.entry(owner.clone()).or_insert(0) += 1;
                let full = format!("{owner}/{repo}");
                let dir_key = name.to_ascii_lowercase();
                let repo_key = repo.to_ascii_lowercase();
                if !ctx.subrepo_github_map.iter().any(|(k, _)| k == &dir_key) {
                    ctx.subrepo_github_map.push((dir_key, full.clone()));
                }
                if !ctx.subrepo_github_map.iter().any(|(k, _)| k == &repo_key) {
                    ctx.subrepo_github_map.push((repo_key, full));
                }
            }
        }
    }
    if ctx.default_github_owner.is_none() {
        ctx.default_github_owner = owner_counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .map(|(owner, _)| owner);
    }
    ctx
}

fn is_valid_github_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 39
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

fn is_valid_github_repo(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !s.starts_with('.')
        && !s.ends_with('.')
}

fn is_linear_key_denylisted(prefix: &str) -> bool {
    matches!(
        prefix,
        "UTF"
            | "SHA"
            | "AES"
            | "TLS"
            | "SSL"
            | "HTTP"
            | "HTTPS"
            | "ISO"
            | "RFC"
            | "ICD"
            | "CPT"
            | "CMS"
            | "SOC"
            | "HIPAA"
            | "CSS"
            | "HTML"
            | "ES"
            | "GPT"
            | "ARM"
            | "AMD"
            | "BASE"
            | "JSON"
            | "YAML"
            | "SQL"
            | "PG"
            | "NODE"
            | "EXIT"
            | "ERR"
            | "PR"
            | "MR"
            | "ID"
            | "UI"
            | "UX"
            | "API"
            | "SDK"
            | "CLI"
            | "CPU"
            | "GPU"
            | "RAM"
            | "SSD"
            | "USB"
            | "PCI"
            | "MAC"
            | "IOS"
            | "OSX"
            | "WIN"
            | "GNU"
            | "BSD"
            | "MIT"
            | "GPL"
            | "AWS"
            | "GCP"
            | "ECS"
            | "EKS"
            | "RDS"
            | "VPC"
            | "IAM"
            | "KMS"
            | "SQS"
            | "SNS"
            | "ALB"
            | "NLB"
            | "CDN"
            | "DNS"
            | "TCP"
            | "UDP"
            | "SSH"
            | "FTP"
            | "JWT"
            | "RSA"
            | "ECC"
            | "MD"
            | "CRC"
            | "UUID"
            | "ULID"
            | "RGB"
            | "HSL"
            | "HSV"
            | "HEX"
            | "CSV"
            | "TSV"
            | "PDF"
            | "PNG"
            | "JPG"
            | "SVG"
            | "GIF"
            | "MP"
            | "AV"
            | "VP"
            | "FY"
            | "Q"
            | "EC"
            | "S3"
            | "X86"
    )
}

fn parse_linear_issue_key(token: &str) -> Option<&str> {
    let (prefix, num) = token.split_once('-')?;
    if prefix.len() < 2
        || prefix.len() > 6
        || !prefix.bytes().all(|b| b.is_ascii_uppercase())
        || is_linear_key_denylisted(prefix)
    {
        return None;
    }
    if num.is_empty()
        || num.len() > 6
        || !num.bytes().all(|b| b.is_ascii_digit())
        || num.starts_with('0')
    {
        return None;
    }
    Some(token)
}

fn is_known_file_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "mts"
            | "cts"
            | "py"
            | "pyi"
            | "go"
            | "md"
            | "mdx"
            | "json"
            | "jsonl"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "sql"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "html"
            | "htm"
            | "xml"
            | "svg"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "env"
            | "plist"
            | "swift"
            | "kt"
            | "kts"
            | "java"
            | "rb"
            | "php"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "cs"
            | "lua"
            | "zig"
            | "ex"
            | "exs"
            | "erl"
            | "hs"
            | "ml"
            | "tf"
            | "tfvars"
            | "hcl"
            | "graphql"
            | "gql"
            | "proto"
            | "prisma"
            | "vue"
            | "svelte"
            | "astro"
            | "txt"
            | "log"
            | "csv"
            | "tsv"
            | "ini"
            | "cfg"
            | "conf"
            | "lock"
            | "diff"
            | "patch"
            | "dockerfile"
            | "makefile"
            | "cmake"
            | "gradle"
            | "nix"
            | "r"
            | "jl"
            | "dart"
            | "m"
            | "mm"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
    )
}

fn is_known_exact_filename(name: &str) -> bool {
    matches!(
        name,
        "Dockerfile"
            | "Makefile"
            | "Justfile"
            | "Procfile"
            | "Gemfile"
            | "Rakefile"
            | "Brewfile"
            | "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "tsconfig.json"
            | "README"
            | "LICENSE"
            | "CHANGELOG"
            | ".gitignore"
            | ".env"
            | ".env.local"
            | ".env.example"
            | ".zshrc"
            | ".bashrc"
    )
}

fn strip_optional_line_suffix(s: &str) -> (&str, Option<&str>) {
    if let Some(idx) = s.rfind(':') {
        let suffix = &s[idx + 1..];
        if !suffix.is_empty()
            && suffix.len() <= 28
            && suffix.bytes().next().is_some_and(|b| b.is_ascii_digit())
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b','))
        {
            let base = &s[..idx];
            if !base.is_empty() {
                return (base, Some(suffix));
            }
        }
    }
    (s, None)
}

/// Parses a standalone lowercase Git commit SHA if explicitly handled elsewhere.
#[allow(dead_code)]
fn classify_git_commit_sha(token: &str) -> Option<(String, String)> {
    let len = token.len();
    if !((7..=12).contains(&len) || len == 40) {
        return None;
    }
    let mut has_digit = false;
    let mut has_hex_alpha = false;
    for b in token.bytes() {
        if b.is_ascii_digit() {
            has_digit = true;
        } else if (b'a'..=b'f').contains(&b) {
            has_hex_alpha = true;
        } else {
            return None;
        }
    }
    if !(has_digit && has_hex_alpha) {
        return None;
    }
    let display = if len == 40 {
        token[..9].to_string()
    } else {
        token.to_string()
    };
    Some((display, format!("termemu-commit://{token}")))
}

/// Classifies a single whitespace-free token as a file (`termemu-file://...`) or directory
/// (`termemu-dir://...`) reference. Rejects URLs, emails, slash commands (`/skill`), and
/// prose slashes (`a/b`).
fn classify_file_or_dir_token(token: &str) -> Option<(&'static str, String)> {
    if token.len() < 3
        || token.len() > 220
        || token.contains("://")
        || token.contains('@')
        || token.starts_with("http:")
        || token.starts_with("https:")
        || token.starts_with('#')
    {
        return None;
    }

    // Explicit directory reference ending with `/` (e.g. `aira-worktrees/`, `/Users/justinwork/checkouts/`)
    if token.ends_with('/') {
        let stripped = token.trim_end_matches('/');
        if stripped.is_empty() || stripped == "." || stripped == ".." {
            return None;
        }
        let segments: Vec<&str> = stripped.split('/').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            return None;
        }
        // Reject lone `/cmd/` or non-path punctuation
        let valid_chars = stripped.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~')
        });
        if !valid_chars {
            return None;
        }
        // Require either multiple segments (`/Users/foo/bar/`), leading `~`/`./`, or a
        // recognizable directory token containing `-`, `_`, or >= 3 alphabetic chars.
        let looks_like_dir = segments.len() >= 2
            || token.starts_with("~/")
            || token.starts_with("./")
            || token.starts_with("../")
            || (segments[0].len() >= 3
                && segments[0].bytes().any(|b| b.is_ascii_alphabetic())
                && !token.starts_with('/'));
        if looks_like_dir {
            return Some(("termemu-dir://", encode_local_link_target(token)));
        }
        return None;
    }

    let (base, line_suffix) = strip_optional_line_suffix(token);
    if base.is_empty()
        || !base.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b'+')
        })
    {
        return None;
    }

    // Reject single-segment leading-slash slash-commands (`/session`, `/skill`, `/bash`)
    if base.starts_with('/') && base.matches('/').count() < 2 {
        return None;
    }

    let filename = base.rsplit('/').next().unwrap_or(base);
    if filename.is_empty() || filename == "." || filename == ".." {
        return None;
    }

    let is_file = if is_known_exact_filename(filename) {
        true
    } else if let Some((stem, ext)) = filename.rsplit_once('.') {
        !stem.is_empty()
            && stem.bytes().any(|b| b.is_ascii_alphanumeric())
            && is_known_file_extension(ext)
            // Avoid matching version numbers like `v0.1.84` or `1.2.3`
            && !filename
                .trim_start_matches('v')
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'.')
    } else {
        false
    };

    if !is_file {
        return None;
    }

    let mut target = encode_local_link_target(base);
    if let Some(lines) = line_suffix {
        target.push_str("#L");
        target.push_str(lines);
    }
    Some(("termemu-file://", target))
}

fn encode_local_link_target(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        match b {
            b' ' => out.push_str("%20"),
            b'(' => out.push_str("%28"),
            b')' => out.push_str("%29"),
            b'[' => out.push_str("%5B"),
            b']' => out.push_str("%5D"),
            b'#' => out.push_str("%23"),
            b'?' => out.push_str("%3F"),
            b'%' => out.push_str("%25"),
            _ => out.push(b as char),
        }
    }
    out
}

fn format_linear_url(key: &str, workspace: Option<&str>) -> String {
    if let Some(slug) = workspace.map(str::trim).filter(|s| !s.is_empty()) {
        format!("https://linear.app/{slug}/issue/{key}")
    } else {
        format!("https://linear.app/issue/{key}")
    }
}

fn prescan_message_link_hints(
    md: &str,
    ctx: &AutolinkContext,
) -> (HashMap<String, String>, Option<String>) {
    let mut repo_to_owner: HashMap<String, String> = HashMap::new();
    for (repo_lc, owner_repo) in &ctx.subrepo_github_map {
        if let Some((owner, _)) = owner_repo.split_once('/') {
            repo_to_owner.insert(repo_lc.clone(), owner.to_string());
        }
    }
    let mut linear_ws = ctx.linear_workspace.clone();

    for raw in md.split(|c: char| {
        c.is_whitespace() || matches!(c, '`' | '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\'')
    }) {
        let tok = raw.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?'));
        if let Some(rest) = tok.strip_prefix("https://linear.app/") {
            let first = rest.split('/').next().unwrap_or("");
            if linear_ws.is_none()
                && !first.is_empty()
                && first != "issue"
                && is_valid_github_ident(first)
            {
                linear_ws = Some(first.to_string());
            }
        } else if let Some((owner, repo)) = parse_github_url_owner_repo(tok) {
            repo_to_owner.entry(repo.to_ascii_lowercase()).or_insert(owner);
        } else if let Some((owner_repo, num)) = tok.split_once('#')
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && let Some((owner, repo)) = owner_repo.split_once('/')
            && is_valid_github_ident(owner)
            && is_valid_github_repo(repo)
        {
            repo_to_owner
                .entry(repo.to_ascii_lowercase())
                .or_insert_with(|| owner.to_string());
        }
    }
    (repo_to_owner, linear_ws)
}

fn resolve_github_ref_token(
    token: &str,
    repo_to_owner: &HashMap<String, String>,
    ctx: &AutolinkContext,
) -> Option<String> {
    let (lhs, num) = token.split_once('#')?;
    if num.is_empty()
        || num.len() > 6
        || !num.bytes().all(|b| b.is_ascii_digit())
        || num.starts_with('0')
    {
        return None;
    }
    if lhs.is_empty() {
        // Bare `#123` when cwd is a GitHub repo (require >= 2 digits to avoid `#1` list/step refs).
        if num.len() >= 2
            && let (Some(owner), Some(repo)) = (
                ctx.default_github_owner.as_deref(),
                ctx.default_github_repo.as_deref(),
            )
        {
            return Some(format!("https://github.com/{owner}/{repo}/issues/{num}"));
        }
        return None;
    }
    if let Some((owner, repo)) = lhs.split_once('/') {
        if !repo.contains('/') && is_valid_github_ident(owner) && is_valid_github_repo(repo) {
            return Some(format!("https://github.com/{owner}/{repo}/issues/{num}"));
        }
        return None;
    }
    if is_valid_github_repo(lhs) {
        let lc = lhs.to_ascii_lowercase();
        if let Some(owner) = repo_to_owner.get(&lc) {
            return Some(format!("https://github.com/{owner}/{lhs}/issues/{num}"));
        }
        if let Some(owner) = ctx.default_github_owner.as_deref()
            && (lhs.contains('-') || lhs.contains('_'))
        {
            return Some(format!("https://github.com/{owner}/{lhs}/issues/{num}"));
        }
    }
    None
}

fn autolink_single_token(
    token: &str,
    repo_to_owner: &HashMap<String, String>,
    linear_ws: Option<&str>,
    ctx: &AutolinkContext,
) -> Option<(String, String)> {
    if token.starts_with("https://") || token.starts_with("http://") {
        let display = token
            .strip_prefix("https://")
            .or_else(|| token.strip_prefix("http://"))
            .unwrap_or(token)
            .trim_end_matches('/');
        return Some((display.to_string(), token.to_string()));
    }
    if let Some(gh_url) = resolve_github_ref_token(token, repo_to_owner, ctx) {
        return Some((token.to_string(), gh_url));
    }
    if let Some(key) = parse_linear_issue_key(token) {
        return Some((key.to_string(), format_linear_url(key, linear_ws)));
    }
    if let Some((scheme, target)) = classify_file_or_dir_token(token) {
        return Some((token.to_string(), format!("{scheme}{target}")));
    }
    None
}

fn find_closing_markdown_link_end(bytes: &[u8], open_bracket: usize) -> Option<usize> {
    let mut i = open_bracket + 1;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
            }
            b'\n' => return None,
            _ => i += 1,
        }
    }
    if depth != 0 || i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'(' {
        i += 1;
        let mut paren_depth = 1usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'(' => {
                    paren_depth += 1;
                    i += 1;
                }
                b')' => {
                    paren_depth -= 1;
                    i += 1;
                    if paren_depth == 0 {
                        return Some(i);
                    }
                }
                b'\n' => return None,
                _ => i += 1,
            }
        }
        None
    } else if bytes[i] == b'[' {
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b']' {
                return Some(i + 1);
            }
            if bytes[i] == b'\n' {
                return None;
            }
            i += 1;
        }
        None
    } else {
        None
    }
}

fn is_token_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'<' | b'>' | b'"' | b'\'' | b',' | b';' | b'|' | b'*'
        )
}

fn autolink_prose_slice(
    slice: &str,
    repo_to_owner: &HashMap<String, String>,
    linear_ws: Option<&str>,
    ctx: &AutolinkContext,
    out: &mut String,
) {
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if is_token_delimiter(bytes[i]) {
            let ch = slice[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        let start = i;
        while i < bytes.len() && !is_token_delimiter(bytes[i]) {
            let ch = slice[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
        let raw_tok = &slice[start..i];
        // Split off trailing sentence punctuation (`.`, `:`, `!`, `?`), while keeping valid
        // `:line` suffixes on file paths intact.
        let mut core_end = raw_tok.len();
        while core_end > 0 {
            let last = raw_tok.as_bytes()[core_end - 1];
            if matches!(last, b'.' | b'!' | b'?' | b':') {
                core_end -= 1;
            } else {
                break;
            }
        }
        let core = &raw_tok[..core_end];
        let trailing = &raw_tok[core_end..];
        if !core.is_empty()
            && let Some((label, url)) = autolink_single_token(core, repo_to_owner, linear_ws, ctx)
        {
            out.push('[');
            out.push_str(&label);
            out.push_str("](");
            out.push_str(&url);
            out.push(')');
            out.push_str(trailing);
        } else {
            out.push_str(raw_tok);
        }
    }
}

/// Automatically turns Linear issue keys (`AIR-1590`), GitHub PR/issue references
/// (`owner/repo#123`, `repo#123`), workspace file/directory references (`PatientQAPanel.tsx`,
/// `aira-worktrees/WORKTREES.md`, `src/shell.rs:42`, `aira-worktrees/`), and bare URLs
/// into clickable Markdown links — both in prose and single-token inline code spans — while
/// leaving fenced code blocks, existing links, and shell commands untouched.
pub fn autolink_agent_markdown(md: &str, ctx: &AutolinkContext) -> String {
    if md.is_empty() {
        return String::new();
    }
    let (repo_to_owner, linear_ws) = prescan_message_link_hints(md, ctx);
    let mut out = String::with_capacity(md.len() + md.len() / 5);
    let mut in_fence = false;
    let mut fence_char = b'`';
    let mut fence_len = 0usize;

    for raw_line in md.split_inclusive('\n') {
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line_no_nl.trim_start();
        let leading = line_no_nl.len().saturating_sub(trimmed.len());
        if !in_fence {
            if leading <= 3
                && let Some(&fc) = trimmed.as_bytes().first()
                && matches!(fc, b'`' | b'~')
            {
                let count = trimmed.bytes().take_while(|&b| b == fc).count();
                if count >= 3 {
                    in_fence = true;
                    fence_char = fc;
                    fence_len = count;
                    out.push_str(raw_line);
                    continue;
                }
            }
        } else {
            if leading <= 3 {
                let count = trimmed.bytes().take_while(|&b| b == fence_char).count();
                if count >= fence_len && trimmed[count..].trim().is_empty() {
                    in_fence = false;
                }
            }
            out.push_str(raw_line);
            continue;
        }

        // Process one non-fenced markdown line, respecting existing links, HTML tags, and code spans.
        let bytes = raw_line.as_bytes();
        let mut i = 0usize;
        let mut prose_start = 0usize;

        while i < bytes.len() {
            match bytes[i] {
                b'\\' if i + 1 < bytes.len() => {
                    i += 2;
                }
                b'`' => {
                    if prose_start < i {
                        autolink_prose_slice(
                            &raw_line[prose_start..i],
                            &repo_to_owner,
                            linear_ws.as_deref(),
                            ctx,
                            &mut out,
                        );
                    }
                    let tick_start = i;
                    let ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                    i += ticks;
                    let content_start = i;
                    let mut closed = None;
                    while i < bytes.len() {
                        if bytes[i] == b'`' {
                            let close_ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                            if close_ticks == ticks {
                                closed = Some(i);
                                i += close_ticks;
                                break;
                            }
                            i += close_ticks;
                        } else {
                            i += 1;
                        }
                    }
                    if let Some(content_end) = closed {
                        let inner = raw_line[content_start..content_end].trim();
                        if ticks == 1
                            && !inner.is_empty()
                            && !inner.chars().any(char::is_whitespace)
                            && let Some((label, url)) = autolink_single_token(
                                inner,
                                &repo_to_owner,
                                linear_ws.as_deref(),
                                ctx,
                            )
                        {
                            out.push('[');
                            out.push_str(&label);
                            out.push_str("](");
                            out.push_str(&url);
                            out.push(')');
                        } else {
                            out.push_str(&raw_line[tick_start..i]);
                        }
                    } else {
                        out.push_str(&raw_line[tick_start..]);
                        i = bytes.len();
                    }
                    prose_start = i;
                }
                b'!' if i + 1 < bytes.len() && bytes[i + 1] == b'[' => {
                    if let Some(end) = find_closing_markdown_link_end(bytes, i + 1) {
                        if prose_start < i {
                            autolink_prose_slice(
                                &raw_line[prose_start..i],
                                &repo_to_owner,
                                linear_ws.as_deref(),
                                ctx,
                                &mut out,
                            );
                        }
                        out.push_str(&raw_line[i..end]);
                        i = end;
                        prose_start = i;
                    } else {
                        i += 1;
                    }
                }
                b'[' => {
                    if let Some(end) = find_closing_markdown_link_end(bytes, i) {
                        if prose_start < i {
                            autolink_prose_slice(
                                &raw_line[prose_start..i],
                                &repo_to_owner,
                                linear_ws.as_deref(),
                                ctx,
                                &mut out,
                            );
                        }
                        out.push_str(&raw_line[i..end]);
                        i = end;
                        prose_start = i;
                    } else {
                        i += 1;
                    }
                }
                b'<' => {
                    if let Some(rel_close) = raw_line[i + 1..].find('>') {
                        let end = i + 1 + rel_close + 1;
                        let inside = &raw_line[i + 1..end - 1];
                        if inside.starts_with("http://")
                            || inside.starts_with("https://")
                            || inside.starts_with('/')
                            || inside
                                .bytes()
                                .next()
                                .is_some_and(|b| b.is_ascii_alphabetic())
                        {
                            if prose_start < i {
                                autolink_prose_slice(
                                    &raw_line[prose_start..i],
                                    &repo_to_owner,
                                    linear_ws.as_deref(),
                                    ctx,
                                    &mut out,
                                );
                            }
                            out.push_str(&raw_line[i..end]);
                            i = end;
                            prose_start = i;
                            continue;
                        }
                    }
                    i += 1;
                }
                _ => {
                    let ch = raw_line[i..].chars().next().unwrap();
                    i += ch.len_utf8();
                }
            }
        }
        if prose_start < bytes.len() {
            autolink_prose_slice(
                &raw_line[prose_start..],
                &repo_to_owner,
                linear_ws.as_deref(),
                ctx,
                &mut out,
            );
        }
    }

    out
}

fn cached_autolink_context_for_cwd(cwd: &Path) -> Arc<AutolinkContext> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<AutolinkContext>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock();
    if let Some(ctx) = guard.get(cwd) {
        return Arc::clone(ctx);
    }
    if guard.len() >= 16 {
        guard.clear();
    }
    let ctx = Arc::new(discover_autolink_context(cwd));
    guard.insert(cwd.to_path_buf(), Arc::clone(&ctx));
    ctx
}

fn inject_visible_heading_hashes_core(md: &str) -> String {
    if !md.contains('#') {
        return md.to_string();
    }
    let mut out = String::with_capacity(md.len() + 32);
    let mut in_fence = false;
    let mut fence_char = b'`';
    let mut fence_len = 0usize;

    for raw_line in md.split_inclusive('\n') {
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line_no_nl.trim_start();
        let leading = line_no_nl.len().saturating_sub(trimmed.len());

        if !in_fence {
            if leading <= 3
                && let Some(&fc) = trimmed.as_bytes().first()
                && matches!(fc, b'`' | b'~')
            {
                let count = trimmed.bytes().take_while(|&b| b == fc).count();
                if count >= 3 {
                    in_fence = true;
                    fence_char = fc;
                    fence_len = count;
                    out.push_str(raw_line);
                    continue;
                }
            }
        } else {
            if leading <= 3 {
                let count = trimmed.bytes().take_while(|&b| b == fence_char).count();
                if count >= fence_len && trimmed[count..].trim().is_empty() {
                    in_fence = false;
                }
            }
            out.push_str(raw_line);
            continue;
        }

        if leading <= 3 && trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) {
                let after = &trimmed[hashes..];
                if after.starts_with(' ') || after.starts_with('\t') {
                    out.push_str(&raw_line[..leading + hashes]);
                    out.push(' ');
                    for _ in 0..hashes {
                        out.push_str("\\#");
                    }
                    out.push_str(after);
                    continue;
                }
            }
        }

        out.push_str(raw_line);
    }

    out
}

/// Fast `memchr`-based splitter that partitions markdown into top-level chunks on blank lines
/// outside fenced code blocks (`` ``` `` / `~~~`).
///
/// Closed earlier chunks remain byte-identical as new text appends to the tail, enabling
/// O(1) chunk-level parse caching during token-by-token streaming.
pub fn split_streaming_markdown_chunks(src: &str) -> Vec<(usize, &str)> {
    if src.is_empty() {
        return Vec::new();
    }
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut chunks: Vec<(usize, &str)> = Vec::new();

    let mut pos = 0usize;
    let mut chunk_start: Option<usize> = None;
    let mut chunk_end = 0usize;
    let mut in_fence = false;
    let mut fence_char = b'`';
    let mut fence_len = 0usize;

    while pos < len {
        let line_end = match memchr::memchr(b'\n', &bytes[pos..]) {
            Some(rel) => pos + rel + 1,
            None => len,
        };
        let mut content_end = line_end;
        if content_end > pos && bytes[content_end - 1] == b'\n' {
            content_end -= 1;
        }
        if content_end > pos && bytes[content_end - 1] == b'\r' {
            content_end -= 1;
        }
        let line_no_nl = &src[pos..content_end];

        if !in_fence {
            let is_blank = line_no_nl.bytes().all(|b| b == b' ' || b == b'\t');
            if is_blank {
                if let Some(start) = chunk_start.take() {
                    chunks.push((start, &src[start..chunk_end]));
                }
                pos = line_end;
                continue;
            }

            let trimmed = line_no_nl.trim_start();
            let leading = line_no_nl.len().saturating_sub(trimmed.len());
            if leading <= 3
                && let Some(&fc) = trimmed.as_bytes().first()
                && matches!(fc, b'`' | b'~')
            {
                let count = trimmed.bytes().take_while(|&b| b == fc).count();
                let rest = &trimmed[count..];
                if count >= 3 && (fc == b'~' || !rest.contains('`')) {
                    in_fence = true;
                    fence_char = fc;
                    fence_len = count;
                }
            }
            if chunk_start.is_none() {
                chunk_start = Some(pos);
            }
            chunk_end = line_end;
        } else {
            let trimmed = line_no_nl.trim_start();
            let leading = line_no_nl.len().saturating_sub(trimmed.len());
            if leading <= 3 {
                let count = trimmed.bytes().take_while(|&b| b == fence_char).count();
                if count >= fence_len && trimmed[count..].trim().is_empty() {
                    in_fence = false;
                }
            }
            if chunk_start.is_none() {
                chunk_start = Some(pos);
            }
            chunk_end = line_end;
        }

        pos = line_end;
    }

    if let Some(start) = chunk_start {
        chunks.push((start, &src[start..chunk_end]));
    }

    chunks
}

/// Adjusts a streaming character-reveal byte boundary backwards so it never exposes:
/// - Mid-codepoint UTF-8 boundaries
/// - Half-typed markdown link/image destinations (`[text](http...`, `![alt](http...`)
/// - Incomplete block math (`$$...`) or inline math (`$...$`)
/// - Partial GFM table delimiter rows (`| ---`, `|:---|`)
///
/// Prevents layout flicker while smoothly revealing streamed assistant markdown.
pub fn settle_streaming_reveal_cut(full_text: &str, raw_cut_bytes: usize) -> usize {
    if full_text.is_empty() || raw_cut_bytes == 0 {
        return 0;
    }
    let bytes = full_text.as_bytes();
    let mut cut = raw_cut_bytes.min(full_text.len());
    while cut > 0 && !full_text.is_char_boundary(cut) {
        cut -= 1;
    }
    if cut == 0 {
        return 0;
    }

    for _ in 0..4 {
        let prev_cut = cut;

        // 1. Track fenced code blocks & block/inline math up to `cut`
        let mut pos = 0usize;
        let mut in_fence = false;
        let mut fence_char = b'`';
        let mut fence_len = 0usize;
        let mut open_block_math: Option<usize> = None;
        let mut line_start = 0usize;
        let mut prev_line_has_pipe = false;

        while pos < cut {
            let nl = memchr::memchr(b'\n', &bytes[pos..cut]);
            let line_end = match nl {
                Some(rel) => pos + rel + 1,
                None => cut,
            };
            let is_complete_line = nl.is_some();
            let mut content_end = line_end;
            if content_end > pos && bytes[content_end - 1] == b'\n' {
                content_end -= 1;
            }
            if content_end > pos && bytes[content_end - 1] == b'\r' {
                content_end -= 1;
            }
            let line_no_nl = &full_text[pos..content_end];

            if !in_fence {
                let trimmed = line_no_nl.trim_start();
                let leading = line_no_nl.len().saturating_sub(trimmed.len());
                if leading <= 3
                    && let Some(&fc) = trimmed.as_bytes().first()
                    && matches!(fc, b'`' | b'~')
                {
                    let count = trimmed.bytes().take_while(|&b| b == fc).count();
                    let rest = &trimmed[count..];
                    if count >= 3 && (fc == b'~' || !rest.contains('`')) {
                        in_fence = true;
                        fence_char = fc;
                        fence_len = count;
                        line_start = if is_complete_line { line_end } else { pos };
                        prev_line_has_pipe = false;
                        pos = line_end;
                        continue;
                    }
                }

                // Scan for `$$` block math outside inline code spans
                let lb = line_no_nl.as_bytes();
                let mut i = 0usize;
                let mut in_code_ticks = 0usize;
                while i < lb.len() {
                    if lb[i] == b'\\' && in_code_ticks == 0 && i + 1 < lb.len() {
                        i += 2;
                        continue;
                    }
                    if lb[i] == b'`' {
                        let ticks = lb[i..].iter().take_while(|&&b| b == b'`').count();
                        if in_code_ticks == 0 {
                            in_code_ticks = ticks;
                        } else if ticks == in_code_ticks {
                            in_code_ticks = 0;
                        }
                        i += ticks;
                        continue;
                    }
                    if in_code_ticks == 0 && lb[i] == b'$' && lb.get(i + 1) == Some(&b'$') {
                        if open_block_math.is_some() {
                            open_block_math = None;
                        } else {
                            open_block_math = Some(pos + i);
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                }

                if is_complete_line {
                    prev_line_has_pipe = memchr::memchr(b'|', line_no_nl.as_bytes()).is_some();
                    line_start = line_end;
                } else {
                    line_start = pos;
                }
            } else {
                let trimmed = line_no_nl.trim_start();
                let leading = line_no_nl.len().saturating_sub(trimmed.len());
                if leading <= 3 {
                    let count = trimmed.bytes().take_while(|&b| b == fence_char).count();
                    if count >= fence_len && trimmed[count..].trim().is_empty() {
                        in_fence = false;
                    }
                }
                if is_complete_line {
                    prev_line_has_pipe = false;
                    line_start = line_end;
                } else {
                    line_start = pos;
                }
            }

            pos = line_end;
        }

        // Inside a fenced code block, syntax constructs are literal code — do not snap.
        if in_fence {
            break;
        }

        // 2. Unclosed block math `$$...`
        if let Some(math_start) = open_block_math {
            let has_later_close = full_text
                .get(math_start + 2..)
                .is_some_and(|rest| rest.contains("$$"));
            if has_later_close || cut.saturating_sub(math_start) <= 2048 {
                cut = math_start;
                continue;
            }
        }
        // Cut split right between the two `$` of `$$`
        if cut >= 1 && bytes[cut - 1] == b'$' && bytes.get(cut) == Some(&b'$') {
            cut -= 1;
            continue;
        }

        // Remaining checks operate on the current incomplete line (`line_start..cut`)
        if line_start < cut {
            let cur_line = &full_text[line_start..cut];
            let lb = cur_line.as_bytes();

            // 3. Partial GFM table delimiter row (e.g., `| ---`, `|:---|`, `--- | ---`)
            let only_delim_chars = lb
                .iter()
                .all(|&b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'));
            if only_delim_chars {
                let has_pipe = lb.contains(&b'|');
                let has_dash_or_colon = lb.contains(&b'-') || lb.contains(&b':');
                if has_pipe || (prev_line_has_pipe && has_dash_or_colon) {
                    cut = line_start;
                    continue;
                }
            }

            // 4. Half-typed markdown links `[text](http...` / `![alt](http...` and inline math `$...$`
            let mut i = 0usize;
            let mut in_code_ticks = 0usize;
            let mut open_inline_math: Option<usize> = None;
            let mut snap_target: Option<usize> = None;

            while i < lb.len() {
                if lb[i] == b'\\' && in_code_ticks == 0 && i + 1 < lb.len() {
                    i += 2;
                    continue;
                }
                if lb[i] == b'`' {
                    let ticks = lb[i..].iter().take_while(|&&b| b == b'`').count();
                    if in_code_ticks == 0 {
                        in_code_ticks = ticks;
                    } else if ticks == in_code_ticks {
                        in_code_ticks = 0;
                    }
                    i += ticks;
                    continue;
                }
                if in_code_ticks != 0 {
                    i += 1;
                    continue;
                }

                // Inline math `$ ... $` (skip `$$` handled above)
                if lb[i] == b'$' && lb.get(i + 1) != Some(&b'$') {
                    if open_inline_math.is_some() {
                        open_inline_math = None;
                    } else {
                        let next_b = lb.get(i + 1).copied();
                        let next_full = bytes.get(line_start + i + 1).copied();
                        let not_space = !matches!(next_b.or(next_full), Some(b' ' | b'\t'));
                        let has_closing_on_line = full_text[line_start + i + 1..]
                            .split('\n')
                            .next()
                            .is_some_and(|rest| {
                                let rb = rest.as_bytes();
                                let mut k = 0;
                                while k < rb.len() {
                                    if rb[k] == b'\\' && k + 1 < rb.len() {
                                        k += 2;
                                        continue;
                                    }
                                    if rb[k] == b'$' && rb.get(k + 1) != Some(&b'$') {
                                        return k > 0 && !matches!(rb[k - 1], b' ' | b'\t');
                                    }
                                    k += 1;
                                }
                                false
                            });
                        let looks_like_math_start = matches!(
                            next_b,
                            Some(b'\\') | Some(b'a'..=b'z') | Some(b'A'..=b'Z') | Some(b'(') | Some(b'{')
                        );
                        if not_space && (has_closing_on_line || looks_like_math_start) {
                            open_inline_math = Some(line_start + i);
                        }
                    }
                    i += 1;
                    continue;
                }

                // Markdown link / image `[label](dest...`
                if lb[i] == b'[' || (lb[i] == b'!' && lb.get(i + 1) == Some(&b'[')) {
                    let link_start = line_start + i;
                    let open_bracket = if lb[i] == b'!' { i + 1 } else { i };
                    let mut j = open_bracket + 1;
                    let mut b_depth = 1usize;
                    while j < lb.len() && b_depth > 0 {
                        match lb[j] {
                            b'\\' if j + 1 < lb.len() => j += 2,
                            b'[' => {
                                b_depth += 1;
                                j += 1;
                            }
                            b']' => {
                                b_depth -= 1;
                                j += 1;
                            }
                            _ => j += 1,
                        }
                    }
                    if b_depth == 0 {
                        if j < lb.len() && lb[j] == b'(' {
                            let mut k = j + 1;
                            let mut p_depth = 1usize;
                            while k < lb.len() && p_depth > 0 {
                                match lb[k] {
                                    b'\\' if k + 1 < lb.len() => k += 2,
                                    b'(' => {
                                        p_depth += 1;
                                        k += 1;
                                    }
                                    b')' => {
                                        p_depth -= 1;
                                        k += 1;
                                    }
                                    _ => k += 1,
                                }
                            }
                            if p_depth == 0 {
                                // Complete `[label](dest)` — advance past it
                                i = k;
                                continue;
                            } else {
                                // Unclosed `[label](partial_dest`!
                                snap_target = Some(link_start);
                                break;
                            }
                        } else if j == lb.len() && bytes.get(cut) == Some(&b'(') {
                            // Cut landed right between `]` and `(` of a markdown link!
                            snap_target = Some(link_start);
                            break;
                        }
                    }
                }

                i += 1;
            }

            if let Some(target) = snap_target {
                cut = target;
                continue;
            }
            if let Some(inline_math_pos) = open_inline_math {
                cut = inline_math_pos;
                continue;
            }
        }

        if cut == prev_cut {
            break;
        }
    }

    while cut > 0 && !full_text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

/// Streaming-aware rich markdown parser.
///
/// - When `is_streaming == true`, any **unclosed** `` ```mermaid `` / `` ```diagram `` /
///   `` ```chart `` fence at the tail is held as a plain `RichMarkdownSegment::Code` (never
///   re-running diagram/chart layout on half-written fences per token!), promoting automatically
///   to `Diagram`/`Chart` as soon as the closing fence arrives or streaming ends.
/// - When `cwd` is non-empty, prose segments are autolinked using a cached `AutolinkContext`.
/// - When `show_heading_hashes == true`, visible ATX heading `#` markers are preserved.
pub fn parse_rich_markdown_streaming(
    md: &str,
    cwd: &Path,
    show_heading_hashes: bool,
    is_streaming: bool,
) -> Vec<RichMarkdownSegment> {
    let mut segments: Vec<RichMarkdownSegment> = Vec::new();
    let mut prose_buf = String::new();

    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    let mut fence_info = String::new();
    let mut fence_body = String::new();

    let autolink_ctx = if cwd.as_os_str().is_empty() {
        None
    } else {
        Some(cached_autolink_context_for_cwd(cwd))
    };

    let flush_prose = |prose: &mut String, out: &mut Vec<RichMarkdownSegment>| {
        if !prose.trim().is_empty() {
            let trimmed = prose.trim_matches('\n');
            let linked = if let Some(ctx) = autolink_ctx.as_deref() {
                autolink_agent_markdown(trimmed, ctx)
            } else {
                trimmed.to_string()
            };
            let final_md = if show_heading_hashes {
                inject_visible_heading_hashes_core(&linked)
            } else {
                linked
            };
            out.push(RichMarkdownSegment::Markdown(final_md));
        }
        prose.clear();
    };

    for raw_line in md.split_inclusive('\n') {
        let line_no_nl = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed_start = line_no_nl.trim_start();
        let leading_spaces = line_no_nl.len().saturating_sub(trimmed_start.len());

        if !in_fence {
            if leading_spaces <= 3 {
                let first_byte = trimmed_start.as_bytes().first().copied();
                if matches!(first_byte, Some(b'`') | Some(b'~')) {
                    let ch = first_byte.unwrap() as char;
                    let count = trimmed_start.bytes().take_while(|&b| b == ch as u8).count();
                    let rest = &trimmed_start[count..];
                    // CommonMark: backtick fence info string cannot contain backticks
                    if count >= 3 && (ch == '~' || !rest.contains('`')) {
                        flush_prose(&mut prose_buf, &mut segments);
                        in_fence = true;
                        fence_char = ch;
                        fence_len = count;
                        fence_info = rest.trim().to_string();
                        fence_body.clear();
                        continue;
                    }
                }
            }
            prose_buf.push_str(raw_line);
        } else {
            // Check for closing fence: up to 3 leading spaces, >= fence_len of fence_char, only whitespace after
            let is_close = leading_spaces <= 3 && {
                let count = trimmed_start
                    .bytes()
                    .take_while(|&b| b == fence_char as u8)
                    .count();
                count >= fence_len && trimmed_start[count..].trim().is_empty()
            };
            if is_close {
                let body_clean = fence_body.trim_end_matches(['\r', '\n']);
                segments.push(classify_fenced_block(&fence_info, body_clean, false, false));
                in_fence = false;
                fence_info.clear();
                fence_body.clear();
            } else {
                fence_body.push_str(raw_line);
            }
        }
    }

    if in_fence {
        let body_clean = fence_body.trim_end_matches(['\r', '\n']);
        segments.push(classify_fenced_block(
            &fence_info,
            body_clean,
            true,
            is_streaming,
        ));
    } else {
        flush_prose(&mut prose_buf, &mut segments);
    }

    segments
}

/// Splits assistant markdown into prose (`Markdown`), interactive `Chart`, interactive `Diagram`,
/// and special collapsible `Code` blocks. Handles nested fences and live streaming open fences.
pub fn parse_rich_markdown(markdown: &str) -> Vec<RichMarkdownSegment> {
    parse_rich_markdown_streaming(markdown, Path::new(""), false, false)
}

fn classify_fenced_block(
    info: &str,
    body: &str,
    is_unclosed: bool,
    hold_unclosed_as_code: bool,
) -> RichMarkdownSegment {
    let lang_token = info
        .split(|c: char| c.is_whitespace() || c == '{' || c == ':')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    // 1. Explicit chart fences
    if matches!(
        lang_token.as_str(),
        "chart" | "termemu-chart" | "plot" | "chartjs" | "vega" | "vega-lite"
    ) {
        if is_unclosed {
            if hold_unclosed_as_code {
                return RichMarkdownSegment::Code(CodeBlockSpec::from_fence(info, body, true));
            }
            return RichMarkdownSegment::Chart(ChartBlock::Streaming {
                title_hint: peek_json_string_field(body, "title"),
                kind_hint: peek_json_string_field(body, "type")
                    .or_else(|| peek_json_string_field(body, "kind"))
                    .and_then(|s| ChartKind::parse(&s)),
            });
        }
        return match parse_chart_spec(body) {
            Ok(spec) => RichMarkdownSegment::Chart(ChartBlock::Ready {
                spec,
                raw: body.to_string(),
            }),
            Err(error) => RichMarkdownSegment::Chart(ChartBlock::Invalid {
                raw: body.to_string(),
                error,
            }),
        };
    }

    // 2. Explicit diagram / mermaid fences
    if matches!(
        lang_token.as_str(),
        "mermaid" | "diagram" | "flowchart" | "sequence" | "sequencediagram" | "graph"
    ) {
        if is_unclosed {
            if hold_unclosed_as_code {
                return RichMarkdownSegment::Code(CodeBlockSpec::from_fence(info, body, true));
            }
            let hint = if body.to_ascii_lowercase().contains("sequencediagram")
                || lang_token == "sequence"
                || lang_token == "sequencediagram"
            {
                DiagramKind::Sequence
            } else {
                DiagramKind::Flowchart
            };
            return RichMarkdownSegment::Diagram(DiagramBlock::Streaming { kind_hint: hint });
        }
        let body_to_parse = if lang_token == "flowchart"
            && !body.trim_start().to_ascii_lowercase().starts_with("flowchart")
            && !body.trim_start().to_ascii_lowercase().starts_with("graph")
        {
            format!("flowchart TD\n{body}")
        } else if matches!(lang_token.as_str(), "sequence" | "sequencediagram")
            && !body
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("sequencediagram")
        {
            format!("sequenceDiagram\n{body}")
        } else {
            body.to_string()
        };
        return match parse_diagram_spec(&body_to_parse) {
            Ok(spec) => RichMarkdownSegment::Diagram(DiagramBlock::Ready {
                spec,
                raw: body.to_string(),
            }),
            Err(error) => RichMarkdownSegment::Diagram(DiagramBlock::Invalid {
                raw: body.to_string(),
                error,
            }),
        };
    }

    // 3. Auto-detect JSON blocks that are explicitly formatted as a ChartSpec
    if lang_token == "json" && !is_unclosed && looks_like_chart_json(body) {
        if let Ok(spec) = parse_chart_spec(body) {
            return RichMarkdownSegment::Chart(ChartBlock::Ready {
                spec,
                raw: body.to_string(),
            });
        }
    }

    // 4. All other fenced code blocks render as special collapsible code/script cards
    RichMarkdownSegment::Code(CodeBlockSpec::from_fence(info, body, is_unclosed))
}

fn looks_like_chart_json(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return false;
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    let Some(obj) = val.as_object() else {
        return false;
    };
    let has_chart_type = obj
        .get("type")
        .or_else(|| obj.get("chartType"))
        .or_else(|| obj.get("kind"))
        .and_then(Value::as_str)
        .and_then(ChartKind::parse)
        .is_some();
    has_chart_type
        && (obj.contains_key("data")
            || obj.contains_key("series")
            || obj.contains_key("links"))
}

fn peek_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = raw.find(&needle)?;
    let after = raw[idx + needle.len()..].trim_start();
    let after = after.strip_prefix(':')?.trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    let val = after[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

// ── Chart Specifications ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChartKind {
    Bar,
    HorizontalBar,
    Line,
    Area,
    Pie,
    Donut,
    Radar,
    Sankey,
}

impl ChartKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bar" | "bars" | "column" | "histogram" => Some(Self::Bar),
            "horizontal-bar" | "horizontal_bar" | "hbar" | "bar-horizontal" | "horizontalbar" => {
                Some(Self::HorizontalBar)
            }
            "line" | "lines" | "sparkline" | "timeseries" | "time-series" => Some(Self::Line),
            "area" | "areas" | "stacked-area" | "stacked_area" => Some(Self::Area),
            "pie" => Some(Self::Pie),
            "donut" | "doughnut" | "ring" => Some(Self::Donut),
            "radar" | "spider" => Some(Self::Radar),
            "sankey" | "flow" => Some(Self::Sankey),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::HorizontalBar => "Horizontal Bar",
            Self::Line => "Line",
            Self::Area => "Area",
            Self::Pie => "Pie",
            Self::Donut => "Donut",
            Self::Radar => "Radar",
            Self::Sankey => "Sankey",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Bar => "Bar",
            Self::HorizontalBar => "H-Bar",
            Self::Line => "Line",
            Self::Area => "Area",
            Self::Pie => "Pie",
            Self::Donut => "Donut",
            Self::Radar => "Radar",
            Self::Sankey => "Sankey",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartSeries {
    pub name: String,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartSankeyNode {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartSankeyLink {
    pub source: usize,
    pub target: usize,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChartSpec {
    pub kind: ChartKind,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub unit: Option<String>,
    pub x_label: Option<String>,
    pub y_label: Option<String>,
    pub labels: Vec<String>,
    pub series: Vec<ChartSeries>,
    pub sankey_nodes: Vec<ChartSankeyNode>,
    pub sankey_links: Vec<ChartSankeyLink>,
}

impl ChartSpec {
    pub fn format_value(&self, v: f64) -> String {
        let base = format_compact_number(v);
        match self.unit.as_deref().map(str::trim) {
            Some(u) if !u.is_empty() => {
                if u == "$" || u == "€" || u == "£" {
                    format!("{u}{base}")
                } else if u == "%" {
                    format!("{base}%")
                } else {
                    format!("{base} {u}")
                }
            }
            _ => base,
        }
    }

    pub fn compatible_kinds(&self) -> Vec<ChartKind> {
        if self.kind == ChartKind::Sankey || !self.sankey_links.is_empty() {
            return vec![ChartKind::Sankey];
        }
        if self.series.len() <= 1 {
            let mut kinds = vec![
                ChartKind::Bar,
                ChartKind::HorizontalBar,
                ChartKind::Line,
                ChartKind::Area,
            ];
            let all_non_neg = self
                .series
                .first()
                .is_some_and(|s| s.values.iter().all(|&v| v >= 0.0) && s.values.iter().sum::<f64>() > 0.0);
            if all_non_neg && self.labels.len() >= 2 && self.labels.len() <= 12 {
                kinds.push(ChartKind::Pie);
                kinds.push(ChartKind::Donut);
            }
            if self.labels.len() >= 3 && self.labels.len() <= 10 {
                kinds.push(ChartKind::Radar);
            }
            if !kinds.contains(&self.kind) {
                kinds.insert(0, self.kind);
            }
            kinds
        } else {
            let mut kinds = vec![ChartKind::Area, ChartKind::Line, ChartKind::Bar];
            if self.labels.len() >= 3 && self.labels.len() <= 10 {
                kinds.push(ChartKind::Radar);
            }
            if !kinds.contains(&self.kind) {
                kinds.insert(0, self.kind);
            }
            kinds
        }
    }

    pub fn to_csv(&self) -> String {
        if self.kind == ChartKind::Sankey && !self.sankey_links.is_empty() {
            let mut out = String::from("source,target,value\n");
            for link in &self.sankey_links {
                let s = self
                    .sankey_nodes
                    .get(link.source)
                    .map(|n| n.label.as_str())
                    .unwrap_or("");
                let t = self
                    .sankey_nodes
                    .get(link.target)
                    .map(|n| n.label.as_str())
                    .unwrap_or("");
                out.push_str(&format!("{},{},{}\n", csv_escape(s), csv_escape(t), link.value));
            }
            return out;
        }
        let mut out = String::new();
        let x_hdr = self.x_label.as_deref().unwrap_or("label");
        out.push_str(&csv_escape(x_hdr));
        for s in &self.series {
            out.push(',');
            out.push_str(&csv_escape(&s.name));
        }
        out.push('\n');
        for (i, lbl) in self.labels.iter().enumerate() {
            out.push_str(&csv_escape(lbl));
            for s in &self.series {
                out.push(',');
                let v = s.values.get(i).copied().unwrap_or(0.0);
                out.push_str(&v.to_string());
            }
            out.push('\n');
        }
        out
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn format_compact_number(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let abs = v.abs();
    if abs >= 1_000_000_000.0 {
        format!("{:.1}B", v / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if abs >= 10_000.0 {
        format!("{:.1}k", v / 1_000.0)
    } else if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else if abs >= 100.0 {
        format!("{v:.1}")
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Parses a JSON chart specification into [`ChartSpec`]. Accepts multiple natural JSON shapes.
pub fn parse_chart_spec(raw: &str) -> Result<ChartSpec, String> {
    let val: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("Invalid JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Chart spec must be a JSON object".to_string())?;

    let kind_str = obj
        .get("type")
        .or_else(|| obj.get("chartType"))
        .or_else(|| obj.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("bar");
    let kind = ChartKind::parse(kind_str)
        .ok_or_else(|| format!("Unsupported chart type `{kind_str}`"))?;

    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let subtitle = obj
        .get("subtitle")
        .or_else(|| obj.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let unit = obj
        .get("unit")
        .or_else(|| obj.get("yUnit"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let x_label = obj
        .get("xLabel")
        .or_else(|| obj.get("x_label"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let y_label = obj
        .get("yLabel")
        .or_else(|| obj.get("y_label"))
        .and_then(Value::as_str)
        .map(str::to_string);

    // Sankey flow chart
    if kind == ChartKind::Sankey {
        let mut nodes: Vec<ChartSankeyNode> = Vec::new();
        let mut id_to_idx: HashMap<String, usize> = HashMap::new();
        if let Some(arr) = obj.get("nodes").and_then(Value::as_array) {
            for item in arr {
                let (id, label) = if let Some(s) = item.as_str() {
                    (s.to_string(), s.to_string())
                } else if let Some(no) = item.as_object() {
                    let id = no
                        .get("id")
                        .or_else(|| no.get("name"))
                        .or_else(|| no.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let label = no
                        .get("label")
                        .or_else(|| no.get("name"))
                        .or_else(|| no.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    (id, label)
                } else {
                    continue;
                };
                if !id.is_empty() && !id_to_idx.contains_key(&id) {
                    id_to_idx.insert(id.clone(), nodes.len());
                    nodes.push(ChartSankeyNode { id, label });
                }
            }
        }
        let mut links: Vec<ChartSankeyLink> = Vec::new();
        let raw_links = obj
            .get("links")
            .or_else(|| obj.get("edges"))
            .or_else(|| obj.get("data"))
            .and_then(Value::as_array)
            .ok_or_else(|| "Sankey chart requires `links` array".to_string())?;
        let mut resolve_node = |v: &Value| -> Option<usize> {
            if let Some(idx) = v.as_u64() {
                let i = idx as usize;
                if i < nodes.len() {
                    return Some(i);
                }
            }
            if let Some(name) = v.as_str() {
                if let Some(&idx) = id_to_idx.get(name) {
                    return Some(idx);
                }
                let idx = nodes.len();
                id_to_idx.insert(name.to_string(), idx);
                nodes.push(ChartSankeyNode {
                    id: name.to_string(),
                    label: name.to_string(),
                });
                return Some(idx);
            }
            None
        };
        for l in raw_links {
            let Some(lo) = l.as_object() else { continue };
            let src = lo.get("source").or_else(|| lo.get("from")).and_then(&mut resolve_node);
            let dst = lo.get("target").or_else(|| lo.get("to")).and_then(&mut resolve_node);
            let value = lo
                .get("value")
                .or_else(|| lo.get("weight"))
                .and_then(value_as_f64)
                .unwrap_or(1.0);
            if let (Some(source), Some(target)) = (src, dst) {
                if source != target && value > 0.0 {
                    links.push(ChartSankeyLink {
                        source,
                        target,
                        value,
                    });
                }
            }
        }
        if nodes.is_empty() || links.is_empty() {
            return Err("Sankey chart has no valid nodes/links".to_string());
        }
        return Ok(ChartSpec {
            kind,
            title,
            subtitle,
            unit,
            x_label,
            y_label,
            labels: Vec::new(),
            series: Vec::new(),
            sankey_nodes: nodes,
            sankey_links: links,
        });
    }

    // Shape A: Chart.js style `{ data: { labels: [...], datasets: [{ label, data: [...] }] } }`
    if let Some(data_obj) = obj.get("data").and_then(Value::as_object) {
        if let (Some(lbls), Some(datasets)) = (
            data_obj.get("labels").and_then(Value::as_array),
            data_obj.get("datasets").and_then(Value::as_array),
        ) {
            let labels: Vec<String> = lbls.iter().map(value_to_label).collect();
            let mut series = Vec::new();
            for (i, ds) in datasets.iter().enumerate() {
                let Some(dso) = ds.as_object() else { continue };
                let name = dso
                    .get("label")
                    .or_else(|| dso.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Series {}", i + 1));
                let values: Vec<f64> = dso
                    .get("data")
                    .or_else(|| dso.get("values"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(|v| value_as_f64(v).unwrap_or(0.0)).collect())
                    .unwrap_or_default();
                if !values.is_empty() {
                    series.push(ChartSeries { name, values });
                }
            }
            if !labels.is_empty() && !series.is_empty() {
                return Ok(normalize_series_lengths(ChartSpec {
                    kind,
                    title,
                    subtitle,
                    unit,
                    x_label,
                    y_label,
                    labels,
                    series,
                    sankey_nodes: Vec::new(),
                    sankey_links: Vec::new(),
                }));
            }
        }
    }

    // Shape B: `{ labels: [...], series: [{ name, values: [...] }] }` (or `datasets`)
    if let Some(lbl_arr) = obj.get("labels").and_then(Value::as_array) {
        let labels: Vec<String> = lbl_arr.iter().map(value_to_label).collect();
        if let Some(series_arr) = obj
            .get("series")
            .or_else(|| obj.get("datasets"))
            .and_then(Value::as_array)
        {
            let mut series = Vec::new();
            for (i, item) in series_arr.iter().enumerate() {
                if let Some(so) = item.as_object() {
                    let name = so
                        .get("name")
                        .or_else(|| so.get("label"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("Series {}", i + 1));
                    let values: Vec<f64> = so
                        .get("values")
                        .or_else(|| so.get("data"))
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().map(|v| value_as_f64(v).unwrap_or(0.0)).collect())
                        .unwrap_or_default();
                    if !values.is_empty() {
                        series.push(ChartSeries { name, values });
                    }
                }
            }
            if !labels.is_empty() && !series.is_empty() {
                return Ok(normalize_series_lengths(ChartSpec {
                    kind,
                    title,
                    subtitle,
                    unit,
                    x_label,
                    y_label,
                    labels,
                    series,
                    sankey_nodes: Vec::new(),
                    sankey_links: Vec::new(),
                }));
            }
        }
        // `{ labels: [...], values: [...] }`
        if let Some(vals) = obj.get("values").and_then(Value::as_array) {
            let values: Vec<f64> = vals.iter().map(|v| value_as_f64(v).unwrap_or(0.0)).collect();
            if !labels.is_empty() && !values.is_empty() {
                let name = y_label
                    .clone()
                    .or_else(|| title.clone())
                    .unwrap_or_else(|| "Value".to_string());
                return Ok(normalize_series_lengths(ChartSpec {
                    kind,
                    title,
                    subtitle,
                    unit,
                    x_label,
                    y_label,
                    labels,
                    series: vec![ChartSeries { name, values }],
                    sankey_nodes: Vec::new(),
                    sankey_links: Vec::new(),
                }));
            }
        }
    }

    // Shape C: `{ data: [{ label: "A", value: 10 }, ...] }` or tabular multi-series rows
    if let Some(data_arr) = obj.get("data").and_then(Value::as_array) {
        if data_arr.is_empty() {
            return Err("Chart `data` array is empty".to_string());
        }
        let explicit_x = obj
            .get("xKey")
            .or_else(|| obj.get("x_key"))
            .or_else(|| obj.get("labelKey"))
            .and_then(Value::as_str);
        let explicit_series: Vec<String> = obj
            .get("series")
            .or_else(|| obj.get("yKeys"))
            .or_else(|| obj.get("y_keys"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        // Determine x-axis key and numeric value keys from the first object row
        let first_obj = data_arr
            .iter()
            .find_map(Value::as_object)
            .ok_or_else(|| "Chart `data` rows must be JSON objects".to_string())?;

        let x_key = explicit_x
            .map(str::to_string)
            .or_else(|| {
                [
                    "label", "name", "x", "category", "date", "month", "day", "time", "key",
                    "axis", "metric", "file", "module", "crate", "author", "language",
                ]
                .iter()
                .find(|&&k| first_obj.contains_key(k))
                .map(|s| (*s).to_string())
            })
            .or_else(|| {
                first_obj
                    .iter()
                    .find(|(_, v)| v.is_string())
                    .map(|(k, _)| k.clone())
            })
            .unwrap_or_else(|| "label".to_string());

        let y_keys: Vec<String> = if !explicit_series.is_empty() {
            explicit_series
        } else {
            let mut keys: Vec<String> = first_obj
                .iter()
                .filter(|(k, v)| k.as_str() != x_key.as_str() && value_as_f64(v).is_some())
                .map(|(k, _)| k.clone())
                .collect();
            if keys.is_empty() {
                if let Some(k) = ["value", "y", "count", "total", "amount", "lines", "score"]
                    .iter()
                    .find(|&&k| first_obj.contains_key(k))
                {
                    keys.push((*k).to_string());
                }
            }
            keys
        };

        if y_keys.is_empty() {
            return Err("No numeric series columns found in `data`".to_string());
        }

        let mut labels = Vec::with_capacity(data_arr.len());
        let mut series: Vec<ChartSeries> = y_keys
            .iter()
            .map(|k| ChartSeries {
                name: if y_keys.len() == 1 && (k == "value" || k == "y") {
                    y_label
                        .clone()
                        .or_else(|| title.clone())
                        .unwrap_or_else(|| "Value".to_string())
                } else {
                    prettify_key(k)
                },
                values: Vec::with_capacity(data_arr.len()),
            })
            .collect();

        for (row_idx, row) in data_arr.iter().enumerate() {
            let Some(ro) = row.as_object() else { continue };
            let lbl = ro
                .get(&x_key)
                .map(value_to_label)
                .unwrap_or_else(|| format!("#{}", row_idx + 1));
            labels.push(lbl);
            for (si, yk) in y_keys.iter().enumerate() {
                let v = ro.get(yk).and_then(value_as_f64).unwrap_or(0.0);
                series[si].values.push(v);
            }
        }

        if !labels.is_empty() && !series.is_empty() {
            return Ok(normalize_series_lengths(ChartSpec {
                kind,
                title,
                subtitle,
                unit,
                x_label,
                y_label,
                labels,
                series,
                sankey_nodes: Vec::new(),
                sankey_links: Vec::new(),
            }));
        }
    }

    Err("Chart spec must include `data`, `labels`+`series`, or `nodes`+`links`".to_string())
}

/// Checks if a script's stdout emitted a fenced `chart` block or a standalone JSON chart spec.
pub fn extract_chart_from_output(output: &str) -> Option<ChartSpec> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    if looks_like_chart_json(trimmed) {
        if let Ok(spec) = parse_chart_spec(trimmed) {
            return Some(spec);
        }
    }
    if !trimmed.contains("```") {
        return None;
    }
    for seg in parse_rich_markdown(trimmed) {
        if let RichMarkdownSegment::Chart(ChartBlock::Ready { spec, .. }) = seg {
            return Some(spec);
        }
    }
    None
}

fn normalize_series_lengths(mut spec: ChartSpec) -> ChartSpec {
    let len = spec.labels.len();
    for s in &mut spec.series {
        if s.values.len() < len {
            s.values.resize(len, 0.0);
        } else if s.values.len() > len {
            s.values.truncate(len);
        }
    }
    spec
}

fn value_as_f64(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        Some(n)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<f64>().ok()
    } else {
        None
    }
}

fn value_to_label(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn prettify_key(key: &str) -> String {
    let spaced = key.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => key.to_string(),
    }
}

// ── Diagram Specifications & Layout Engine ────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramKind {
    Flowchart,
    Sequence,
}

impl DiagramKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Flowchart => "Flowchart",
            Self::Sequence => "Sequence",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramDirection {
    TopDown,
    LeftRight,
    BottomUp,
    RightLeft,
}

impl DiagramDirection {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::TopDown => "TD",
            Self::LeftRight => "LR",
            Self::BottomUp => "BT",
            Self::RightLeft => "RL",
        }
    }

    pub fn toggled_axis(self) -> Self {
        match self {
            Self::TopDown | Self::BottomUp => Self::LeftRight,
            Self::LeftRight | Self::RightLeft => Self::TopDown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramNodeShape {
    Rect,
    Rounded,
    Stadium,
    Diamond,
    Database,
    Circle,
    Subroutine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramEdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    pub shape: DiagramNodeShape,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub style: DiagramEdgeStyle,
    pub bidirectional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramGroup {
    pub id: String,
    pub label: String,
    pub node_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceParticipant {
    pub id: String,
    pub label: String,
    pub is_actor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceMessage {
    pub from_idx: usize,
    pub to_idx: usize,
    pub label: String,
    pub dashed: bool,
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceNote {
    pub step_idx: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiagramSpec {
    Flowchart {
        title: Option<String>,
        direction: DiagramDirection,
        nodes: Vec<DiagramNode>,
        edges: Vec<DiagramEdge>,
        groups: Vec<DiagramGroup>,
    },
    Sequence {
        title: Option<String>,
        participants: Vec<SequenceParticipant>,
        messages: Vec<SequenceMessage>,
        notes: Vec<SequenceNote>,
    },
}

impl DiagramSpec {
    pub fn kind(&self) -> DiagramKind {
        match self {
            Self::Flowchart { .. } => DiagramKind::Flowchart,
            Self::Sequence { .. } => DiagramKind::Sequence,
        }
    }

    pub fn title(&self) -> Option<&str> {
        match self {
            Self::Flowchart { title, .. } | Self::Sequence { title, .. } => title.as_deref(),
        }
    }

    pub fn summary_badge(&self) -> String {
        match self {
            Self::Flowchart { nodes, edges, .. } => {
                format!("{} nodes · {} edges", nodes.len(), edges.len())
            }
            Self::Sequence {
                participants,
                messages,
                ..
            } => format!(
                "{} actors · {} steps",
                participants.len(),
                messages.len()
            ),
        }
    }
}

/// Parses Mermaid (`flowchart`, `graph`, `sequenceDiagram`) or JSON diagram specs.
pub fn parse_diagram_spec(raw: &str) -> Result<DiagramSpec, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty diagram".to_string());
    }
    if trimmed.starts_with('{') {
        return parse_json_diagram(trimmed);
    }

    let first_meaningful = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .unwrap_or("");
    let lower_first = first_meaningful.to_ascii_lowercase();

    if lower_first.starts_with("sequencediagram") {
        parse_mermaid_sequence(trimmed)
    } else if lower_first.starts_with("flowchart") || lower_first.starts_with("graph") {
        parse_mermaid_flowchart(trimmed)
    } else if trimmed.contains("->>") || trimmed.contains("-->>") {
        parse_mermaid_sequence(trimmed)
    } else if trimmed.contains("-->") || trimmed.contains("-.->") || trimmed.contains("==>") {
        parse_mermaid_flowchart(&format!("flowchart TD\n{trimmed}"))
    } else {
        Err("Unsupported diagram syntax (expected Mermaid flowchart, sequenceDiagram, or JSON diagram)".to_string())
    }
}

fn parse_json_diagram(raw: &str) -> Result<DiagramSpec, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("Invalid diagram JSON: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "Diagram JSON must be an object".to_string())?;
    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let dir = match obj
        .get("direction")
        .and_then(Value::as_str)
        .unwrap_or("LR")
        .to_ascii_uppercase()
        .as_str()
    {
        "LR" => DiagramDirection::LeftRight,
        "RL" => DiagramDirection::RightLeft,
        "BT" | "BU" => DiagramDirection::BottomUp,
        _ => DiagramDirection::TopDown,
    };

    let mut nodes = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(arr) = obj.get("nodes").and_then(Value::as_array) {
        for item in arr {
            let Some(no) = item.as_object() else { continue };
            let id = no
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            let label = no
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let shape = match no
                .get("shape")
                .and_then(Value::as_str)
                .unwrap_or("rounded")
                .to_ascii_lowercase()
                .as_str()
            {
                "rect" | "box" => DiagramNodeShape::Rect,
                "stadium" | "pill" => DiagramNodeShape::Stadium,
                "diamond" | "decision" => DiagramNodeShape::Diamond,
                "database" | "db" | "cylinder" => DiagramNodeShape::Database,
                "circle" => DiagramNodeShape::Circle,
                "subroutine" => DiagramNodeShape::Subroutine,
                _ => DiagramNodeShape::Rounded,
            };
            let group = no
                .get("group")
                .and_then(Value::as_str)
                .map(str::to_string);
            nodes.push(DiagramNode {
                id,
                label,
                shape,
                group,
            });
        }
    }

    let mut edges = Vec::new();
    if let Some(arr) = obj.get("edges").and_then(Value::as_array) {
        for item in arr {
            let Some(eo) = item.as_object() else { continue };
            let from = eo
                .get("from")
                .or_else(|| eo.get("source"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let to = eo
                .get("to")
                .or_else(|| eo.get("target"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if from.is_empty() || to.is_empty() {
                continue;
            }
            for endpoint in [&from, &to] {
                if seen.insert(endpoint.clone()) {
                    nodes.push(DiagramNode {
                        id: endpoint.clone(),
                        label: endpoint.clone(),
                        shape: DiagramNodeShape::Rounded,
                        group: None,
                    });
                }
            }
            let label = eo
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let style = match eo
                .get("style")
                .and_then(Value::as_str)
                .unwrap_or("solid")
                .to_ascii_lowercase()
                .as_str()
            {
                "dashed" | "dotted" => DiagramEdgeStyle::Dashed,
                "thick" | "bold" => DiagramEdgeStyle::Thick,
                _ => DiagramEdgeStyle::Solid,
            };
            let bidirectional = eo
                .get("bidirectional")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            edges.push(DiagramEdge {
                from,
                to,
                label,
                style,
                bidirectional,
            });
        }
    }

    let mut groups: Vec<DiagramGroup> = Vec::new();
    let mut group_map: HashMap<String, usize> = HashMap::new();
    for node in &nodes {
        if let Some(g) = &node.group {
            let idx = *group_map.entry(g.clone()).or_insert_with(|| {
                let i = groups.len();
                groups.push(DiagramGroup {
                    id: g.clone(),
                    label: g.clone(),
                    node_ids: Vec::new(),
                });
                i
            });
            groups[idx].node_ids.push(node.id.clone());
        }
    }

    if nodes.is_empty() {
        return Err("Diagram JSON contains no nodes".to_string());
    }

    Ok(DiagramSpec::Flowchart {
        title,
        direction: dir,
        nodes,
        edges,
        groups,
    })
}

fn parse_mermaid_flowchart(raw: &str) -> Result<DiagramSpec, String> {
    let mut direction = DiagramDirection::TopDown;
    let mut title: Option<String> = None;
    let mut nodes: Vec<DiagramNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<DiagramEdge> = Vec::new();
    let mut groups: Vec<DiagramGroup> = Vec::new();
    let mut group_stack: Vec<usize> = Vec::new();

    let upsert_node = |nodes: &mut Vec<DiagramNode>,
                       node_index: &mut HashMap<String, usize>,
                       groups: &mut Vec<DiagramGroup>,
                       group_stack: &[usize],
                       parsed: ParsedNodeToken|
     -> String {
        let cur_group = group_stack.last().map(|&gi| groups[gi].id.clone());
        if let Some(&idx) = node_index.get(&parsed.id) {
            if parsed.explicit_label {
                nodes[idx].label = parsed.label;
                nodes[idx].shape = parsed.shape;
            }
            if nodes[idx].group.is_none()
                && let Some(gid) = cur_group
            {
                nodes[idx].group = Some(gid);
                if let Some(&gi) = group_stack.last()
                    && !groups[gi].node_ids.contains(&parsed.id)
                {
                    groups[gi].node_ids.push(parsed.id.clone());
                }
            }
        } else {
            let idx = nodes.len();
            node_index.insert(parsed.id.clone(), idx);
            if let Some(&gi) = group_stack.last() {
                groups[gi].node_ids.push(parsed.id.clone());
            }
            nodes.push(DiagramNode {
                id: parsed.id.clone(),
                label: parsed.label,
                shape: parsed.shape,
                group: cur_group,
            });
        }
        parsed.id
    };

    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("flowchart")
            .or_else(|| lower.strip_prefix("graph"))
        {
            let dir_tok = rest.split_whitespace().next().unwrap_or("td");
            direction = match dir_tok {
                "lr" => DiagramDirection::LeftRight,
                "rl" => DiagramDirection::RightLeft,
                "bt" | "bu" => DiagramDirection::BottomUp,
                _ => DiagramDirection::TopDown,
            };
            continue;
        }
        if lower.starts_with("title ") || lower.starts_with("title:") {
            let t = line[5..].trim_start_matches(':').trim();
            if !t.is_empty() {
                title = Some(t.to_string());
            }
            continue;
        }
        if lower.starts_with("classdef ")
            || lower.starts_with("class ")
            || lower.starts_with("style ")
            || lower.starts_with("linkstyle ")
            || lower.starts_with("click ")
            || lower.starts_with("direction ")
        {
            continue;
        }
        if lower.starts_with("subgraph ") || lower == "subgraph" {
            let rest = line[8..].trim();
            let (gid, glabel) = parse_subgraph_header(rest, groups.len());
            let gi = groups.len();
            groups.push(DiagramGroup {
                id: gid,
                label: glabel,
                node_ids: Vec::new(),
            });
            group_stack.push(gi);
            continue;
        }
        if lower == "end" {
            group_stack.pop();
            continue;
        }

        // Handle semicolon-separated statements on one line
        for stmt in line.split(';') {
            let stmt = stmt.trim();
            if stmt.is_empty() {
                continue;
            }
            let chain = split_edge_chain(stmt);
            if chain.edges.is_empty() {
                // Standalone node declaration(s)
                for tok in split_ampersand_outside_brackets(stmt) {
                    if let Some(parsed) = parse_node_token(tok) {
                        upsert_node(&mut nodes, &mut node_index, &mut groups, &group_stack, parsed);
                    }
                }
            } else {
                // `chain.segments` has N+1 groups of `&`-separated node tokens, `chain.edges` has N edges
                let mut prev_ids: Vec<String> = Vec::new();
                for tok in split_ampersand_outside_brackets(&chain.segments[0]) {
                    if let Some(parsed) = parse_node_token(tok) {
                        prev_ids.push(upsert_node(
                            &mut nodes,
                            &mut node_index,
                            &mut groups,
                            &group_stack,
                            parsed,
                        ));
                    }
                }
                for (ei, edge_op) in chain.edges.into_iter().enumerate() {
                    let mut next_ids: Vec<String> = Vec::new();
                    for tok in split_ampersand_outside_brackets(&chain.segments[ei + 1]) {
                        if let Some(parsed) = parse_node_token(tok) {
                            next_ids.push(upsert_node(
                                &mut nodes,
                                &mut node_index,
                                &mut groups,
                                &group_stack,
                                parsed,
                            ));
                        }
                    }
                    for src in &prev_ids {
                        for dst in &next_ids {
                            edges.push(DiagramEdge {
                                from: src.clone(),
                                to: dst.clone(),
                                label: edge_op.label.clone(),
                                style: edge_op.style,
                                bidirectional: edge_op.bidirectional,
                            });
                        }
                    }
                    prev_ids = next_ids;
                }
            }
        }
    }

    if nodes.is_empty() {
        return Err("Flowchart contains no nodes".to_string());
    }

    Ok(DiagramSpec::Flowchart {
        title,
        direction,
        nodes,
        edges,
        groups,
    })
}

fn parse_subgraph_header(rest: &str, idx: usize) -> (String, String) {
    let r = rest.trim();
    if r.is_empty() {
        let id = format!("group_{idx}");
        return (id.clone(), id);
    }
    if let Some((id_part, bracket_part)) = r.split_once('[') {
        let id = id_part.trim();
        let label = bracket_part
            .trim_end_matches(']')
            .trim()
            .trim_matches('"')
            .to_string();
        if !id.is_empty() && !label.is_empty() {
            return (id.to_string(), label);
        }
    }
    let clean = r.trim_matches('"').to_string();
    (clean.clone(), clean)
}

#[derive(Debug, Clone)]
struct ParsedNodeToken {
    id: String,
    label: String,
    shape: DiagramNodeShape,
    explicit_label: bool,
}

fn parse_node_token(raw: &str) -> Option<ParsedNodeToken> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Strip trailing `:::className`
    let s = s.split(":::").next().unwrap_or(s).trim();
    if s.is_empty() {
        return None;
    }

    // Find first shape opener `[` `(` `{`
    let open_pos = s.find(['[', '(', '{']);
    let Some(pos) = open_pos else {
        let id = s.trim_matches('"').to_string();
        if id.is_empty() {
            return None;
        }
        return Some(ParsedNodeToken {
            label: id.clone(),
            id,
            shape: DiagramNodeShape::Rounded,
            explicit_label: false,
        });
    };

    let id = s[..pos].trim().to_string();
    if id.is_empty() {
        return None;
    }
    let shape_part = s[pos..].trim();
    let (shape, inner) = if let Some(inner) = shape_part
        .strip_prefix("([")
        .and_then(|x| x.strip_suffix("])"))
    {
        (DiagramNodeShape::Stadium, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix("[(")
        .and_then(|x| x.strip_suffix(")]"))
    {
        (DiagramNodeShape::Database, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix("((")
        .and_then(|x| x.strip_suffix("))"))
    {
        (DiagramNodeShape::Circle, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix("[[")
        .and_then(|x| x.strip_suffix("]]"))
    {
        (DiagramNodeShape::Subroutine, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
    {
        (DiagramNodeShape::Rect, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
    {
        (DiagramNodeShape::Rounded, inner)
    } else if let Some(inner) = shape_part
        .strip_prefix('{')
        .and_then(|x| x.strip_suffix('}'))
    {
        (DiagramNodeShape::Diamond, inner.trim_matches(|c| c == '{' || c == '}'))
    } else {
        (DiagramNodeShape::Rect, shape_part.trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | '{' | '}')))
    };

    let label = inner
        .trim()
        .trim_matches('"')
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("\\n", "\n");
    let label = if label.is_empty() { id.clone() } else { label };
    Some(ParsedNodeToken {
        id,
        label,
        shape,
        explicit_label: true,
    })
}

fn split_ampersand_outside_brackets(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_quotes = false;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '[' | '(' | '{' if !in_quotes => depth += 1,
            ']' | ')' | '}' if !in_quotes => depth = (depth - 1).max(0),
            '&' if !in_quotes && depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

#[derive(Debug)]
struct EdgeOp {
    label: Option<String>,
    style: DiagramEdgeStyle,
    bidirectional: bool,
}

struct EdgeChain {
    segments: Vec<String>,
    edges: Vec<EdgeOp>,
}

fn split_edge_chain(stmt: &str) -> EdgeChain {
    let bytes = stmt.as_bytes();
    let len = bytes.len();
    let mut segments = Vec::new();
    let mut edges = Vec::new();
    let mut seg_start = 0usize;
    let mut depth = 0i32;
    let mut in_quotes = false;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            match b {
                b'[' | b'(' | b'{' => {
                    depth += 1;
                    i += 1;
                    continue;
                }
                b']' | b')' | b'}' => {
                    depth = (depth - 1).max(0);
                    i += 1;
                    continue;
                }
                _ => {}
            }
            if depth == 0 {
                if let Some((op_len, edge_op)) = match_edge_operator(&stmt[i..]) {
                    let left = stmt[seg_start..i].trim();
                    if !left.is_empty() {
                        segments.push(left.to_string());
                        edges.push(edge_op);
                        i += op_len;
                        seg_start = i;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    let tail = stmt[seg_start..].trim();
    if !tail.is_empty() {
        segments.push(tail.to_string());
    }
    if segments.len() <= edges.len() {
        // Malformed trailing operator; degrade gracefully
        edges.truncate(segments.len().saturating_sub(1));
    }
    EdgeChain { segments, edges }
}

fn match_edge_operator(s: &str) -> Option<(usize, EdgeOp)> {
    // 1. Inline label form `-- label -->` or `-. label .->` or `== label ==>`
    if let Some(rest) = s.strip_prefix("-- ") {
        if let Some(end_idx) = rest.find("-->") {
            let lbl = rest[..end_idx].trim();
            if !lbl.is_empty() && !lbl.contains('\n') && lbl.len() <= 48 {
                return Some((
                    3 + end_idx + 3,
                    EdgeOp {
                        label: Some(lbl.trim_matches('"').to_string()),
                        style: DiagramEdgeStyle::Solid,
                        bidirectional: false,
                    },
                ));
            }
        }
    }
    if let Some(rest) = s.strip_prefix("-. ") {
        if let Some(end_idx) = rest.find(".->") {
            let lbl = rest[..end_idx].trim();
            if !lbl.is_empty() && lbl.len() <= 48 {
                return Some((
                    3 + end_idx + 3,
                    EdgeOp {
                        label: Some(lbl.trim_matches('"').to_string()),
                        style: DiagramEdgeStyle::Dashed,
                        bidirectional: false,
                    },
                ));
            }
        }
    }

    // 2. Standard arrow operators with optional `|label|` suffix
    let patterns: &[(&str, DiagramEdgeStyle, bool)] = &[
        ("<-->", DiagramEdgeStyle::Solid, true),
        ("<==>", DiagramEdgeStyle::Thick, true),
        ("<-.->", DiagramEdgeStyle::Dashed, true),
        ("-.->", DiagramEdgeStyle::Dashed, false),
        ("-.-", DiagramEdgeStyle::Dashed, false),
        ("==>", DiagramEdgeStyle::Thick, false),
        ("===", DiagramEdgeStyle::Thick, false),
        ("-->", DiagramEdgeStyle::Solid, false),
        ("---", DiagramEdgeStyle::Solid, false),
    ];

    for &(pat, style, bidir) in patterns {
        if let Some(after) = s.strip_prefix(pat) {
            let mut consumed = pat.len();
            let mut label = None;
            let trimmed_after = after.trim_start();
            let ws_len = after.len() - trimmed_after.len();
            if let Some(pipe_rest) = trimmed_after.strip_prefix('|') {
                if let Some(close_pipe) = pipe_rest.find('|') {
                    let lbl = pipe_rest[..close_pipe].trim().trim_matches('"');
                    if !lbl.is_empty() {
                        label = Some(lbl.to_string());
                    }
                    consumed += ws_len + 1 + close_pipe + 1;
                }
            }
            return Some((
                consumed,
                EdgeOp {
                    label,
                    style,
                    bidirectional: bidir,
                },
            ));
        }
    }
    None
}

fn parse_mermaid_sequence(raw: &str) -> Result<DiagramSpec, String> {
    let mut title: Option<String> = None;
    let mut participants: Vec<SequenceParticipant> = Vec::new();
    let mut id_map: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<SequenceMessage> = Vec::new();
    let mut notes: Vec<SequenceNote> = Vec::new();

    let ensure_participant = |participants: &mut Vec<SequenceParticipant>,
                              id_map: &mut HashMap<String, usize>,
                              id: &str,
                              label: Option<&str>,
                              is_actor: bool|
     -> usize {
        let key = id.trim().to_string();
        if let Some(&idx) = id_map.get(&key) {
            if let Some(l) = label {
                participants[idx].label = l.to_string();
            }
            if is_actor {
                participants[idx].is_actor = true;
            }
            return idx;
        }
        let idx = participants.len();
        id_map.insert(key.clone(), idx);
        participants.push(SequenceParticipant {
            id: key.clone(),
            label: label.unwrap_or(&key).to_string(),
            is_actor,
        });
        idx
    };

    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("sequencediagram") {
            continue;
        }
        if lower.starts_with("title ") || lower.starts_with("title:") {
            let t = line[5..].trim_start_matches(':').trim();
            if !t.is_empty() {
                title = Some(t.to_string());
            }
            continue;
        }
        if lower.starts_with("participant ") || lower.starts_with("actor ") {
            let is_actor = lower.starts_with("actor ");
            let rest = if is_actor { &line[6..] } else { &line[12..] }.trim();
            if let Some((id, alias)) = rest.split_once(" as ") {
                ensure_participant(
                    &mut participants,
                    &mut id_map,
                    id.trim(),
                    Some(alias.trim().trim_matches('"')),
                    is_actor,
                );
            } else if !rest.is_empty() {
                ensure_participant(&mut participants, &mut id_map, rest, None, is_actor);
            }
            continue;
        }
        if lower.starts_with("note ") {
            if let Some((hdr, text)) = line.split_once(':') {
                let target = hdr
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim();
                let cols: Vec<usize> = target
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| ensure_participant(&mut participants, &mut id_map, s, None, false))
                    .collect();
                if let (Some(&first), Some(&last)) = (cols.first(), cols.last()) {
                    notes.push(SequenceNote {
                        step_idx: messages.len(),
                        start_col: first.min(last),
                        end_col: first.max(last),
                        text: text.trim().to_string(),
                    });
                }
            }
            continue;
        }

        // Message arrows: `-->>`, `->>`, `-->`, `->`, `--x`, `-x`
        let arrows: &[(&str, bool)] = &[
            ("-->>", true),
            ("->>", false),
            ("--x", true),
            ("-x", false),
            ("-->", true),
            ("->", false),
        ];
        for &(arrow, dashed) in arrows {
            if let Some(pos) = line.find(arrow) {
                let from_id = line[..pos].trim();
                let rhs = &line[pos + arrow.len()..];
                let (to_raw, msg_label) = match rhs.split_once(':') {
                    Some((t, l)) => (t.trim(), l.trim()),
                    None => (rhs.trim(), ""),
                };
                let to_id = to_raw.trim_start_matches(['+', '-']).trim();
                if !from_id.is_empty() && !to_id.is_empty() {
                    let from_idx =
                        ensure_participant(&mut participants, &mut id_map, from_id, None, false);
                    let to_idx =
                        ensure_participant(&mut participants, &mut id_map, to_id, None, false);
                    messages.push(SequenceMessage {
                        from_idx,
                        to_idx,
                        label: msg_label.to_string(),
                        dashed,
                        is_self: from_idx == to_idx,
                    });
                }
                break;
            }
        }
    }

    if participants.is_empty() || messages.is_empty() {
        return Err("Sequence diagram requires participants and messages".to_string());
    }

    Ok(DiagramSpec::Sequence {
        title,
        participants,
        messages,
        notes,
    })
}

// ── Flowchart & Sequence Deterministic Layout Engines ─────────────────────────

#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub id: String,
    pub label: String,
    pub shape: DiagramNodeShape,
    pub group: Option<String>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color_index: usize,
}

#[derive(Debug, Clone)]
pub struct LayoutGroup {
    pub id: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color_index: usize,
}

#[derive(Debug, Clone)]
pub struct LayoutEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub style: DiagramEdgeStyle,
    pub bidirectional: bool,
    pub points: Vec<(f32, f32)>,
    pub label_pos: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct FlowchartLayout {
    pub nodes: Vec<LayoutNode>,
    pub groups: Vec<LayoutGroup>,
    pub edges: Vec<LayoutEdge>,
    pub width: f32,
    pub height: f32,
}

pub fn layout_flowchart(
    nodes: &[DiagramNode],
    edges: &[DiagramEdge],
    groups: &[DiagramGroup],
    direction: DiagramDirection,
) -> FlowchartLayout {
    let n = nodes.len();
    if n == 0 {
        return FlowchartLayout {
            nodes: Vec::new(),
            groups: Vec::new(),
            edges: Vec::new(),
            width: 200.0,
            height: 120.0,
        };
    }

    let id_to_idx: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();

    // 1. Build adjacency + detect cycle back-edges via DFS so rank assignment is always acyclic
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_deg: Vec<usize> = vec![0; n];
    for e in edges {
        if let (Some(&u), Some(&v)) = (id_to_idx.get(e.from.as_str()), id_to_idx.get(e.to.as_str())) {
            if u != v {
                adj[u].push(v);
                in_deg[v] += 1;
            }
        }
    }

    let mut back_edges: HashSet<(usize, usize)> = HashSet::new();
    let mut color = vec![0u8; n]; // 0 = unvisited, 1 = visiting, 2 = done
    fn dfs_cycles(
        u: usize,
        adj: &[Vec<usize>],
        color: &mut [u8],
        back_edges: &mut HashSet<(usize, usize)>,
    ) {
        color[u] = 1;
        for &v in &adj[u] {
            if color[v] == 1 {
                back_edges.insert((u, v));
            } else if color[v] == 0 {
                dfs_cycles(v, adj, color, back_edges);
            }
        }
        color[u] = 2;
    }
    // Start DFS from roots first for cleaner layering
    for i in 0..n {
        if in_deg[i] == 0 && color[i] == 0 {
            dfs_cycles(i, &adj, &mut color, &mut back_edges);
        }
    }
    for i in 0..n {
        if color[i] == 0 {
            dfs_cycles(i, &adj, &mut color, &mut back_edges);
        }
    }

    // 2. Longest-path topological rank assignment on the DAG
    let mut dag_in = vec![0usize; n];
    let mut dag_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, nbrs) in adj.iter().enumerate() {
        for &v in nbrs {
            if !back_edges.contains(&(u, v)) {
                dag_adj[u].push(v);
                dag_in[v] += 1;
            }
        }
    }

    let mut rank = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| dag_in[i] == 0).collect();
    let mut visited_count = 0usize;
    while let Some(u) = q.pop_front() {
        visited_count += 1;
        for &v in &dag_adj[u] {
            if rank[v] < rank[u] + 1 {
                rank[v] = rank[u] + 1;
            }
            dag_in[v] = dag_in[v].saturating_sub(1);
            if dag_in[v] == 0 {
                q.push_back(v);
            }
        }
    }
    let _ = visited_count;

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (i, &r) in rank.iter().enumerate() {
        layers[r].push(i);
    }

    // 3. Light barycenter crossing reduction (2 passes)
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, nbrs) in dag_adj.iter().enumerate() {
        for &v in nbrs {
            preds[v].push(u);
        }
    }
    for _ in 0..2 {
        for r in 1..=max_rank {
            let prev_pos: HashMap<usize, f32> = layers[r - 1]
                .iter()
                .enumerate()
                .map(|(p, &idx)| (idx, p as f32))
                .collect();
            layers[r].sort_by(|&a, &b| {
                let score = |idx: usize| -> f32 {
                    let ps = &preds[idx];
                    if ps.is_empty() {
                        return idx as f32;
                    }
                    let sum: f32 = ps
                        .iter()
                        .filter_map(|p| prev_pos.get(p))
                        .copied()
                        .sum();
                    sum / ps.len().max(1) as f32
                };
                score(a)
                    .partial_cmp(&score(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }

    // Reverse layer order for BT / RL
    if matches!(direction, DiagramDirection::BottomUp | DiagramDirection::RightLeft) {
        layers.reverse();
    }

    // 4. Measure each node cleanly based on label length, explicit `<br/>` lines, and wrapped lines
    let mut node_sizes: Vec<(f32, f32)> = Vec::with_capacity(n);
    for node in nodes {
        let max_chars = node
            .label
            .lines()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(4);
        let base_w = (max_chars as f32 * 6.9 + 30.0).clamp(104.0, 310.0);
        let chars_per_line = ((base_w - 22.0) / 6.7).floor().max(12.0) as usize;
        let wrapped_lines: usize = node
            .label
            .lines()
            .map(|l| {
                let len = l.chars().count();
                if len == 0 {
                    1
                } else {
                    len.div_ceil(chars_per_line)
                }
            })
            .sum::<usize>()
            .max(1);
        let base_h = (wrapped_lines as f32 * 16.5 + 20.0).clamp(38.0, 124.0);
        let (w, h) = match node.shape {
            DiagramNodeShape::Diamond => ((base_w + 18.0).min(310.0), (base_h + 10.0).min(124.0)),
            DiagramNodeShape::Circle => {
                let side = base_w.min(96.0).max(52.0);
                (side, side)
            }
            _ => (base_w, base_h),
        };
        node_sizes.push((w, h));
    }

    // Keep grouped nodes contiguous in each layer so subgraph boxes don't swallow unrelated nodes
    if !groups.is_empty() {
        for layer in &mut layers {
            layer.sort_by_key(|&ni| {
                let g_ord = nodes[ni]
                    .group
                    .as_deref()
                    .and_then(|gid| groups.iter().position(|g| g.id == gid))
                    .unwrap_or(groups.len() + 1);
                (g_ord, ni)
            });
        }
    }

    let has_edge_labels = edges.iter().any(|e| e.label.is_some());
    let horizontal = matches!(direction, DiagramDirection::LeftRight | DiagramDirection::RightLeft);
    let pad_x = 28.0_f32;
    let pad_y = if groups.is_empty() { 26.0 } else { 42.0 };
    let rank_gap = match (horizontal, has_edge_labels) {
        (true, true) => 112.0,
        (true, false) => 76.0,
        (false, true) => 68.0,
        (false, false) => 54.0,
    };
    let item_gap = if horizontal { 24.0 } else { 28.0 };

    // Compute per-layer extents
    let layer_main_extents: Vec<f32> = layers
        .iter()
        .map(|layer| {
            layer
                .iter()
                .map(|&i| if horizontal { node_sizes[i].0 } else { node_sizes[i].1 })
                .fold(0.0_f32, f32::max)
        })
        .collect();
    let layer_cross_extents: Vec<f32> = layers
        .iter()
        .map(|layer| {
            let sum: f32 = layer
                .iter()
                .map(|&i| if horizontal { node_sizes[i].1 } else { node_sizes[i].0 })
                .sum();
            sum + item_gap * layer.len().saturating_sub(1) as f32
        })
        .collect();
    let max_cross = layer_cross_extents.iter().copied().fold(0.0_f32, f32::max);

    let mut group_color_idx: HashMap<&str, usize> = HashMap::new();
    for (gi, g) in groups.iter().enumerate() {
        group_color_idx.insert(g.id.as_str(), gi % 6);
    }

    let mut positions: Vec<(f32, f32)> = vec![(0.0, 0.0); n];
    let mut cursor_main = if horizontal { pad_x } else { pad_y };
    for (li, layer) in layers.iter().enumerate() {
        let main_ext = layer_main_extents[li];
        let cross_ext = layer_cross_extents[li];
        let mut cursor_cross =
            (if horizontal { pad_y } else { pad_x }) + (max_cross - cross_ext) * 0.5;
        for &ni in layer {
            let (w, h) = node_sizes[ni];
            if horizontal {
                let x = cursor_main + (main_ext - w) * 0.5;
                let y = cursor_cross;
                positions[ni] = (x, y);
                cursor_cross += h + item_gap;
            } else {
                let x = cursor_cross;
                let y = cursor_main + (main_ext - h) * 0.5;
                positions[ni] = (x, y);
                cursor_cross += w + item_gap;
            }
        }
        cursor_main += main_ext + rank_gap;
    }

    let layout_nodes: Vec<LayoutNode> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let color_index = node
                .group
                .as_deref()
                .and_then(|g| group_color_idx.get(g).copied())
                .unwrap_or(rank[i] % 6);
            LayoutNode {
                id: node.id.clone(),
                label: node.label.clone(),
                shape: node.shape,
                group: node.group.clone(),
                x: positions[i].0,
                y: positions[i].1,
                width: node_sizes[i].0,
                height: node_sizes[i].1,
                color_index,
            }
        })
        .collect();

    // 5. Compute subgraph bounding boxes
    let mut layout_groups: Vec<LayoutGroup> = Vec::new();
    for (gi, g) in groups.iter().enumerate() {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        let mut count = 0usize;
        for nid in &g.node_ids {
            if let Some(&idx) = id_to_idx.get(nid.as_str()) {
                let ln = &layout_nodes[idx];
                min_x = min_x.min(ln.x);
                min_y = min_y.min(ln.y);
                max_x = max_x.max(ln.x + ln.width);
                max_y = max_y.max(ln.y + ln.height);
                count += 1;
            }
        }
        if count > 0 {
            layout_groups.push(LayoutGroup {
                id: g.id.clone(),
                label: g.label.clone(),
                x: (min_x - 14.0).max(6.0),
                y: (min_y - 26.0).max(6.0),
                width: (max_x - min_x) + 28.0,
                height: (max_y - min_y) + 40.0,
                color_index: gi % 6,
            });
        }
    }

    // 6. Route edges cleanly from anchor to anchor
    let mut layout_edges: Vec<LayoutEdge> = Vec::with_capacity(edges.len());
    for e in edges {
        let (Some(&ui), Some(&vi)) = (id_to_idx.get(e.from.as_str()), id_to_idx.get(e.to.as_str()))
        else {
            continue;
        };
        let a = &layout_nodes[ui];
        let b = &layout_nodes[vi];
        let (ax, ay) = (a.x + a.width * 0.5, a.y + a.height * 0.5);
        let (bx, by) = (b.x + b.width * 0.5, b.y + b.height * 0.5);

        let points = if ui == vi {
            // Self-loop
            let x0 = a.x + a.width;
            let y0 = ay - 8.0;
            let y1 = ay + 8.0;
            vec![(x0, y0), (x0 + 26.0, y0 - 10.0), (x0 + 26.0, y1 + 10.0), (x0, y1)]
        } else if horizontal {
            if bx >= ax {
                let p0 = (a.x + a.width + 1.0, ay);
                let p3 = (b.x - 1.5, by);
                let pull = ((p3.0 - p0.0).abs() * 0.48).clamp(22.0, 96.0);
                vec![p0, (p0.0 + pull, p0.1), (p3.0 - pull, p3.1), p3]
            } else {
                // Back-edge curves cleanly underneath
                let p0 = (ax, a.y + a.height + 1.0);
                let p3 = (bx, b.y + b.height + 1.5);
                let low_y = (a.y + a.height).max(b.y + b.height) + 26.0;
                vec![p0, (p0.0, low_y), (p3.0, low_y), p3]
            }
        } else if by >= ay {
            let p0 = (ax, a.y + a.height + 1.0);
            let p3 = (bx, b.y - 1.5);
            let pull = ((p3.1 - p0.1).abs() * 0.48).clamp(18.0, 72.0);
            vec![p0, (p0.0, p0.1 + pull), (p3.0, p3.1 - pull), p3]
        } else {
            // Back-edge curves cleanly to the right
            let p0 = (a.x + a.width + 1.0, ay);
            let p3 = (b.x + b.width + 1.5, by);
            let right_x = (a.x + a.width).max(b.x + b.width) + 26.0;
            vec![p0, (right_x, p0.1), (right_x, p3.1), p3]
        };

        let label_pos = e.label.as_ref().map(|_| {
            if points.len() >= 4 {
                ((points[1].0 + points[2].0) * 0.5, (points[1].1 + points[2].1) * 0.5)
            } else {
                ((ax + bx) * 0.5, (ay + by) * 0.5)
            }
        });

        layout_edges.push(LayoutEdge {
            from: e.from.clone(),
            to: e.to.clone(),
            label: e.label.clone(),
            style: e.style,
            bidirectional: e.bidirectional,
            points,
            label_pos,
        });
    }

    let mut total_w = 240.0_f32;
    let mut total_h = 140.0_f32;
    for ln in &layout_nodes {
        total_w = total_w.max(ln.x + ln.width + pad_x);
        total_h = total_h.max(ln.y + ln.height + pad_y);
    }
    for lg in &layout_groups {
        total_w = total_w.max(lg.x + lg.width + 16.0);
        total_h = total_h.max(lg.y + lg.height + 16.0);
    }
    for le in &layout_edges {
        for &(px, py) in &le.points {
            total_w = total_w.max(px + 24.0);
            total_h = total_h.max(py + 24.0);
        }
    }

    FlowchartLayout {
        nodes: layout_nodes,
        groups: layout_groups,
        edges: layout_edges,
        width: total_w,
        height: total_h,
    }
}

#[derive(Debug, Clone)]
pub struct SequenceLayoutColumn {
    pub id: String,
    pub label: String,
    pub is_actor: bool,
    pub x: f32,
    pub width: f32,
    pub center_x: f32,
    pub color_index: usize,
}

#[derive(Debug, Clone)]
pub struct SequenceLayoutMessage {
    pub from_x: f32,
    pub to_x: f32,
    pub y: f32,
    pub label: String,
    pub dashed: bool,
    pub is_self: bool,
    pub from_idx: usize,
    pub to_idx: usize,
}

#[derive(Debug, Clone)]
pub struct SequenceLayout {
    pub columns: Vec<SequenceLayoutColumn>,
    pub messages: Vec<SequenceLayoutMessage>,
    pub header_y: f32,
    pub header_h: f32,
    pub lifeline_top: f32,
    pub lifeline_bottom: f32,
    pub width: f32,
    pub height: f32,
}

pub fn layout_sequence(
    participants: &[SequenceParticipant],
    messages: &[SequenceMessage],
) -> SequenceLayout {
    let col_gap = 36.0_f32;
    let pad_x = 24.0_f32;
    let header_y = 18.0_f32;
    let header_h = 34.0_f32;

    let mut columns = Vec::with_capacity(participants.len());
    let mut cursor_x = pad_x;
    for (i, p) in participants.iter().enumerate() {
        let w = (p.label.chars().count() as f32 * 7.6 + 26.0).clamp(96.0, 180.0);
        columns.push(SequenceLayoutColumn {
            id: p.id.clone(),
            label: p.label.clone(),
            is_actor: p.is_actor,
            x: cursor_x,
            width: w,
            center_x: cursor_x + w * 0.5,
            color_index: i % 6,
        });
        cursor_x += w + col_gap;
    }

    let lifeline_top = header_y + header_h + 6.0;
    let mut y = lifeline_top + 28.0;
    let mut layout_msgs = Vec::with_capacity(messages.len());
    for m in messages {
        let from_x = columns.get(m.from_idx).map(|c| c.center_x).unwrap_or(pad_x);
        let to_x = columns.get(m.to_idx).map(|c| c.center_x).unwrap_or(pad_x);
        layout_msgs.push(SequenceLayoutMessage {
            from_x,
            to_x,
            y,
            label: m.label.clone(),
            dashed: m.dashed,
            is_self: m.is_self,
            from_idx: m.from_idx,
            to_idx: m.to_idx,
        });
        y += if m.is_self { 46.0 } else { 38.0 };
    }

    let lifeline_bottom = (y + 12.0).max(lifeline_top + 64.0);
    let width = (cursor_x - col_gap + pad_x + 24.0).max(260.0);
    let height = lifeline_bottom + 20.0;

    SequenceLayout {
        columns,
        messages: layout_msgs,
        header_y,
        header_h,
        lifeline_top,
        lifeline_bottom,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_markdown_into_prose_chart_diagram_and_python_script() {
        let md = r#"Here is the repository breakdown:

```chart
{
  "type": "bar",
  "title": "Lines by Crate",
  "unit": "LOC",
  "data": [
    { "label": "term_app", "value": 18200 },
    { "label": "term_core", "value": 9400 }
  ]
}
```

And the architecture:

```mermaid
flowchart LR
  UI[AgentPaneView] -->|ACP JSON-RPC| Core[AcpAgentSession]
  Core --> OMP[(omp --mode acp)]
```

Reusable script:

```python title="count_loc.py"
import pathlib

for p in pathlib.Path("crates").rglob("*.rs"):
    print(p, sum(1 for _ in p.open()))
```
"#;
        let segs = parse_rich_markdown(md);
        assert_eq!(segs.len(), 6);
        assert!(matches!(segs[0], RichMarkdownSegment::Markdown(_)));
        match &segs[1] {
            RichMarkdownSegment::Chart(ChartBlock::Ready { spec, .. }) => {
                assert_eq!(spec.kind, ChartKind::Bar);
                assert_eq!(spec.title.as_deref(), Some("Lines by Crate"));
                assert_eq!(spec.labels, vec!["term_app", "term_core"]);
                assert_eq!(spec.series[0].values, vec![18200.0, 9400.0]);
            }
            other => panic!("expected ready chart, got {other:?}"),
        }
        assert!(matches!(segs[2], RichMarkdownSegment::Markdown(_)));
        match &segs[3] {
            RichMarkdownSegment::Diagram(DiagramBlock::Ready {
                spec: DiagramSpec::Flowchart { direction, nodes, edges, .. },
                ..
            }) => {
                assert_eq!(*direction, DiagramDirection::LeftRight);
                assert_eq!(nodes.len(), 3);
                assert_eq!(edges.len(), 2);
                assert_eq!(edges[0].label.as_deref(), Some("ACP JSON-RPC"));
                assert_eq!(nodes[2].shape, DiagramNodeShape::Database);
            }
            other => panic!("expected flowchart diagram, got {other:?}"),
        }
        assert!(matches!(segs[4], RichMarkdownSegment::Markdown(_)));
        match &segs[5] {
            RichMarkdownSegment::Code(cb) => {
                assert_eq!(cb.language, "python");
                assert_eq!(cb.display_language, "Python");
                assert_eq!(cb.title.as_deref(), Some("count_loc.py"));
                assert_eq!(cb.runner, Some(ScriptRunner::Python));
                assert!(cb.reusable_script);
                assert_eq!(cb.suggested_filename(), "count_loc.py");
            }
            other => panic!("expected python code block, got {other:?}"),
        }
    }

    #[test]
    fn handles_streaming_unclosed_chart_and_diagram_fences() {
        let partial_chart = "Working on it:\n\n```chart\n{\"type\": \"area\", \"title\": \"CPU\"";
        let segs = parse_rich_markdown(partial_chart);
        assert_eq!(segs.len(), 2);
        match &segs[1] {
            RichMarkdownSegment::Chart(ChartBlock::Streaming { title_hint, kind_hint }) => {
                assert_eq!(title_hint.as_deref(), Some("CPU"));
                assert_eq!(*kind_hint, Some(ChartKind::Area));
            }
            other => panic!("expected streaming chart, got {other:?}"),
        }
    }

    #[test]
    fn parses_multi_series_sankey_and_csv_export() {
        let multi = r#"{
            "type": "area",
            "title": "Commits",
            "labels": ["Mon", "Tue", "Wed"],
            "series": [
                { "name": "Added", "values": [12, 24, 18] },
                { "name": "Removed", "values": [4, 9, 6] }
            ]
        }"#;
        let spec = parse_chart_spec(multi).unwrap();
        assert_eq!(spec.series.len(), 2);
        assert!(spec.to_csv().contains("Mon,12,4"));

        let sankey = r#"{
            "type": "sankey",
            "title": "Token Flow",
            "nodes": ["Input", "Cache", "Model", "Output"],
            "links": [
                { "source": "Input", "target": "Cache", "value": 80 },
                { "source": "Cache", "target": "Model", "value": 80 },
                { "source": "Model", "target": "Output", "value": 25 }
            ]
        }"#;
        let s = parse_chart_spec(sankey).unwrap();
        assert_eq!(s.kind, ChartKind::Sankey);
        assert_eq!(s.sankey_nodes.len(), 4);
        assert_eq!(s.sankey_links.len(), 3);
    }

    #[test]
    fn flowchart_layout_handles_subgraphs_and_cycles() {
        let mermaid = r#"flowchart TD
            subgraph Frontend[TermEmu UI]
                A[Composer] --> B(Transcript)
            end
            B --> C{Tool Call}
            C -->|yes| D[(ACP Session)]
            D -.->|update| A
        "#;
        let spec = parse_diagram_spec(mermaid).unwrap();
        let DiagramSpec::Flowchart {
            direction,
            nodes,
            edges,
            groups,
            ..
        } = spec
        else {
            panic!("expected flowchart");
        };
        assert_eq!(groups.len(), 1);
        let layout = layout_flowchart(&nodes, &edges, &groups, direction);
        assert_eq!(layout.nodes.len(), 4);
        assert_eq!(layout.edges.len(), 4);
        assert_eq!(layout.groups.len(), 1);
        assert!(layout.width > 200.0 && layout.height > 150.0);
    }

    #[test]
    fn sequence_diagram_parses_and_lays_out() {
        let seq = r#"sequenceDiagram
            participant U as User
            participant T as TermEmu
            participant O as OMP Agent
            U->>T: Ask about repo
            T->>O: session/prompt
            O-->>T: chart + mermaid
            T-->>U: Render inline
        "#;
        let spec = parse_diagram_spec(seq).unwrap();
        let DiagramSpec::Sequence {
            participants,
            messages,
            ..
        } = spec
        else {
            panic!("expected sequence");
        };
        assert_eq!(participants.len(), 3);
        assert_eq!(messages.len(), 4);
        let layout = layout_sequence(&participants, &messages);
        assert_eq!(layout.columns.len(), 3);
        assert_eq!(layout.messages.len(), 4);
    }

    #[test]
    fn detects_json_chart_auto_and_extracts_chart_from_script_stdout() {
        let auto_md = r#"```json
{
  "type": "donut",
  "title": "File Share",
  "unit": "%",
  "data": [
    { "name": "Rust", "value": 82 },
    { "name": "TOML", "value": 10 },
    { "name": "MD", "value": 8 }
  ]
}
```"#;
        let segs = parse_rich_markdown(auto_md);
        assert_eq!(segs.len(), 1);
        match &segs[0] {
            RichMarkdownSegment::Chart(ChartBlock::Ready { spec, .. }) => {
                assert_eq!(spec.kind, ChartKind::Donut);
                assert_eq!(spec.format_value(82.0), "82%");
            }
            other => panic!("expected auto-detected chart, got {other:?}"),
        }

        let script_out = r#"{"type":"horizontal-bar","title":"Top Files","data":[{"file":"agent_pane.rs","lines":11600},{"file":"shell.rs","lines":6920}]}"#;
        let extracted = extract_chart_from_output(script_out).expect("chart from stdout");
        assert_eq!(extracted.kind, ChartKind::HorizontalBar);
        assert_eq!(extracted.labels, vec!["agent_pane.rs", "shell.rs"]);
    }

    #[test]
    fn parses_chained_edges_and_fanout_in_mermaid() {
        let m = "flowchart LR\n  A & B --> C -->|next| D";
        let spec = parse_diagram_spec(m).unwrap();
        let DiagramSpec::Flowchart { nodes, edges, .. } = spec else {
            panic!("expected flowchart");
        };
        assert_eq!(nodes.len(), 4);
        assert_eq!(edges.len(), 3);
        assert_eq!(edges[2].label.as_deref(), Some("next"));
    }

    #[test]
    fn autolinks_linear_github_files_and_dirs_without_false_positives() {
        let ctx = AutolinkContext {
            default_github_owner: Some("get-aira".into()),
            default_github_repo: None,
            subrepo_github_map: vec![
                ("aira-docs".into(), "get-aira/aira-docs".into()),
                ("aira-ab-testing".into(), "get-aira/aira-ab-testing".into()),
            ],
            linear_workspace: None,
        };
        let sample = concat!(
            "Ticket `AIR-1590` is blocked by (AIR-1583).\n",
            "PRs: `get-aira/aira-backend#2318`, `aira-docs#371`, and `aira-ab-testing#1821`.\n",
            "Files: `PatientQAPanel.tsx`, `routes/patients.ts`, `aira-worktrees/WORKTREES.md`, `crates/term_app/src/shell.rs:42`.\n",
            "Dirs: `aira-worktrees/` and `/Users/justinwork/checkouts/`.\n",
            "Keep `UTF-8`, `SHA-256`, `2026-12-20`, `/session`, `Todo`, and `gh search prs --owner get-aira \"AIR-1590\"` unlinked.\n",
            "Keep [Existing](https://example.com) untouched.\n",
            "```\nAIR-9999\nPatientQAPanel.tsx\n```\n",
        );
        let out = autolink_agent_markdown(sample, &ctx);
        assert!(out.contains("[AIR-1590](https://linear.app/issue/AIR-1590)"), "out:\n{out}");
        assert!(out.contains("([AIR-1583](https://linear.app/issue/AIR-1583))"), "out:\n{out}");
        assert!(out.contains("[get-aira/aira-backend#2318](https://github.com/get-aira/aira-backend/issues/2318)"), "out:\n{out}");
        assert!(out.contains("[aira-docs#371](https://github.com/get-aira/aira-docs/issues/371)"), "out:\n{out}");
        assert!(out.contains("[aira-ab-testing#1821](https://github.com/get-aira/aira-ab-testing/issues/1821)"), "out:\n{out}");
        assert!(out.contains("[PatientQAPanel.tsx](termemu-file://PatientQAPanel.tsx)"), "out:\n{out}");
        assert!(out.contains("[routes/patients.ts](termemu-file://routes/patients.ts)"), "out:\n{out}");
        assert!(out.contains("[aira-worktrees/WORKTREES.md](termemu-file://aira-worktrees/WORKTREES.md)"), "out:\n{out}");
        assert!(out.contains("[crates/term_app/src/shell.rs:42](termemu-file://crates/term_app/src/shell.rs#L42)"), "out:\n{out}");
        assert!(out.contains("[aira-worktrees/](termemu-dir://aira-worktrees/)"), "out:\n{out}");
        assert!(out.contains("[/Users/justinwork/checkouts/](termemu-dir:///Users/justinwork/checkouts/)"), "out:\n{out}");
        // Negative assertions: zero false positives!
        assert!(out.contains("`UTF-8`"), "UTF-8 should stay inline code:\n{out}");
        assert!(out.contains("`SHA-256`"), "SHA-256 should stay inline code:\n{out}");
        assert!(out.contains("`2026-12-20`"), "date should stay inline code:\n{out}");
        assert!(out.contains("`/session`"), "slash cmd should stay inline code:\n{out}");
        assert!(out.contains("`Todo`"), "plain word should stay inline code:\n{out}");
        assert!(out.contains("`gh search prs --owner get-aira \"AIR-1590\"`"), "command should stay inline code:\n{out}");
        assert!(out.contains("[Existing](https://example.com)"), "existing link untouched:\n{out}");
        assert!(out.contains("```\nAIR-9999\nPatientQAPanel.tsx\n```"), "fenced block untouched:\n{out}");

        // Bare hex tokens stay unlinked (no false-positive SHA chip noise); multi-range file refs still link
        let git_sample = "Commits `d0e852dfe` and cba9f4e21 touch `rules.py:44-71` and `service.py:163-168,392-397`, not `deadbeef` or `12345678` or `a1b2c3`.";
        let git_out = autolink_agent_markdown(git_sample, &ctx);
        assert!(git_out.contains("`d0e852dfe`"), "bare hex should stay inline code:\n{git_out}");
        assert!(!git_out.contains("termemu-commit://"), "bare hex must not auto-chip:\n{git_out}");
        assert!(git_out.contains("[rules.py:44-71](termemu-file://rules.py#L44-71)"), "git_out:\n{git_out}");
        assert!(git_out.contains("[service.py:163-168,392-397](termemu-file://service.py#L163-168,392-397)"), "git_out:\n{git_out}");
        assert!(git_out.contains("`deadbeef`"), "all-alpha hex word should not link:\n{git_out}");
        assert!(git_out.contains("`12345678`"), "all-digit string should not link:\n{git_out}");
        assert!(git_out.contains("`a1b2c3`"), "6-char hex should not link:\n{git_out}");
    }

    #[test]
    fn split_streaming_markdown_chunks_keeps_closed_chunks_byte_identical_on_append() {
        let base = "First paragraph.\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\n~~~bash\necho 1\n\necho 2\n~~~\n\n";
        let chunks_base = split_streaming_markdown_chunks(base);
        assert_eq!(chunks_base.len(), 3);
        assert_eq!(chunks_base[0], (0, "First paragraph.\n"));
        assert!(chunks_base[1].1.contains("fn a() {}\n\nfn b() {}"));
        assert!(chunks_base[2].1.contains("echo 1\n\necho 2"));

        // Appending progressive streaming tokens to the tail must NEVER mutate earlier chunks!
        let mut streamed = base.to_string();
        for token in ["Tail", " para", " line 1\n", "line 2", "\n\nNext chunk"] {
            streamed.push_str(token);
            let chunks_now = split_streaming_markdown_chunks(&streamed);
            assert!(chunks_now.len() >= 4);
            assert_eq!(chunks_now[0], chunks_base[0], "chunk 0 shifted on token {token:?}");
            assert_eq!(chunks_now[1], chunks_base[1], "chunk 1 shifted on token {token:?}");
            assert_eq!(chunks_now[2], chunks_base[2], "chunk 2 shifted on token {token:?}");
        }
    }

    #[test]
    fn parse_rich_markdown_streaming_holds_unclosed_mermaid_and_chart_as_code_until_close() {
        let unclosed_mermaid = "Diagram:\n\n```mermaid\nflowchart LR\n  A[Start] --> B[End]";
        let streaming_segs =
            parse_rich_markdown_streaming(unclosed_mermaid, Path::new(""), false, true);
        assert_eq!(streaming_segs.len(), 2);
        match &streaming_segs[1] {
            RichMarkdownSegment::Code(cb) => {
                assert_eq!(cb.language, "mermaid");
                assert!(cb.is_streaming);
                assert!(cb.code.contains("A[Start] --> B[End]"));
            }
            other => panic!("expected unclosed mermaid held as plain Code while streaming, got {other:?}"),
        }

        // As soon as closing fence arrives (even while still streaming!), promotes to Diagram::Ready
        let closed_mermaid = format!("{unclosed_mermaid}\n```\n\nMore prose");
        let closed_segs =
            parse_rich_markdown_streaming(&closed_mermaid, Path::new(""), false, true);
        assert_eq!(closed_segs.len(), 3);
        assert!(matches!(
            closed_segs[1],
            RichMarkdownSegment::Diagram(DiagramBlock::Ready { .. })
        ));

        // Same for unclosed chart fence while streaming vs closed
        let unclosed_chart = "Chart:\n\n```chart\n{\"type\": \"bar\", \"data\": [{\"label\": \"A\", \"value\": 10}]}";
        let streaming_chart =
            parse_rich_markdown_streaming(unclosed_chart, Path::new(""), false, true);
        assert!(matches!(streaming_chart[1], RichMarkdownSegment::Code(_)));

        let closed_chart = format!("{unclosed_chart}\n```");
        let promoted_chart =
            parse_rich_markdown_streaming(&closed_chart, Path::new(""), false, true);
        assert!(matches!(
            promoted_chart[1],
            RichMarkdownSegment::Chart(ChartBlock::Ready { .. })
        ));

        // When streaming ends (is_streaming = false), unclosed chart promotes back to Chart::Streaming
        let ended_chart =
            parse_rich_markdown_streaming(unclosed_chart, Path::new(""), false, false);
        assert!(matches!(
            ended_chart[1],
            RichMarkdownSegment::Chart(ChartBlock::Streaming { .. })
        ));
    }

    #[test]
    fn settle_streaming_reveal_cut_snaps_links_math_tables_and_utf8_boundaries() {
        // 1. UTF-8 multi-byte boundary safety
        let emoji = "Hello 🚀 world";
        // 🚀 starts at byte 6 and spans bytes 6..10
        assert_eq!(settle_streaming_reveal_cut(emoji, 8), 6);
        assert_eq!(settle_streaming_reveal_cut(emoji, 10), 10);

        // 2. Half-typed markdown link destination `[text](http...`
        let link = "Read [the docs](https://example.com/guide) now";
        let half_dest = link.find("example").unwrap();
        let link_start = link.find('[').unwrap();
        assert_eq!(settle_streaming_reveal_cut(link, half_dest), link_start);
        // Right between `]` and `(` also holds before `[`
        let after_bracket = link.find("](").unwrap() + 1;
        assert_eq!(settle_streaming_reveal_cut(link, after_bracket), link_start);
        // Once closing `)` is included, reveals cleanly!
        let after_link = link.find(')').unwrap() + 1;
        assert_eq!(settle_streaming_reveal_cut(link, after_link), after_link);

        // 3. Incomplete block math `$$...`
        let block_math = "Formula:\n$$\nx^2 + y^2\n$$\nDone";
        let mid_math = block_math.find("y^2").unwrap();
        let math_open = block_math.find("$$").unwrap();
        assert_eq!(settle_streaming_reveal_cut(block_math, mid_math), math_open);
        // Cut right between the two `$` of `$$`
        assert_eq!(settle_streaming_reveal_cut(block_math, math_open + 1), math_open);
        // Once closing `$$` is included, reveals cleanly!
        let after_math = block_math.rfind("$$").unwrap() + 2;
        assert_eq!(settle_streaming_reveal_cut(block_math, after_math), after_math);

        // 4. Incomplete inline math `$...$` vs currency `$50`
        let inline_math = "Energy $E = mc^2$ holds";
        let mid_inline = inline_math.find("mc").unwrap();
        let inline_open = inline_math.find('$').unwrap();
        assert_eq!(settle_streaming_reveal_cut(inline_math, mid_inline), inline_open);
        let after_inline = inline_math.rfind('$').unwrap() + 1;
        assert_eq!(settle_streaming_reveal_cut(inline_math, after_inline), after_inline);

        let currency = "Total cost is $50 today";
        assert_eq!(settle_streaming_reveal_cut(currency, currency.len()), currency.len());

        // 5. Partial GFM table delimiter row `| ---`
        let table = "| Name | Score |\n| --- | --- |\n| Alice | 10 |\n";
        let partial_delim = table.find("| ---").unwrap() + "| ---".len();
        let delim_line_start = table.find("| ---").unwrap();
        assert_eq!(settle_streaming_reveal_cut(table, partial_delim), delim_line_start);
        // Once delimiter row's trailing newline arrives, reveals cleanly!
        let after_delim_nl = table.find("| Alice").unwrap();
        assert_eq!(settle_streaming_reveal_cut(table, after_delim_nl), after_delim_nl);

        // 6. Inside fenced code block, literal `[a](http` is NOT snapped
        let fenced = "```md\nSee [a](http";
        assert_eq!(settle_streaming_reveal_cut(fenced, fenced.len()), fenced.len());
    }

    #[test]
    fn flowchart_lr_multiline_br_nodes_size_cleanly_and_route_forward() {
        let src = r#"flowchart LR
  C["Chart: 188 documents"] --> T["4 calls, each reads a quarter of the text<br/>write timeline and exam findings"]
  C --> I["3 calls, each reads a third of the text<br/>write imaging and test results"]
  C --> D["2 calls, each reads the whole chart<br/>one writes diagnoses, one treatments"]
  T --> J["Code joins the answers"]
  I --> J
  D --> J"#;
        let spec = parse_diagram_spec(src).expect("should parse LR flowchart");
        let DiagramSpec::Flowchart {
            nodes,
            edges,
            groups,
            direction,
            ..
        } = spec
        else {
            panic!("expected Flowchart");
        };
        assert_eq!(direction, DiagramDirection::LeftRight);
        assert_eq!(nodes.len(), 5);
        assert_eq!(edges.len(), 6);

        let layout = layout_flowchart(&nodes, &edges, &groups, direction);
        let node = |id: &str| layout.nodes.iter().find(|n| n.id == id).unwrap();
        let c = node("C");
        let t = node("T");
        let j = node("J");

        assert!(t.label.contains('\n'), "T must preserve <br/> newline");
        assert!(t.width >= 290.0, "T width {} should fit 41-char line without clipping", t.width);
        assert!(t.height >= 50.0, "T height {} should fit 2 lines cleanly", t.height);
        assert!(c.x + c.width < t.x && t.x + t.width < j.x);

        for edge in &layout.edges {
            assert_eq!(edge.points.len(), 4);
            assert!(
                edge.points[0].0 < edge.points[3].0,
                "edge {}->{} must route strictly left-to-right",
                edge.from,
                edge.to
            );
        }
    }
}
