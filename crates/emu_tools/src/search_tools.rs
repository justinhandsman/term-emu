//! In-process ripgrep-grade `grep` and `glob` powered by `ignore` + `globset` + `regex`
//! (zero fork/exec overhead, respects `.gitignore`).

use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use globset::Glob;
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct GlobTool;

#[async_trait]
impl Tool for GlobTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "glob".into(),
            category: ToolCategory::Search,
            description: "Fast `.gitignore`-aware file finder matching a glob pattern.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern e.g. `**/*.rs`" },
                    "path": { "type": "string", "description": "Optional root directory" },
                    "limit": { "type": "integer", "description": "Max results (default 200)" }
                },
                "required": ["pattern"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(pattern) = input.get("pattern").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `pattern`");
        };
        let matcher = match Glob::new(pattern).map(|g| g.compile_matcher()) {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(format!("invalid glob `{pattern}`: {e}")),
        };
        let root = input
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| {
                let pb = PathBuf::from(p);
                if pb.is_absolute() { pb } else { ctx.cwd.join(pb) }
            })
            .unwrap_or_else(|| ctx.cwd.clone());
        let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(200).clamp(1, 2000) as usize;

        let res = tokio::task::spawn_blocking(move || {
            let mut hits = Vec::new();
            for entry in WalkBuilder::new(&root).hidden(false).git_ignore(true).build().flatten() {
                if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&root)
                    .unwrap_or_else(|_| entry.path());
                if matcher.is_match(rel)
                    || entry
                        .path()
                        .file_name()
                        .map(|n| matcher.is_match(n))
                        .unwrap_or(false)
                {
                    hits.push(rel.to_string_lossy().into_owned());
                    if hits.len() >= limit {
                        break;
                    }
                }
            }
            hits.sort();
            hits
        })
        .await;

        match res {
            Ok(hits) => {
                let count = hits.len();
                ToolOutput {
                    content: if hits.is_empty() {
                        format!("No files matched `{pattern}`.")
                    } else {
                        hits.join("\n")
                    },
                    is_error: false,
                    meta: json!({ "totalFiles": count, "matchCount": count }),
                    ..Default::default()
                }
            }
            Err(e) => ToolOutput::err(format!("glob task error: {e}")),
        }
    }
}

pub struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "grep".into(),
            category: ToolCategory::Search,
            description: "Fast in-process `.gitignore`-aware regex search across workspace files.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern to search" },
                    "path": { "type": "string", "description": "Optional directory or file path" },
                    "glob": { "type": "string", "description": "Optional filename glob filter e.g. `*.rs`" },
                    "case_insensitive": { "type": "boolean" },
                    "limit": { "type": "integer", "description": "Max match lines (default 150)" }
                },
                "required": ["pattern"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(pattern) = input.get("pattern").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `pattern`");
        };
        let case_insensitive = input
            .get("case_insensitive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let re = match RegexBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .build()
        {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(format!("invalid regex `{pattern}`: {e}")),
        };
        let file_glob = match input.get("glob").and_then(|v| v.as_str()) {
            Some(g) => match Glob::new(g).map(|gl| gl.compile_matcher()) {
                Ok(m) => Some(m),
                Err(e) => return ToolOutput::err(format!("invalid glob `{g}`: {e}")),
            },
            None => None,
        };
        let root = input
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| {
                let pb = PathBuf::from(p);
                if pb.is_absolute() { pb } else { ctx.cwd.join(pb) }
            })
            .unwrap_or_else(|| ctx.cwd.clone());
        let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(150).clamp(1, 1000) as usize;

        let res = tokio::task::spawn_blocking(move || {
            let mut lines_out = Vec::new();
            let mut matched_files = 0usize;
            for entry in WalkBuilder::new(&root).hidden(false).git_ignore(true).build().flatten() {
                if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    continue;
                }
                let path = entry.path();
                let rel = path.strip_prefix(&root).unwrap_or(path);
                if let Some(ref fg) = file_glob
                    && !fg.is_match(rel)
                    && !path.file_name().map(|n| fg.is_match(n)).unwrap_or(false)
                {
                    continue;
                }
                let Ok(bytes) = std::fs::read(path) else {
                    continue;
                };
                if bytes.len() > 2 * 1024 * 1024 || memchr::memchr(0, &bytes[..bytes.len().min(4096)]).is_some() {
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    continue;
                };
                let mut file_hit = false;
                for (i, line) in text.lines().enumerate() {
                    if re.is_match(line) {
                        file_hit = true;
                        let clipped: String = line.chars().take(240).collect();
                        lines_out.push(format!("{}:{}: {}", rel.display(), i + 1, clipped));
                        if lines_out.len() >= limit {
                            break;
                        }
                    }
                }
                if file_hit {
                    matched_files += 1;
                }
                if lines_out.len() >= limit {
                    break;
                }
            }
            (lines_out, matched_files)
        })
        .await;

        match res {
            Ok((hits, files)) => {
                let count = hits.len();
                ToolOutput {
                    content: if hits.is_empty() {
                        format!("No matches for `{pattern}`.")
                    } else {
                        hits.join("\n")
                    },
                    is_error: false,
                    meta: json!({
                        "totalMatches": count,
                        "matchCount": count,
                        "totalFiles": files
                    }),
                    ..Default::default()
                }
            }
            Err(e) => ToolOutput::err(format!("grep task error: {e}")),
        }
    }
}
