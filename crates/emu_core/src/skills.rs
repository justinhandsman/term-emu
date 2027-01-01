//! `SKILL.md` discovery & lazy on-demand loader scanning `.emu`, `.agents`, and `.omp` paths.

use crate::prompt::SkillIndexItem;
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SkillDescriptor {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

pub struct SkillRegistry {
    cwd: PathBuf,
    skills: RwLock<BTreeMap<String, SkillDescriptor>>,
}

impl SkillRegistry {
    pub fn discover(cwd: PathBuf) -> Self {
        let reg = Self {
            cwd,
            skills: RwLock::new(BTreeMap::new()),
        };
        reg.reload();
        reg
    }

    pub fn reload(&self) {
        let mut found = BTreeMap::new();
        let mut roots = Vec::new();
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join(".omp").join("agent").join("skills"));
            roots.push(home.join(".agents").join("skills"));
            roots.push(home.join(".emu").join("skills"));
        }
        // Project skills override global skills with the same name
        roots.push(self.cwd.join(".omp").join("skills"));
        roots.push(self.cwd.join(".agents").join("skills"));
        roots.push(self.cwd.join(".emu").join("skills"));

        for root in roots {
            scan_skill_dir(&root, &mut found);
        }
        *self.skills.write() = found;
    }

    pub fn list(&self) -> Vec<SkillDescriptor> {
        self.skills.read().values().cloned().collect()
    }

    pub fn index_items(&self) -> Vec<SkillIndexItem> {
        self.skills
            .read()
            .values()
            .map(|s| SkillIndexItem {
                name: s.name.clone(),
                description: s.description.clone(),
            })
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<SkillDescriptor> {
        self.skills.read().get(name).cloned()
    }

    pub fn load_body(&self, name: &str) -> Option<(SkillDescriptor, String)> {
        let desc = self.get(name)?;
        let raw = std::fs::read_to_string(&desc.path).ok()?;
        let capped: String = raw.chars().take(32_768).collect();
        Some((desc, capped))
    }
}

fn scan_skill_dir(root: &Path, out: &mut BTreeMap<String, SkillDescriptor>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let skill_md = p.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let fallback_name = entry.file_name().to_string_lossy().into_owned();
        let (name, description) = parse_skill_frontmatter(&raw, &fallback_name);
        out.insert(
            name.clone(),
            SkillDescriptor {
                name,
                description,
                path: skill_md,
            },
        );
    }
}

fn parse_skill_frontmatter(raw: &str, fallback_name: &str) -> (String, String) {
    let mut name = fallback_name.to_string();
    let mut desc = String::new();
    if let Some(rest) = raw.strip_prefix("---")
        && let Some((fm, _)) = rest.split_once("\n---")
    {
        for line in fm.lines() {
            let trimmed = line.trim();
            if let Some(v) = trimmed.strip_prefix("name:") {
                let cleaned = v.trim().trim_matches('"').trim_matches('\'');
                if !cleaned.is_empty() {
                    name = cleaned.to_string();
                }
            } else if let Some(v) = trimmed.strip_prefix("description:") {
                let cleaned = v.trim().trim_matches('"').trim_matches('\'');
                if !cleaned.is_empty() && cleaned != ">-" && cleaned != ">" {
                    desc = cleaned.to_string();
                }
            } else if desc.is_empty() && trimmed.starts_with(|c: char| c.is_alphanumeric()) {
                // Multi-line YAML description continuation
                if !trimmed.contains(':') {
                    desc = trimmed.to_string();
                }
            }
        }
    }
    if desc.is_empty() {
        desc = "Custom workspace skill".to_string();
    }
    (name, desc)
}
