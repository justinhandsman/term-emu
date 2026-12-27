use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SKILLS_SH_BASE_URL: &str = "https://skills.sh";
const SKILLS_SH_API_BASE_URL: &str = "https://www.skills.sh";
const SKILLS_METADATA_SIDECAR: &str = ".skills-sh.json";
const HTTP_CONNECT_TIMEOUT_SECS: &str = "8";
const HTTP_MAX_TIME_SECS: &str = "30";
const TARBALL_MAX_TIME_SECS: &str = "60";
const CATALOG_CACHE_TTL_SECS: u64 = 15 * 60;

/// A single skill entry from the `skills.sh` directory or search API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillEntry {
    /// Canonical identifier (`"<source>/<skill_id>"`).
    pub id: String,
    /// Repository or source identifier (usually `"owner/repo"`).
    pub source: String,
    /// Skill identifier / slug within the repository.
    pub skill_id: String,
    /// Human-readable display name.
    pub name: String,
    /// Total install count reported by `skills.sh`.
    pub installs: u64,
    /// Optional 8-week install activity buckets (present on leaderboard endpoints).
    #[serde(default)]
    pub weekly_installs: Vec<u64>,
    /// Whether `skills.sh` marks this skill as an official first-party skill.
    #[serde(default)]
    pub is_official: bool,
}

impl SkillEntry {
    pub fn skills_sh_url(&self) -> String {
        format!(
            "{}/{}/{}",
            SKILLS_SH_BASE_URL,
            self.source.trim_matches('/'),
            self.skill_id.trim_matches('/')
        )
    }

    /// Returns `(owner, repo)` when `source` is a valid GitHub `owner/repo` pair.
    pub fn github_owner_repo(&self) -> Option<(&str, &str)> {
        parse_github_owner_repo(&self.source)
    }

    pub fn github_repo_url(&self) -> Option<String> {
        let (owner, repo) = self.github_owner_repo()?;
        Some(format!("https://github.com/{owner}/{repo}"))
    }
}

/// Paginated response from `https://skills.sh/api/skills/all-time/{page}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillCatalogPage {
    pub skills: Vec<SkillEntry>,
    pub total: usize,
    pub has_more: bool,
    pub page: usize,
}

/// Search response from `https://skills.sh/api/search?q=...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSearchResult {
    pub query: String,
    pub search_type: String,
    pub skills: Vec<SkillEntry>,
    pub count: usize,
}

/// Fetched `SKILL.md` metadata and body for inspecting a skill before installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDetail {
    pub name: Option<String>,
    pub description: Option<String>,
    pub markdown_body: String,
    pub raw_markdown: String,
    pub repo_path: Option<String>,
}

/// Installation target scope for OMP skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OmpSkillScope {
    /// `~/.omp/agent/skills/<skill>` (available in all OMP sessions).
    #[default]
    Global,
    /// `<project>/.omp/skills/<skill>` (available in the active workspace).
    Project,
}

impl OmpSkillScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Project => "Project",
        }
    }
}

/// Where an already-installed OMP-discoverable skill lives on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstalledSkillLocation {
    OmpGlobal,
    AgentsGlobal,
    OmpProject,
    AgentsProject,
}

impl InstalledSkillLocation {
    pub fn label(self) -> &'static str {
        match self {
            Self::OmpGlobal => "Global (~/.omp/agent/skills)",
            Self::AgentsGlobal => "Global (~/.agents/skills)",
            Self::OmpProject => "Project (.omp/skills)",
            Self::AgentsProject => "Project (.agents/skills)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::OmpGlobal => "~/.omp",
            Self::AgentsGlobal => "~/.agents",
            Self::OmpProject => ".omp",
            Self::AgentsProject => ".agents",
        }
    }

    pub fn is_project(self) -> bool {
        matches!(self, Self::OmpProject | Self::AgentsProject)
    }
}

/// A locally installed skill discovered in one of OMP's skill directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSkill {
    pub skill_id: String,
    pub name: String,
    pub description: Option<String>,
    pub source: Option<String>,
    pub path: PathBuf,
    pub location: InstalledSkillLocation,
}

/// Result of installing a skill into OMP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInstallOutcome {
    pub skill_id: String,
    pub install_dir: PathBuf,
    pub files_copied: usize,
    pub scope: OmpSkillScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstalledSkillSidecar {
    id: String,
    source: String,
    skill_id: String,
    name: String,
    skills_sh_url: String,
    installed_at_ms: u64,
}

/// Formats an install count concisely (`4.9M`, `979.8K`, `12.4K`, `842`).
pub fn format_install_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Validates and splits a GitHub `"owner/repo"` source string.
pub fn parse_github_owner_repo(source: &str) -> Option<(&str, &str)> {
    let trimmed = source.trim().trim_matches('/');
    let mut parts = trimmed.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if owner.is_empty()
        || repo.is_empty()
        || owner.contains('.')
        || owner.starts_with('-')
        || repo.starts_with('-')
    {
        return None;
    }
    let valid_seg = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !valid_seg(owner) || !valid_seg(repo) {
        return None;
    }
    Some((owner, repo))
}

/// Sanitizes a skill ID into a safe single directory name (rejecting path traversal).
pub fn sanitize_skill_dir_name(raw: &str) -> Result<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '-');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        bail!("invalid skill identifier: {raw:?}");
    }
    Ok(trimmed.to_string())
}

/// Percent-encodes a string for URL query parameters.
pub fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Parses YAML frontmatter from a `SKILL.md` file into `(name, description, body)`.
pub fn parse_skill_frontmatter(raw: &str) -> (Option<String>, Option<String>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return (None, None, normalized.trim().to_string());
    };
    let Some(end_ix) = rest.find("\n---") else {
        return (None, None, normalized.trim().to_string());
    };
    let fm = &rest[..end_ix];
    let after = &rest[end_ix + 4..];
    let body = after.trim_start_matches('\n').trim().to_string();

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut active_multiline_key: Option<&str> = None;
    let mut multiline_buf = Vec::<String>::new();

    let flush_multiline = |key: Option<&str>,
                           buf: &mut Vec<String>,
                           name: &mut Option<String>,
                           description: &mut Option<String>| {
        if let Some(k) = key {
            let joined = buf.join(" ").trim().to_string();
            if !joined.is_empty() {
                match k {
                    "name" => *name = Some(joined),
                    "description" => *description = Some(joined),
                    _ => {}
                }
            }
            buf.clear();
        }
    };

    for line in fm.lines() {
        if let Some(k) = active_multiline_key {
            if line.starts_with(' ') || line.starts_with('\t') || line.trim().is_empty() {
                let piece = line.trim();
                if !piece.is_empty() {
                    multiline_buf.push(piece.to_string());
                }
                continue;
            } else {
                flush_multiline(Some(k), &mut multiline_buf, &mut name, &mut description);
                active_multiline_key = None;
            }
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if matches!(val, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            if matches!(key, "name" | "description") {
                active_multiline_key = Some(if key == "name" { "name" } else { "description" });
            }
            continue;
        }
        let unquoted = strip_yaml_quotes(val);
        if unquoted.is_empty() {
            continue;
        }
        match key {
            "name" => name = Some(unquoted),
            "description" => description = Some(unquoted),
            _ => {}
        }
    }
    flush_multiline(
        active_multiline_key,
        &mut multiline_buf,
        &mut name,
        &mut description,
    );

    (name, description, body)
}

fn strip_yaml_quotes(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

// ============================================================================
// skills.sh HTTP API Parsing & Requests
// ============================================================================

#[derive(Debug, Deserialize)]
struct RawCatalogResponse {
    #[serde(default)]
    skills: Vec<RawCatalogSkill>,
    #[serde(default)]
    total: usize,
    #[serde(default, rename = "hasMore")]
    has_more: bool,
    #[serde(default)]
    page: usize,
}

#[derive(Debug, Deserialize)]
struct RawCatalogSkill {
    source: String,
    #[serde(rename = "skillId")]
    skill_id: String,
    name: String,
    #[serde(default)]
    installs: u64,
    #[serde(default, rename = "weeklyInstalls")]
    weekly_installs: Vec<u64>,
    #[serde(default, rename = "isOfficial")]
    is_official: bool,
}

#[derive(Debug, Deserialize)]
struct RawSearchResponse {
    #[serde(default)]
    query: String,
    #[serde(default, rename = "searchType")]
    search_type: String,
    #[serde(default)]
    skills: Vec<RawSearchSkill>,
    #[serde(default)]
    count: usize,
}

#[derive(Debug, Deserialize)]
struct RawSearchSkill {
    #[serde(default)]
    id: Option<String>,
    source: String,
    #[serde(rename = "skillId")]
    skill_id: String,
    name: String,
    #[serde(default)]
    installs: u64,
    #[serde(default, rename = "isOfficial")]
    is_official: bool,
}

pub fn parse_catalog_page_json(raw: &str) -> Result<SkillCatalogPage> {
    let parsed: RawCatalogResponse =
        serde_json::from_str(raw).context("failed to parse skills.sh catalog JSON")?;
    let skills = parsed
        .skills
        .into_iter()
        .map(|s| SkillEntry {
            id: format!("{}/{}", s.source, s.skill_id),
            source: s.source,
            skill_id: s.skill_id,
            name: s.name,
            installs: s.installs,
            weekly_installs: s.weekly_installs,
            is_official: s.is_official,
        })
        .collect();
    Ok(SkillCatalogPage {
        skills,
        total: parsed.total,
        has_more: parsed.has_more,
        page: parsed.page,
    })
}

pub fn parse_search_result_json(raw: &str) -> Result<SkillSearchResult> {
    let parsed: RawSearchResponse =
        serde_json::from_str(raw).context("failed to parse skills.sh search JSON")?;
    let skills = parsed
        .skills
        .into_iter()
        .map(|s| {
            let id = s
                .id
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| format!("{}/{}", s.source, s.skill_id));
            SkillEntry {
                id,
                source: s.source,
                skill_id: s.skill_id,
                name: s.name,
                installs: s.installs,
                weekly_installs: Vec::new(),
                is_official: s.is_official,
            }
        })
        .collect();
    Ok(SkillSearchResult {
        query: parsed.query,
        search_type: parsed.search_type,
        skills,
        count: parsed.count,
    })
}

fn curl_get_text(url: &str, accept: &str) -> Result<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            HTTP_CONNECT_TIMEOUT_SECS,
            "--max-time",
            HTTP_MAX_TIME_SECS,
            "-H",
            &format!("Accept: {accept}"),
            "-H",
            "User-Agent: term-emu-skills-marketplace/1.0",
            url,
        ])
        .output()
        .with_context(|| format!("failed to invoke curl for {url}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("HTTP request failed for {url}: {}", stderr.trim());
    }
    String::from_utf8(output.stdout).context("HTTP response was not valid UTF-8")
}

/// Disk cache location for the `skills.sh` All-Time leaderboard page 0 so subsequent
/// marketplace opens render instantaneously while revalidating in the background.
pub fn default_skills_catalog_cache_path() -> Option<PathBuf> {
    dirs::cache_dir().map(|base| base.join("term-emu").join("skills-catalog-v1.json"))
}

/// Loads cached page-0 catalog from disk if present, returning `(page, is_fresh)`.
pub fn load_cached_skills_catalog() -> Option<(SkillCatalogPage, bool)> {
    let path = default_skills_catalog_cache_path()?;
    let meta = fs::metadata(&path).ok()?;
    let raw = fs::read_to_string(&path).ok()?;
    let page = parse_catalog_page_json(&raw).ok()?;
    let is_fresh = meta
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age.as_secs() < CATALOG_CACHE_TTL_SECS);
    Some((page, is_fresh))
}

fn save_cached_skills_catalog_raw(raw: &str) {
    let Some(path) = default_skills_catalog_cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, raw).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Fetches a page (200 entries) from the `skills.sh` All-Time leaderboard.
pub fn fetch_skills_catalog(page: usize) -> Result<SkillCatalogPage> {
    let url = format!("{SKILLS_SH_API_BASE_URL}/api/skills/all-time/{page}");
    let body = curl_get_text(&url, "application/json")?;
    let parsed = parse_catalog_page_json(&body)?;
    if page == 0 && !parsed.skills.is_empty() {
        save_cached_skills_catalog_raw(&body);
    }
    Ok(parsed)
}

/// Runs a live fuzzy/semantic search on `skills.sh` (requires query >= 2 chars).
pub fn search_skills_sh(query: &str, limit: usize) -> Result<SkillSearchResult> {
    let trimmed = query.trim();
    if trimmed.chars().count() < 2 {
        return Ok(SkillSearchResult {
            query: trimmed.to_string(),
            search_type: "local".to_string(),
            skills: Vec::new(),
            count: 0,
        });
    }
    let clamped_limit = limit.clamp(1, 100);
    let encoded = url_encode_query(trimmed);
    let url = format!("{SKILLS_SH_API_BASE_URL}/api/search?q={encoded}&limit={clamped_limit}");
    let body = curl_get_text(&url, "application/json")?;
    parse_search_result_json(&body)
}

/// Fetches and parses a skill's `SKILL.md` preview from GitHub.
pub fn fetch_skill_detail(source: &str, skill_id: &str) -> Result<SkillDetail> {
    let Some((owner, repo)) = parse_github_owner_repo(source) else {
        bail!("Preview unavailable: {source} is not a public GitHub repository.");
    };

    // Fast path: probe the most common skill paths directly (no GitHub API quota used).
    let stripped_id = strip_owner_prefix(skill_id, owner);
    let mut direct_candidates: Vec<String> = vec![
        format!("skills/{skill_id}/SKILL.md"),
        format!(".agents/skills/{skill_id}/SKILL.md"),
        format!(".omp/skills/{skill_id}/SKILL.md"),
        format!(".claude/skills/{skill_id}/SKILL.md"),
        format!("{skill_id}/SKILL.md"),
    ];
    if let Some(stripped) = stripped_id.as_deref() {
        direct_candidates.push(format!("skills/{stripped}/SKILL.md"));
        direct_candidates.push(format!(".agents/skills/{stripped}/SKILL.md"));
        direct_candidates.push(format!("{stripped}/SKILL.md"));
    }

    for rel_path in &direct_candidates {
        let raw_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/HEAD/{rel_path}");
        if let Ok(raw_md) = curl_get_text(&raw_url, "text/plain")
            && !raw_md.trim().is_empty()
        {
            let (name, description, body) = parse_skill_frontmatter(&raw_md);
            return Ok(SkillDetail {
                name,
                description,
                markdown_body: body,
                raw_markdown: raw_md,
                repo_path: Some(rel_path.clone()),
            });
        }
    }

    // Fallback 1: check root `SKILL.md` (single-skill repos).
    let root_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/HEAD/SKILL.md");
    if let Ok(raw_md) = curl_get_text(&root_url, "text/plain")
        && !raw_md.trim().is_empty()
    {
        let (name, description, body) = parse_skill_frontmatter(&raw_md);
        return Ok(SkillDetail {
            name,
            description,
            markdown_body: body,
            raw_markdown: raw_md,
            repo_path: Some("SKILL.md".to_string()),
        });
    }

    // Fallback 2: locate nested skill path (e.g. `skills/engineering/ask-matt/SKILL.md`) via GitHub git tree API.
    let tree_url = format!("https://api.github.com/repos/{owner}/{repo}/git/trees/HEAD?recursive=1");
    if let Ok(tree_json) = curl_get_text(&tree_url, "application/vnd.github+json")
        && let Some(best_path) = pick_skill_md_path_from_tree_json(&tree_json, skill_id, owner)
    {
        let raw_url = format!("https://raw.githubusercontent.com/{owner}/{repo}/HEAD/{best_path}");
        if let Ok(raw_md) = curl_get_text(&raw_url, "text/plain")
            && !raw_md.trim().is_empty()
        {
            let (name, description, body) = parse_skill_frontmatter(&raw_md);
            return Ok(SkillDetail {
                name,
                description,
                markdown_body: body,
                raw_markdown: raw_md,
                repo_path: Some(best_path),
            });
        }
    }

    bail!("Could not locate SKILL.md for {skill_id} in {source}.")
}

#[derive(Debug, Deserialize)]
struct GhTreeResponse {
    #[serde(default)]
    tree: Vec<GhTreeEntry>,
}

#[derive(Debug, Deserialize)]
struct GhTreeEntry {
    path: String,
    #[serde(default, rename = "type")]
    kind: String,
}

fn pick_skill_md_path_from_tree_json(
    raw_json: &str,
    skill_id: &str,
    owner: &str,
) -> Option<String> {
    let parsed: GhTreeResponse = serde_json::from_str(raw_json).ok()?;
    let target_lower = skill_id.to_ascii_lowercase();
    let stripped_lower = strip_owner_prefix(skill_id, owner).map(|s| s.to_ascii_lowercase());

    let mut candidates: Vec<(i32, String)> = Vec::new();
    for entry in parsed.tree {
        if entry.kind != "blob" {
            continue;
        }
        let file_name = Path::new(&entry.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if !file_name.eq_ignore_ascii_case("SKILL.md") {
            continue;
        }
        let parent_name = Path::new(&entry.path)
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut score = 0i32;
        if parent_name == target_lower {
            score += 100;
        } else if stripped_lower.as_deref() == Some(parent_name.as_str()) {
            score += 80;
        } else if !parent_name.is_empty()
            && (target_lower.ends_with(&parent_name) || parent_name.ends_with(&target_lower))
        {
            score += 50;
        }
        // Prefer standard `skills/` or `.agents/skills/` over internal automation dirs.
        if entry.path.starts_with("skills/") || entry.path.starts_with(".agents/skills/") {
            score += 15;
        } else if entry.path.starts_with('.') {
            score -= 10;
        }
        if score > 0 {
            candidates.push((score, entry.path));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    candidates.into_iter().next().map(|(_, p)| p)
}

fn strip_owner_prefix(skill_id: &str, owner: &str) -> Option<String> {
    let id_lower = skill_id.to_ascii_lowercase();
    let owner_base = owner
        .split('-')
        .next()
        .unwrap_or(owner)
        .to_ascii_lowercase();
    let prefix = format!("{owner_base}-");
    if id_lower.starts_with(&prefix) && skill_id.len() > prefix.len() {
        Some(skill_id[prefix.len()..].to_string())
    } else {
        None
    }
}

// ============================================================================
// OMP Skill Directory Discovery, Installation & Uninstallation
// ============================================================================

/// Returns OMP's global user skill directory (`~/.omp/agent/skills`).
pub fn omp_global_skills_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".omp").join("agent").join("skills"))
}

/// Returns the shared user agent skills directory (`~/.agents/skills`), also loaded by OMP.
pub fn agents_global_skills_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".agents").join("skills"))
}

/// Returns OMP's project-scoped skill directory (`<project>/.omp/skills`).
pub fn omp_project_skills_dir(project_cwd: &Path) -> PathBuf {
    project_cwd.join(".omp").join("skills")
}

/// Returns the shared project agent skills directory (`<project>/.agents/skills`).
pub fn agents_project_skills_dir(project_cwd: &Path) -> PathBuf {
    project_cwd.join(".agents").join("skills")
}

/// Resolves the destination parent directory for a given install scope.
pub fn target_skills_root(scope: OmpSkillScope, project_cwd: Option<&Path>) -> Result<PathBuf> {
    match scope {
        OmpSkillScope::Global => {
            omp_global_skills_dir().context("could not determine user home directory")
        }
        OmpSkillScope::Project => {
            let cwd = project_cwd.context("no active workspace directory for project install")?;
            if !cwd.is_dir() {
                bail!("workspace directory does not exist: {}", cwd.display());
            }
            Ok(omp_project_skills_dir(cwd))
        }
    }
}

/// Scans all OMP-discoverable skill directories (global and optional project).
pub fn scan_installed_omp_skills(project_cwd: Option<&Path>) -> Vec<InstalledSkill> {
    let mut roots: Vec<(PathBuf, InstalledSkillLocation)> = Vec::new();
    if let Some(p) = omp_global_skills_dir() {
        roots.push((p, InstalledSkillLocation::OmpGlobal));
    }
    if let Some(p) = agents_global_skills_dir() {
        roots.push((p, InstalledSkillLocation::AgentsGlobal));
    }
    if let Some(cwd) = project_cwd
        && cwd.is_dir()
    {
        roots.push((
            omp_project_skills_dir(cwd),
            InstalledSkillLocation::OmpProject,
        ));
        roots.push((
            agents_project_skills_dir(cwd),
            InstalledSkillLocation::AgentsProject,
        ));
    }
    scan_installed_omp_skills_in_roots(&roots)
}

pub fn scan_installed_omp_skills_in_roots(
    roots: &[(PathBuf, InstalledSkillLocation)],
) -> Vec<InstalledSkill> {
    let mut found = Vec::new();
    for (root, location) in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let skill_md = path.join("SKILL.md");
            if !skill_md.is_file() {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            let raw_md = fs::read_to_string(&skill_md).unwrap_or_default();
            let (fm_name, fm_desc, _) = parse_skill_frontmatter(&raw_md);
            let sidecar = fs::read_to_string(path.join(SKILLS_METADATA_SIDECAR))
                .ok()
                .and_then(|s| serde_json::from_str::<InstalledSkillSidecar>(&s).ok());

            let skill_id = sidecar
                .as_ref()
                .map(|s| s.skill_id.clone())
                .or_else(|| fm_name.clone())
                .unwrap_or_else(|| dir_name.clone());
            let name = sidecar
                .as_ref()
                .map(|s| s.name.clone())
                .or(fm_name)
                .unwrap_or(dir_name);

            found.push(InstalledSkill {
                skill_id,
                name,
                description: fm_desc,
                source: sidecar.map(|s| s.source),
                path,
                location: *location,
            });
        }
    }
    found.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    found
}

/// Downloads a `skills.sh` skill from its GitHub repository tarball and installs
/// its full directory (`SKILL.md`, `references/`, `scripts/`, etc.) atomically into OMP.
pub fn install_skill_to_omp(
    skill: &SkillEntry,
    scope: OmpSkillScope,
    project_cwd: Option<&Path>,
) -> Result<SkillInstallOutcome> {
    let dest_root = target_skills_root(scope, project_cwd)?;
    install_skill_to_dir(skill, &dest_root, scope)
}

/// Core installer targeting an explicit skills root directory (testable without touching `$HOME`).
pub fn install_skill_to_dir(
    skill: &SkillEntry,
    dest_root: &Path,
    scope: OmpSkillScope,
) -> Result<SkillInstallOutcome> {
    let dir_name = sanitize_skill_dir_name(&skill.skill_id)?;
    let Some((owner, repo)) = skill.github_owner_repo() else {
        bail!(
            "Direct OMP installation currently requires a GitHub owner/repo source (got {:?}).",
            skill.source
        );
    };

    let tmp_extract = tempfile::tempdir().context("failed to create temporary download dir")?;
    download_and_extract_github_tarball(owner, repo, tmp_extract.path())?;

    let matched_dir = find_matching_skill_dir(tmp_extract.path(), &skill.skill_id, owner)
        .with_context(|| {
            format!(
                "could not locate skill {:?} (SKILL.md) inside {}/{}",
                skill.skill_id, owner, repo
            )
        })?;

    install_from_local_skill_dir(skill, &matched_dir, dest_root, &dir_name, scope)
}

/// Copies a located local skill directory into `dest_root/<dir_name>` atomically and writes
/// the `.skills-sh.json` provenance sidecar.
pub fn install_from_local_skill_dir(
    skill: &SkillEntry,
    source_skill_dir: &Path,
    dest_root: &Path,
    dir_name: &str,
    scope: OmpSkillScope,
) -> Result<SkillInstallOutcome> {
    if !source_skill_dir.join("SKILL.md").is_file() {
        bail!(
            "source directory {} does not contain SKILL.md",
            source_skill_dir.display()
        );
    }
    fs::create_dir_all(dest_root)
        .with_context(|| format!("failed to create skills dir {}", dest_root.display()))?;

    let final_dir = dest_root.join(dir_name);
    let staging_name = format!(
        ".staging-{}-{}",
        dir_name,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let staging_dir = dest_root.join(staging_name);
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)?;

    let files_copied = match copy_skill_tree_safe(source_skill_dir, &staging_dir) {
        Ok(n) => n,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };

    let sidecar = InstalledSkillSidecar {
        id: skill.id.clone(),
        source: skill.source.clone(),
        skill_id: skill.skill_id.clone(),
        name: skill.name.clone(),
        skills_sh_url: skill.skills_sh_url(),
        installed_at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    if let Ok(json) = serde_json::to_string_pretty(&sidecar) {
        let _ = fs::write(staging_dir.join(SKILLS_METADATA_SIDECAR), json);
    }

    // Atomic replacement: swap staging dir into final_dir (removing old backup on success).
    let backup_dir = dest_root.join(format!(".backup-{dir_name}"));
    if backup_dir.exists() {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    let had_existing = final_dir.exists();
    if had_existing {
        fs::rename(&final_dir, &backup_dir).with_context(|| {
            format!(
                "failed to back up existing skill at {}",
                final_dir.display()
            )
        })?;
    }
    if let Err(err) = fs::rename(&staging_dir, &final_dir) {
        if had_existing {
            let _ = fs::rename(&backup_dir, &final_dir);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err).with_context(|| format!("failed to install skill to {}", final_dir.display()));
    }
    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }

    Ok(SkillInstallOutcome {
        skill_id: skill.skill_id.clone(),
        install_dir: final_dir,
        files_copied,
        scope,
    })
}

/// Safely removes an installed skill directory after verifying it resides directly under
/// one of OMP's known skill directories.
pub fn uninstall_skill_from_omp(install_path: &Path, project_cwd: Option<&Path>) -> Result<()> {
    let mut allowed_roots = Vec::new();
    if let Some(p) = omp_global_skills_dir() {
        allowed_roots.push(p);
    }
    if let Some(p) = agents_global_skills_dir() {
        allowed_roots.push(p);
    }
    if let Some(cwd) = project_cwd {
        allowed_roots.push(omp_project_skills_dir(cwd));
        allowed_roots.push(agents_project_skills_dir(cwd));
    }
    uninstall_skill_in_allowed_roots(install_path, &allowed_roots)
}

pub fn uninstall_skill_in_allowed_roots(
    install_path: &Path,
    allowed_roots: &[PathBuf],
) -> Result<()> {
    let parent = install_path
        .parent()
        .context("skill path has no parent directory")?;
    let canon_parent = fs::canonicalize(parent)
        .with_context(|| format!("could not resolve parent dir {}", parent.display()))?;
    let is_allowed = allowed_roots
        .iter()
        .filter_map(|r| fs::canonicalize(r).ok())
        .any(|r| r == canon_parent);
    if !is_allowed {
        bail!(
            "refusing to uninstall path outside OMP skills directories: {}",
            install_path.display()
        );
    }
    // Never follow symlinks when deleting: remove symlink itself or real directory.
    let meta = fs::symlink_metadata(install_path)
        .with_context(|| format!("skill path not found: {}", install_path.display()))?;
    if meta.file_type().is_symlink() {
        fs::remove_file(install_path)?;
    } else {
        fs::remove_dir_all(install_path)?;
    }
    Ok(())
}

fn download_and_extract_github_tarball(owner: &str, repo: &str, extract_to: &Path) -> Result<()> {
    let tarball_url = format!("https://codeload.github.com/{owner}/{repo}/tar.gz/HEAD");
    let archive_path = extract_to.join("repo.tar.gz");

    let dl = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            HTTP_CONNECT_TIMEOUT_SECS,
            "--max-time",
            TARBALL_MAX_TIME_SECS,
            "-o",
            archive_path.to_str().context("non-UTF-8 archive path")?,
            &tarball_url,
        ])
        .output()
        .context("failed to invoke curl to download GitHub archive")?;
    if !dl.status.success() {
        let stderr = String::from_utf8_lossy(&dl.stderr);
        bail!(
            "failed to download {owner}/{repo} archive: {}",
            stderr.trim()
        );
    }

    let extract = Command::new("tar")
        .args([
            "-xzf",
            archive_path.to_str().context("non-UTF-8 archive path")?,
            "-C",
            extract_to.to_str().context("non-UTF-8 extract dir")?,
        ])
        .stdout(Stdio::null())
        .output()
        .context("failed to invoke tar to extract skill archive")?;
    let _ = fs::remove_file(&archive_path);
    if !extract.status.success() {
        let stderr = String::from_utf8_lossy(&extract.stderr);
        bail!("failed to extract {owner}/{repo} archive: {}", stderr.trim());
    }
    Ok(())
}

/// Locates the exact directory containing `SKILL.md` for `skill_id` inside an extracted repo tree.
pub fn find_matching_skill_dir(root: &Path, skill_id: &str, owner: &str) -> Option<PathBuf> {
    let mut skill_mds = Vec::new();
    collect_skill_md_files(root, 0, &mut skill_mds);
    if skill_mds.is_empty() {
        return None;
    }

    let target_lower = skill_id.to_ascii_lowercase();
    let stripped_lower = strip_owner_prefix(skill_id, owner).map(|s| s.to_ascii_lowercase());

    let mut scored: Vec<(i32, PathBuf)> = Vec::new();
    for md_path in &skill_mds {
        let Some(dir) = md_path.parent() else {
            continue;
        };
        let raw = fs::read_to_string(md_path).unwrap_or_default();
        let (fm_name, _, _) = parse_skill_frontmatter(&raw);
        let fm_lower = fm_name.as_deref().map(|s| s.to_ascii_lowercase());
        let dir_lower = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let mut score = 0i32;
        if fm_lower.as_deref() == Some(target_lower.as_str()) {
            score += 200;
        }
        if dir_lower == target_lower {
            score += 120;
        } else if stripped_lower.as_deref() == Some(dir_lower.as_str()) {
            score += 90;
        } else if !dir_lower.is_empty()
            && (target_lower.ends_with(&dir_lower) || dir_lower.ends_with(&target_lower))
        {
            score += 45;
        }

        // Prefer canonical `skills/` or `.agents/skills/` paths over automation folders.
        let rel_str = md_path.to_string_lossy();
        if rel_str.contains("/skills/") || rel_str.contains("/.agents/skills/") {
            score += 15;
        }
        if rel_str.contains("/.automations/") || rel_str.contains("/.vc/") {
            score -= 25;
        }
        scored.push((score, dir.to_path_buf()));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((best_score, best_dir)) = scored.into_iter().next() {
        if best_score > 0 {
            return Some(best_dir);
        }
    }
    if skill_mds.len() == 1 {
        return skill_mds[0].parent().map(Path::to_path_buf);
    }
    None
}

fn collect_skill_md_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if ft.is_dir() {
            if matches!(name_str.as_ref(), ".git" | "node_modules" | "target") {
                continue;
            }
            collect_skill_md_files(&path, depth + 1, out);
        } else if ft.is_file() && name_str.eq_ignore_ascii_case("SKILL.md") {
            out.push(path);
        }
    }
}

fn copy_skill_tree_safe(src_root: &Path, dst_root: &Path) -> Result<usize> {
    let mut visited = HashSet::new();
    let canon_src = fs::canonicalize(src_root)?;
    visited.insert(canon_src);
    copy_dir_recursive(src_root, dst_root, 0, &mut visited)
}

fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
) -> Result<usize> {
    if depth > 12 {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            // Skip symlinks so untrusted repos cannot smuggle out-of-tree files.
            continue;
        }
        let name = entry.file_name();
        if name == ".git" || name == SKILLS_METADATA_SIDECAR {
            continue;
        }
        let target = dst.join(&name);
        if ft.is_dir() {
            let canon = fs::canonicalize(&path)?;
            if !visited.insert(canon) {
                continue;
            }
            fs::create_dir_all(&target)?;
            count += copy_dir_recursive(&path, &target, depth + 1, visited)?;
        } else if ft.is_file() {
            fs::copy(&path, &target)?;
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_catalog_page_json() {
        let raw = r#"{
            "skills": [
                {
                    "source": "vercel-labs/skills",
                    "skillId": "find-skills",
                    "name": "find-skills",
                    "installs": 4926349,
                    "weeklyInstalls": [100, 200, 300],
                    "isOfficial": true
                }
            ],
            "total": 9641,
            "hasMore": true,
            "page": 0
        }"#;
        let page = parse_catalog_page_json(raw).unwrap();
        assert_eq!(page.total, 9641);
        assert!(page.has_more);
        assert_eq!(page.page, 0);
        assert_eq!(page.skills.len(), 1);
        assert_eq!(page.skills[0].id, "vercel-labs/skills/find-skills");
        assert!(page.skills[0].is_official);
        assert_eq!(page.skills[0].weekly_installs, vec![100, 200, 300]);
    }

    #[test]
    fn parses_search_result_json() {
        let raw = r#"{
            "query": "react",
            "searchType": "fuzzy",
            "skills": [
                {
                    "id": "vercel-labs/agent-skills/vercel-react-best-practices",
                    "source": "vercel-labs/agent-skills",
                    "skillId": "vercel-react-best-practices",
                    "name": "vercel-react-best-practices",
                    "installs": 1020830
                }
            ],
            "count": 1
        }"#;
        let res = parse_search_result_json(raw).unwrap();
        assert_eq!(res.query, "react");
        assert_eq!(res.search_type, "fuzzy");
        assert_eq!(res.skills.len(), 1);
        assert_eq!(res.skills[0].skill_id, "vercel-react-best-practices");
    }

    #[test]
    fn formats_install_counts() {
        assert_eq!(format_install_count(4_926_349), "4.9M");
        assert_eq!(format_install_count(979_800), "979.8K");
        assert_eq!(format_install_count(1_500), "1.5K");
        assert_eq!(format_install_count(842), "842");
    }

    #[test]
    fn parses_yaml_frontmatter_and_multiline_description() {
        let md = "---\nname: \"vercel-react-best-practices\"\ndescription: >\n  React performance\n  guidelines from Vercel.\n---\n\n# React Best Practices\n\nUse memo carefully.\n";
        let (name, desc, body) = parse_skill_frontmatter(md);
        assert_eq!(name.as_deref(), Some("vercel-react-best-practices"));
        assert_eq!(
            desc.as_deref(),
            Some("React performance guidelines from Vercel.")
        );
        assert!(body.starts_with("# React Best Practices"));
    }

    #[test]
    fn matches_prefixed_skill_by_frontmatter_name() {
        let tmp = tempfile::tempdir().unwrap();
        let skill_dir = tmp.path().join("repo-head/skills/react-best-practices");
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: vercel-react-best-practices\ndescription: Perf\n---\nBody\n",
        )
        .unwrap();

        let matched =
            find_matching_skill_dir(tmp.path(), "vercel-react-best-practices", "vercel-labs")
                .unwrap();
        assert_eq!(matched, skill_dir);
    }

    #[test]
    fn installs_scans_and_uninstalls_skill_safely() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src/my-skill");
        fs::create_dir_all(src_dir.join("references")).unwrap();
        fs::write(
            src_dir.join("SKILL.md"),
            "---\nname: my-skill\ndescription: Test skill\n---\nHello world\n",
        )
        .unwrap();
        fs::write(src_dir.join("references/guide.md"), "# Guide").unwrap();

        let omp_root = tmp.path().join("omp_skills");
        let entry = SkillEntry {
            id: "acme/skills/my-skill".into(),
            source: "acme/skills".into(),
            skill_id: "my-skill".into(),
            name: "my-skill".into(),
            installs: 1200,
            weekly_installs: vec![],
            is_official: false,
        };

        let outcome =
            install_from_local_skill_dir(&entry, &src_dir, &omp_root, "my-skill", OmpSkillScope::Global)
                .unwrap();
        assert_eq!(outcome.files_copied, 2);
        assert!(outcome.install_dir.join("SKILL.md").is_file());
        assert!(outcome.install_dir.join("references/guide.md").is_file());

        let scanned = scan_installed_omp_skills_in_roots(&[(
            omp_root.clone(),
            InstalledSkillLocation::OmpGlobal,
        )]);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].skill_id, "my-skill");
        assert_eq!(scanned[0].source.as_deref(), Some("acme/skills"));
        assert_eq!(scanned[0].description.as_deref(), Some("Test skill"));

        // Refuse deleting paths outside allowed roots.
        let outside = tmp.path().join("other");
        fs::create_dir_all(&outside).unwrap();
        assert!(uninstall_skill_in_allowed_roots(&outside, &[omp_root.clone()]).is_err());

        // Uninstall valid installed skill.
        uninstall_skill_in_allowed_roots(&outcome.install_dir, &[omp_root.clone()]).unwrap();
        assert!(!outcome.install_dir.exists());
    }

    #[test]
    fn rejects_traversal_in_skill_dir_name() {
        assert!(sanitize_skill_dir_name("..").is_err());
        assert!(sanitize_skill_dir_name(".").is_err());
        assert_eq!(sanitize_skill_dir_name("find-skills").unwrap(), "find-skills");
    }

    #[test]
    fn github_owner_repo_validation() {
        assert_eq!(
            parse_github_owner_repo("vercel-labs/agent-skills"),
            Some(("vercel-labs", "agent-skills"))
        );
        assert_eq!(parse_github_owner_repo("open.feishu.cn"), None);
        assert_eq!(parse_github_owner_repo("a/b/c"), None);
    }
}
