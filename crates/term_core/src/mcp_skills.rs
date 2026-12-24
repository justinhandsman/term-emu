use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const SKILL_BODY_PREVIEW_MAX_CHARS: usize = 1200;

/// Scope indicating whether an MCP server or skill came from the current project or user home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigScope {
    Project,
    User,
}

impl ConfigScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::User => "User",
        }
    }
}

/// Connection transport for a configured Model Context Protocol (MCP) server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpTransport {
    Stdio { command: String, args: Vec<String> },
    Http { url: String },
}

/// Discovered MCP server configuration entry across project and user config files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    pub name: String,
    pub source: String,
    pub scope: ConfigScope,
    pub transport: McpTransport,
    pub enabled: bool,
}

/// Discovered `SKILL.md` agent skill definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub scope: ConfigScope,
    pub source_dir: String,
    pub path: PathBuf,
    pub body_preview: String,
}

/// Discovers MCP servers from project and user configuration files:
/// - `<project>/.mcp.json`
/// - `~/.claude.json`
/// - `~/.config/claude/claude_desktop_config.json`
/// - `~/Library/Application Support/Claude/claude_desktop_config.json`
///
/// Deduplicates by `(scope, name)` while preserving first-seen definitions.
pub fn discover_mcp_servers(project_root: Option<&Path>) -> Vec<McpServerEntry> {
    let mut candidates: Vec<(PathBuf, String, ConfigScope)> = Vec::new();

    if let Some(root) = project_root {
        candidates.push((
            root.join(".mcp.json"),
            ".mcp.json".to_string(),
            ConfigScope::Project,
        ));
    }

    if let Some(home) = dirs::home_dir() {
        candidates.push((
            home.join(".claude.json"),
            "~/.claude.json".to_string(),
            ConfigScope::User,
        ));
        candidates.push((
            home.join(".config")
                .join("claude")
                .join("claude_desktop_config.json"),
            "~/.config/claude/claude_desktop_config.json".to_string(),
            ConfigScope::User,
        ));
        candidates.push((
            home.join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
            "~/Library/Application Support/Claude/claude_desktop_config.json".to_string(),
            ConfigScope::User,
        ));
    }

    let mut seen: HashSet<(ConfigScope, String)> = HashSet::new();
    let mut results = Vec::new();

    for (path, source, scope) in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for entry in parse_mcp_config_json(&raw, &source, scope) {
            if seen.insert((entry.scope, entry.name.clone())) {
                results.push(entry);
            }
        }
    }

    results.sort_by(|a, b| {
        a.scope
            .cmp(&b.scope)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    results
}

fn parse_mcp_config_json(raw: &str, source: &str, scope: ConfigScope) -> Vec<McpServerEntry> {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for (name, spec) in servers {
        let Some(obj) = spec.as_object() else {
            continue;
        };
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            continue;
        }

        let transport = if let Some(command) = obj
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let args = obj
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            McpTransport::Stdio {
                command: command.to_string(),
                args,
            }
        } else if let Some(url) = obj
            .get("url")
            .or_else(|| obj.get("serverUrl"))
            .or_else(|| obj.get("httpUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            McpTransport::Http {
                url: url.to_string(),
            }
        } else {
            continue;
        };

        let disabled = obj
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let enabled = obj
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(!disabled);

        entries.push(McpServerEntry {
            name: trimmed_name.to_string(),
            source: source.to_string(),
            scope,
            transport,
            enabled,
        });
    }
    entries
}

/// Discovers `SKILL.md` skills across project and user directories:
/// - `<project>/.agents/skills/*/SKILL.md`
/// - `<project>/.claude/skills/*/SKILL.md`
/// - `~/.agents/skills/*/SKILL.md`
/// - `~/.claude/skills/*/SKILL.md`
///
/// Deduplicates by `name` (project scope overrides user scope) and sorts alphabetically.
pub fn discover_skills(project_root: Option<&Path>) -> Vec<SkillEntry> {
    let mut scan_roots: Vec<(PathBuf, String, ConfigScope)> = Vec::new();

    if let Some(root) = project_root {
        scan_roots.push((
            root.join(".agents").join("skills"),
            ".agents/skills".to_string(),
            ConfigScope::Project,
        ));
        scan_roots.push((
            root.join(".claude").join("skills"),
            ".claude/skills".to_string(),
            ConfigScope::Project,
        ));
    }

    if let Some(home) = dirs::home_dir() {
        scan_roots.push((
            home.join(".agents").join("skills"),
            "~/.agents/skills".to_string(),
            ConfigScope::User,
        ));
        scan_roots.push((
            home.join(".claude").join("skills"),
            "~/.claude/skills".to_string(),
            ConfigScope::User,
        ));
    }

    let mut seen_names: HashSet<String> = HashSet::new();
    let mut skills = Vec::new();

    for (dir, source_dir, scope) in scan_roots {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();

        for subdir in subdirs {
            let skill_path = subdir.join("SKILL.md");
            if !skill_path.is_file() {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&skill_path) else {
                continue;
            };
            let fallback_name = subdir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("skill")
                .to_string();
            let (name, description, body_preview) = parse_skill_markdown(&raw, &fallback_name);
            if seen_names.insert(name.clone()) {
                skills.push(SkillEntry {
                    name,
                    description,
                    scope,
                    source_dir: source_dir.clone(),
                    path: skill_path,
                    body_preview,
                });
            }
        }
    }

    skills.sort_by_key(|s| s.name.to_lowercase());
    skills
}

fn parse_skill_markdown(raw: &str, fallback_name: &str) -> (String, String, String) {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let body: &str;

    let mut lines = cleaned.lines();
    if lines.next().is_some_and(|first| first.trim() == "---") {
        let mut fm_lines = Vec::new();
        let mut closing_found = false;
        let mut body_offset = 0usize;

        // Compute line byte offsets accurately to slice the remaining body cleanly.
        let mut line_iter = cleaned.split_inclusive('\n');
        if let Some(first) = line_iter.next() {
            body_offset += first.len();
        }
        for line in line_iter {
            body_offset += line.len();
            let trimmed = line.trim();
            if trimmed == "---" || trimmed == "..." {
                closing_found = true;
                break;
            }
            fm_lines.push(line.trim_end_matches(['\r', '\n']));
        }

        if closing_found {
            parse_frontmatter_fields(&fm_lines, &mut name, &mut description);
            body = cleaned.get(body_offset..).unwrap_or("").trim();
        } else {
            body = cleaned.trim();
        }
    } else {
        body = cleaned.trim();
    }

    let resolved_name = name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_name.to_string());
    let resolved_desc = description.map(|s| s.trim().to_string()).unwrap_or_default();
    let body_preview: String = body.chars().take(SKILL_BODY_PREVIEW_MAX_CHARS).collect();

    (resolved_name, resolved_desc, body_preview)
}

fn parse_frontmatter_fields(
    lines: &[&str],
    name: &mut Option<String>,
    description: &mut Option<String>,
) {
    let mut idx = 0usize;
    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        if let Some((key, rest)) = trimmed.split_once(':') {
            let key_lower = key.trim().to_ascii_lowercase();
            let value_raw = rest.trim();

            let value = if matches!(value_raw, "|" | ">" | "|-" | ">-" | "|+" | ">+")
                || value_raw.is_empty()
            {
                let mut block = Vec::new();
                while idx + 1 < lines.len() {
                    let next = lines[idx + 1];
                    if next.starts_with(' ') || next.starts_with('\t') {
                        block.push(next.trim());
                        idx += 1;
                    } else if next.trim().is_empty() {
                        idx += 1;
                    } else {
                        break;
                    }
                }
                block.join(" ")
            } else {
                unquote_yaml_scalar(value_raw)
            };

            match key_lower.as_str() {
                "name" if !value.is_empty() => *name = Some(value),
                "description" if !value.is_empty() => *description = Some(value),
                _ => {}
            }
        }
        idx += 1;
    }
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}
