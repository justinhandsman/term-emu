//! In-process Tree-sitter AST engine providing token-efficient `ast_outline`,
//! structural `ast_search`, and preview-first `ast_rewrite` across Rust, TypeScript/TSX,
//! JavaScript, Python, and C.

use async_trait::async_trait;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use emu_protocol::acp::ToolCallDiff;
use ignore::WalkBuilder;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tree_sitter::{Language, Node, Parser};

pub fn language_for_path(path: &Path) -> Option<(&'static str, Language)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some(("rust", tree_sitter_rust::LANGUAGE.into())),
        "ts" => Some(("typescript", tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())),
        "tsx" => Some(("tsx", tree_sitter_typescript::LANGUAGE_TSX.into())),
        "js" | "jsx" | "mjs" | "cjs" => Some(("javascript", tree_sitter_javascript::LANGUAGE.into())),
        "py" => Some(("python", tree_sitter_python::LANGUAGE.into())),
        "c" | "h" => Some(("c", tree_sitter_c::LANGUAGE.into())),
        _ => None,
    }
}

pub fn extract_outline(path: &Path, source: &str) -> Result<Vec<String>, String> {
    let (_, lang) = language_for_path(path)
        .ok_or_else(|| format!("unsupported AST language for `{}`", path.display()))?;
    let mut parser = Parser::new();
    parser.set_language(&lang).map_err(|e| e.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| "Tree-sitter parse failed".to_string())?;
    let mut out = Vec::new();
    collect_outline(tree.root_node(), source, 0, &mut out);
    Ok(out)
}

fn collect_outline(node: Node, src: &str, depth: usize, out: &mut Vec<String>) {
    let kind = node.kind();
    let interesting = matches!(
        kind,
        "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "impl_item"
            | "mod_item"
            | "type_item"
            | "const_item"
            | "function_declaration"
            | "class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "method_definition"
            | "function_definition"
            | "class_definition"
    );
    if interesting {
        let start_line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        let sig = node
            .utf8_text(src.as_bytes())
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .trim();
        let indent = "  ".repeat(depth);
        out.push(format!("{indent}L{start_line}-L{end_line} [{kind}] {sig}"));
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            collect_outline(child, src, depth + 1, out);
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_outline(child, src, depth, out);
    }
}

pub struct AstOutlineTool;

#[async_trait]
impl Tool for AstOutlineTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ast_outline".into(),
            category: ToolCategory::Read,
            description: "Extract a compact Tree-sitter structural symbol outline (functions, structs, traits, impls, classes) with line ranges to inspect large files without wasting context tokens.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw) = input.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `path`");
        };
        let path = {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { ctx.cwd.join(p) }
        };
        let src = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => return ToolOutput::err(format!("cannot read `{}`: {e}", path.display())),
        };
        match extract_outline(&path, &src) {
            Ok(lines) if lines.is_empty() => ToolOutput::ok("No top-level symbols found."),
            Ok(lines) => ToolOutput::ok(lines.join("\n")),
            Err(e) => ToolOutput::err(e),
        }
    }
}

pub struct AstSearchTool;

#[async_trait]
impl Tool for AstSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ast_search".into(),
            category: ToolCategory::Search,
            description: "Structural Tree-sitter AST search by syntax node kind (e.g. `call_expression`, `function_item`, `struct_item`) and optional text substring filter across files.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "node_kind": { "type": "string", "description": "Tree-sitter AST node kind" },
                    "contains": { "type": "string", "description": "Optional substring required inside matching AST node" },
                    "path": { "type": "string", "description": "Optional file or directory" },
                    "limit": { "type": "integer" }
                },
                "required": ["node_kind"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(node_kind) = input.get("node_kind").and_then(|v| v.as_str()).map(ToString::to_string) else {
            return ToolOutput::err("missing `node_kind`");
        };
        let contains = input.get("contains").and_then(|v| v.as_str()).map(ToString::to_string);
        let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 500) as usize;
        let root = input
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| {
                let pb = PathBuf::from(p);
                if pb.is_absolute() { pb } else { ctx.cwd.join(pb) }
            })
            .unwrap_or_else(|| ctx.cwd.clone());

        let res = tokio::task::spawn_blocking(move || {
            let mut hits = Vec::new();
            let mut parser = Parser::new();
            for entry in WalkBuilder::new(&root).git_ignore(true).build().flatten() {
                if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    continue;
                }
                let path = entry.path();
                let Some((_, lang)) = language_for_path(path) else {
                    continue;
                };
                if parser.set_language(&lang).is_err() {
                    continue;
                }
                let Ok(src) = std::fs::read_to_string(path) else {
                    continue;
                };
                let Some(tree) = parser.parse(&src, None) else {
                    continue;
                };
                let rel = path.strip_prefix(&root).unwrap_or(path);
                walk_search(
                    tree.root_node(),
                    &src,
                    rel,
                    &node_kind,
                    contains.as_deref(),
                    limit,
                    &mut hits,
                );
                if hits.len() >= limit {
                    break;
                }
            }
            hits
        })
        .await;

        match res {
            Ok(hits) if hits.is_empty() => ToolOutput::ok("No structural AST matches."),
            Ok(hits) => ToolOutput::ok(hits.join("\n")),
            Err(e) => ToolOutput::err(format!("ast_search error: {e}")),
        }
    }
}

fn walk_search(
    node: Node,
    src: &str,
    rel: &Path,
    kind: &str,
    contains: Option<&str>,
    limit: usize,
    out: &mut Vec<String>,
) {
    if out.len() >= limit {
        return;
    }
    if node.kind() == kind
        && let Ok(txt) = node.utf8_text(src.as_bytes())
        && contains.map(|c| txt.contains(c)).unwrap_or(true)
    {
        let line = node.start_position().row + 1;
        let first = txt.lines().next().unwrap_or("").trim();
        out.push(format!("{}:{}: {}", rel.display(), line, first));
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_search(child, src, rel, kind, contains, limit, out);
    }
}

pub struct AstRewriteTool;

#[async_trait]
impl Tool for AstRewriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ast_rewrite".into(),
            category: ToolCategory::Edit,
            description: "Safely rewrite matching Tree-sitter AST nodes in a file (supports `dry_run` preview and emits DiffReview diffs).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "node_kind": { "type": "string" },
                    "match_text": { "type": "string" },
                    "replacement": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                },
                "required": ["path", "node_kind", "match_text", "replacement"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw) = input.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `path`");
        };
        let Some(node_kind) = input.get("node_kind").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `node_kind`");
        };
        let Some(match_text) = input.get("match_text").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `match_text`");
        };
        let Some(replacement) = input.get("replacement").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `replacement`");
        };
        let dry_run = input.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);

        let path = {
            let p = PathBuf::from(raw);
            if p.is_absolute() { p } else { ctx.cwd.join(p) }
        };
        let Some((_, lang)) = language_for_path(&path) else {
            return ToolOutput::err(format!("unsupported AST language for `{}`", path.display()));
        };
        let orig = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => return ToolOutput::err(format!("read failed: {e}")),
        };
        let mut parser = Parser::new();
        if let Err(e) = parser.set_language(&lang) {
            return ToolOutput::err(e.to_string());
        }
        let Some(tree) = parser.parse(&orig, None) else {
            return ToolOutput::err("parse failed");
        };

        let mut spans: Vec<(usize, usize)> = Vec::new();
        collect_exact_nodes(tree.root_node(), &orig, node_kind, match_text, &mut spans);
        if spans.is_empty() {
            return ToolOutput::ok("No matching AST nodes found; file unchanged.");
        }
        spans.sort_by(|a, b| b.0.cmp(&a.0));
        let mut updated = orig.clone();
        for (s, e) in &spans {
            updated.replace_range(*s..*e, replacement);
        }

        if dry_run {
            return ToolOutput {
                content: format!(
                    "Dry run: would rewrite {} `{node_kind}` node(s) in `{}`.",
                    spans.len(),
                    path.display()
                ),
                is_error: false,
                diffs: vec![ToolCallDiff {
                    path: path.to_string_lossy().into_owned(),
                    old_text: Some(orig),
                    new_text: updated,
                }],
                ..Default::default()
            };
        }

        if let Err(e) = std::fs::write(&path, &updated) {
            return ToolOutput::err(format!("write failed: {e}"));
        }
        ToolOutput {
            content: format!("Rewrote {} `{node_kind}` node(s) in `{}`.", spans.len(), path.display()),
            is_error: false,
            diffs: vec![ToolCallDiff {
                path: path.to_string_lossy().into_owned(),
                old_text: Some(orig),
                new_text: updated,
            }],
            ..Default::default()
        }
    }
}

fn collect_exact_nodes(
    node: Node,
    src: &str,
    kind: &str,
    match_text: &str,
    out: &mut Vec<(usize, usize)>,
) {
    if node.kind() == kind && node.utf8_text(src.as_bytes()).ok() == Some(match_text) {
        out.push((node.start_byte(), node.end_byte()));
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_exact_nodes(child, src, kind, match_text, out);
    }
}
