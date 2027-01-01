//! Filesystem tools (`read`, `write`, `edit`, `delete`) with Hashline anchors,
//! image attachments, TermEmu dirty-buffer awareness (`ClientFsBridge`), and post-edit LSP diagnostics.

use crate::hashline::{HashlineOp, apply_exact_replace, apply_hashline_ops, format_lines_with_hashlines};
use async_trait::async_trait;
use base64::Engine;
use emu_core::{
    Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolSideEffect, ToolSpec,
};
use emu_llm::ImageAttachment;
use emu_protocol::acp::ToolCallDiff;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn resolve_path(cwd: &Path, raw: &str) -> PathBuf {
    let p = if let Some(rest) = raw.strip_prefix("~/") {
        dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    };
    if p.is_absolute() { p } else { cwd.join(p) }
}

pub struct ReadTool;

#[async_trait]
impl Tool for ReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read".into(),
            category: ToolCategory::Read,
            description: "Read a file with content-hashed line anchors (`LINE:HASH| code`) for safe Hashline editing, or inspect an image file.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path (relative to workspace or absolute)" },
                    "offset": { "type": "integer", "description": "1-based starting line number (default 1)" },
                    "limit": { "type": "integer", "description": "Maximum lines to return (default 250)" }
                },
                "required": ["path"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw_path) = input
            .get("path")
            .or_else(|| input.get("file_path"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("missing required `path` parameter");
        };
        let path = resolve_path(&ctx.cwd, raw_path);
        let offset = input.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
        let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(250).clamp(1, 2000) as usize;

        // Check TermEmu dirty editor buffer first via optional ACP `fs/read_text_file` bridge!
        if let Some(ref cfs) = ctx.client_fs
            && let Some((text, dirty)) = cfs.read_text_file(&path.to_string_lossy()).await
        {
            let mut formatted = format_lines_with_hashlines(&text, offset, limit);
            if dirty {
                formatted.insert_str(0, "[Note: reading unsaved dirty buffer from TermEmu Code Editor]\n");
            }
            return ToolOutput::ok(formatted);
        }

        if path.is_dir() {
            let mut entries = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&path) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let suffix = if e.path().is_dir() { "/" } else { "" };
                    entries.push(format!("{name}{suffix}"));
                }
            }
            entries.sort();
            return ToolOutput::ok(format!("Directory `{}`:\n{}", path.display(), entries.join("\n")));
        }

        // Image files -> multimodal ImageAttachment
        if let Some(ext) = path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase())
            && let Some(mime) = match ext.as_str() {
                "png" => Some("image/png"),
                "jpg" | "jpeg" => Some("image/jpeg"),
                "webp" => Some("image/webp"),
                "gif" => Some("image/gif"),
                _ => None,
            }
        {
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    return ToolOutput {
                        content: format!("Loaded image `{}` ({} bytes)", path.display(), bytes.len()),
                        is_error: false,
                        images: vec![ImageAttachment {
                            media_type: mime.to_string(),
                            data_base64: b64,
                        }],
                        ..Default::default()
                    };
                }
                Err(e) => return ToolOutput::err(format!("failed to read image: {e}")),
            }
        }

        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(format!("failed to read `{}`: {e}", path.display())),
        };
        if bytes.iter().take(4096).any(|&b| b == 0) {
            return ToolOutput::err(format!("`{}` appears to be a binary file ({} bytes)", path.display(), bytes.len()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let formatted = format_lines_with_hashlines(&text, offset, limit);
        ToolOutput {
            content: formatted,
            is_error: false,
            meta: json!({ "path": path.to_string_lossy() }),
            ..Default::default()
        }
    }
}

pub struct WriteTool;

#[async_trait]
impl Tool for WriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write".into(),
            category: ToolCategory::Edit,
            description: "Create or overwrite a file with full contents (emits diff for TermEmu DiffReview & Checkpoints).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw_path) = input
            .get("path")
            .or_else(|| input.get("file_path"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("missing `path`");
        };
        let Some(content) = input.get("content").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `content`");
        };
        let path = resolve_path(&ctx.cwd, raw_path);
        let old_text = std::fs::read_to_string(&path).ok();

        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            return ToolOutput::err(format!("failed to create directories: {e}"));
        }

        if let Some(ref cfs) = ctx.client_fs
            && let Some(res) = cfs.write_text_file(&path.to_string_lossy(), content).await
        {
            if let Err(e) = res {
                return ToolOutput::err(format!("client fs write failed: {e}"));
            }
        } else if let Err(e) = std::fs::write(&path, content) {
            return ToolOutput::err(format!("failed to write `{}`: {e}", path.display()));
        }

        let mut msg = format!("Wrote `{}` ({} bytes)", path.display(), content.len());
        if let Some(ref hook) = ctx.post_edit
            && let Some(diags) = hook.after_edit(&path).await
        {
            msg.push_str("\n\nLSP Diagnostics:\n");
            msg.push_str(&diags);
        }

        ToolOutput {
            content: msg,
            is_error: false,
            diffs: vec![ToolCallDiff {
                path: path.to_string_lossy().into_owned(),
                old_text,
                new_text: content.to_string(),
            }],
            meta: json!({ "path": path.to_string_lossy() }),
            ..Default::default()
        }
    }
}

pub struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit".into(),
            category: ToolCategory::Edit,
            description: "Atomically edit a file using Hashline anchors (`edits`: replace_range/insert_after/delete_range with `LINE:HASH`) or exact `old_text`/`new_text` fallback.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "edits": {
                        "type": "array",
                        "description": "Preferred: Hashline anchored ops (`replace_range`, `insert_after`, `delete_range`)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": { "type": "string", "enum": ["replace_range", "insert_after", "delete_range"] },
                                "start": { "type": "string" },
                                "end": { "type": "string" },
                                "anchor": { "type": "string" },
                                "content": { "type": "string" }
                            }
                        }
                    },
                    "old_text": { "type": "string", "description": "Fallback exact target string" },
                    "new_text": { "type": "string", "description": "Fallback replacement string" },
                    "replace_all": { "type": "boolean" }
                },
                "required": ["path"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw_path) = input
            .get("path")
            .or_else(|| input.get("file_path"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("missing `path`");
        };
        let path = resolve_path(&ctx.cwd, raw_path);
        let original = if let Some(ref cfs) = ctx.client_fs
            && let Some((buf, _)) = cfs.read_text_file(&path.to_string_lossy()).await
        {
            buf
        } else {
            match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => return ToolOutput::err(format!("failed to read `{}`: {e}", path.display())),
            }
        };

        let updated = if let Some(edits_val) = input.get("edits") {
            let ops: Vec<HashlineOp> = match serde_json::from_value(edits_val.clone()) {
                Ok(o) => o,
                Err(e) => return ToolOutput::err(format!("invalid `edits` array: {e}")),
            };
            match apply_hashline_ops(&original, &ops) {
                Ok(s) => s,
                Err(e) => return ToolOutput::err(e.to_string()),
            }
        } else if let (Some(old_t), Some(new_t)) = (
            input.get("old_text").or_else(|| input.get("old_string")).and_then(|v| v.as_str()),
            input.get("new_text").or_else(|| input.get("new_string")).and_then(|v| v.as_str()),
        ) {
            let replace_all = input.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
            match apply_exact_replace(&original, old_t, new_t, replace_all) {
                Ok(s) => s,
                Err(e) => return ToolOutput::err(e.to_string()),
            }
        } else {
            return ToolOutput::err("provide either `edits` (Hashline ops) or `old_text` + `new_text`");
        };

        if let Some(ref cfs) = ctx.client_fs
            && let Some(res) = cfs.write_text_file(&path.to_string_lossy(), &updated).await
        {
            if let Err(e) = res {
                return ToolOutput::err(format!("client fs write failed: {e}"));
            }
        } else if let Err(e) = std::fs::write(&path, &updated) {
            return ToolOutput::err(format!("failed to write `{}`: {e}", path.display()));
        }

        let mut msg = format!("Edited `{}` successfully.", path.display());
        if let Some(ref hook) = ctx.post_edit
            && let Some(diags) = hook.after_edit(&path).await
        {
            msg.push_str("\n\nLSP Diagnostics:\n");
            msg.push_str(&diags);
        }

        ToolOutput {
            content: msg,
            is_error: false,
            diffs: vec![ToolCallDiff {
                path: path.to_string_lossy().into_owned(),
                old_text: Some(original),
                new_text: updated,
            }],
            meta: json!({ "path": path.to_string_lossy() }),
            ..Default::default()
        }
    }
}

pub struct DeleteTool;

#[async_trait]
impl Tool for DeleteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "delete".into(),
            category: ToolCategory::Edit,
            description: "Delete a file from the workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::Destructive,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(raw_path) = input.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing `path`");
        };
        let path = resolve_path(&ctx.cwd, raw_path);
        let old_text = std::fs::read_to_string(&path).ok();
        match std::fs::remove_file(&path) {
            Ok(()) => ToolOutput {
                content: format!("Deleted `{}`", path.display()),
                is_error: false,
                diffs: vec![ToolCallDiff {
                    path: path.to_string_lossy().into_owned(),
                    old_text,
                    new_text: String::new(),
                }],
                meta: json!({ "path": path.to_string_lossy() }),
                ..Default::default()
            },
            Err(e) => ToolOutput::err(format!("failed to delete `{}`: {e}", path.display())),
        }
    }
}
