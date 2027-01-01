//! Phased Todo/Plan tools, full-content Plan Review (`exit_plan_mode`), structured
//! `ask_user` elicitation, canonical shared `memory`, and subagent/IRC tools.

use async_trait::async_trait;
use emu_core::{
    SubagentManager, SubagentTaskSpec, Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput,
    ToolSideEffect, ToolSpec, irc::IrcBus,
};
use emu_protocol::acp::PlanEntryWire;
use emu_protocol::config_schema::ModelRole;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct TodoWriteTool;

#[async_trait]
impl Tool for TodoWriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "todo_write".into(),
            category: ToolCategory::Todo,
            description: "Update the structured task plan shown live in TermEmu's AgentPane and CLI HUD.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "entries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "content": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed", "cancelled"] },
                                "phase": { "type": "string" }
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["entries"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
        let entries: Vec<PlanEntryWire> = input
            .get("entries")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let count = entries.len();
        ToolOutput {
            content: format!("Updated plan with {count} entries."),
            is_error: false,
            plan_entries: Some(entries),
            ..Default::default()
        }
    }
}

pub struct ExitPlanModeTool;

#[async_trait]
impl Tool for ExitPlanModeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "exit_plan_mode".into(),
            category: ToolCategory::Ask,
            description: "Present the full, untruncated Markdown implementation plan for user review & approval (wires directly into TermEmu's rich Plan Review card).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "plan_content": { "type": "string", "description": "Full Markdown plan content" },
                    "plan_file_path": { "type": "string", "description": "Optional path to plan file" }
                },
                "required": ["plan_content"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let title = input
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Implementation Plan")
            .to_string();
        let plan_content = input
            .get("plan_content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let plan_file_path = input
            .get("plan_file_path")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);

        let Some(ref bridge) = ctx.elicitation else {
            return ToolOutput::ok("Plan ready (non-interactive mode; auto-proceeding).");
        };

        let schema = json!({
            "type": "object",
            "properties": {
                "decision": {
                    "type": "string",
                    "title": "Plan Review",
                    "oneOf": [
                        { "const": "approve", "title": "Approve and execute" },
                        { "const": "refine", "title": "Refine plan" }
                    ]
                },
                "feedback": {
                    "type": "string",
                    "title": "Optional feedback or adjustments"
                }
            },
            "required": ["decision"]
        });
        let meta = json!({
            "title": title,
            "planContent": plan_content,
            "planFilePath": plan_file_path,
        });

        match bridge
            .elicit(format!("Review plan: {title}"), schema, Some(meta))
            .await
        {
            Ok(resp) => ToolOutput {
                content: serde_json::to_string_pretty(&resp).unwrap_or_default(),
                is_error: false,
                meta: json!({
                    "title": title,
                    "planContent": plan_content,
                    "planFilePath": plan_file_path,
                    "response": resp
                }),
                ..Default::default()
            },
            Err(e) => ToolOutput::err(format!("plan review elicitation failed: {e}")),
        }
    }
}

pub struct AskUserTool;

#[async_trait]
impl Tool for AskUserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ask_user".into(),
            category: ToolCategory::Ask,
            description: "Ask the user a structured question (renders native Q&A form in TermEmu or interactive prompt in CLI).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "message": { "type": "string" },
                    "schema": { "type": "object", "description": "JSON Schema object for requested answer fields" }
                },
                "required": ["message", "schema"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let message = input
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Please clarify")
            .to_string();
        let schema = input
            .get("schema")
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": { "answer": { "type": "string" } } }));
        let Some(ref bridge) = ctx.elicitation else {
            return ToolOutput::err("interactive elicitation is unavailable in headless mode");
        };
        match bridge.elicit(message, schema, None).await {
            Ok(val) => ToolOutput::ok(serde_json::to_string_pretty(&val).unwrap_or_default()),
            Err(e) => ToolOutput::err(format!("ask_user failed: {e}")),
        }
    }
}

pub struct MemoryTool;

impl MemoryTool {
    fn memory_root(cwd: &Path) -> (PathBuf, PathBuf) {
        let base = std::env::var("OMP_AGENT_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".omp").join("agent")))
            .unwrap_or_else(|| PathBuf::from(".emu"));
        let mem_base = base.join("memories");
        let slug: String = cwd
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        (mem_base.clone(), mem_base.join(format!("--{slug}--")))
    }
}

#[async_trait]
impl Tool for MemoryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "memory".into(),
            category: ToolCategory::Memory,
            description: "List, read, append, write, or search TermEmu's shared persistent workspace & global markdown memory.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "read", "append", "write", "search"] },
                    "key": { "type": "string", "description": "Document name e.g. `MEMORY.md`, `memory_summary.md`, `GLOBAL.md`" },
                    "content": { "type": "string" },
                    "heading": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["action"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let action = input.get("action").and_then(|v| v.as_str()).unwrap_or("list");
        let (mem_base, ws_dir) = Self::memory_root(&ctx.cwd);
        let resolve_doc = |key: &str| -> PathBuf {
            if key.eq_ignore_ascii_case("GLOBAL.md") {
                mem_base.join("GLOBAL.md")
            } else {
                let safe = key.trim_start_matches('/').replace("..", "");
                ws_dir.join(safe)
            }
        };

        match action {
            "list" => {
                let mut docs = Vec::new();
                if mem_base.join("GLOBAL.md").is_file() {
                    docs.push("GLOBAL.md".to_string());
                }
                if let Ok(rd) = std::fs::read_dir(&ws_dir) {
                    for e in rd.flatten() {
                        if e.path().is_file() {
                            docs.push(e.file_name().to_string_lossy().into_owned());
                        }
                    }
                }
                docs.sort();
                ToolOutput::ok(if docs.is_empty() {
                    "No workspace memories yet.".into()
                } else {
                    docs.join("\n")
                })
            }
            "read" => {
                let key = input.get("key").and_then(|v| v.as_str()).unwrap_or("MEMORY.md");
                let path = resolve_doc(key);
                match std::fs::read_to_string(&path) {
                    Ok(s) => ToolOutput::ok(s),
                    Err(e) => ToolOutput::err(format!("cannot read `{key}`: {e}")),
                }
            }
            "append" => {
                let note = input
                    .get("content")
                    .or_else(|| input.get("note"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let key = input.get("key").and_then(|v| v.as_str()).unwrap_or("MEMORY.md");
                let path = resolve_doc(key);
                if let Some(p) = path.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
                if !existing.is_empty() && !existing.ends_with('\n') {
                    existing.push('\n');
                }
                if let Some(h) = input.get("heading").and_then(|v| v.as_str()) {
                    existing.push_str(&format!("\n## {h}\n"));
                }
                existing.push_str(note);
                existing.push('\n');
                match std::fs::write(&path, &existing) {
                    Ok(()) => ToolOutput::ok(format!("Appended to `{key}`.")),
                    Err(e) => ToolOutput::err(format!("memory write failed: {e}")),
                }
            }
            "write" => {
                let key = input.get("key").and_then(|v| v.as_str()).unwrap_or("MEMORY.md");
                let content = input.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let path = resolve_doc(key);
                if let Some(p) = path.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                match std::fs::write(&path, content) {
                    Ok(()) => ToolOutput::ok(format!("Saved `{key}` ({} bytes).", content.len())),
                    Err(e) => ToolOutput::err(format!("memory write failed: {e}")),
                }
            }
            "search" => {
                let q = input.get("query").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
                let mut matches = Vec::new();
                for (name, p) in collect_mem_files(&mem_base, &ws_dir) {
                    if let Ok(txt) = std::fs::read_to_string(&p) {
                        for (idx, line) in txt.lines().enumerate() {
                            if line.to_ascii_lowercase().contains(&q) {
                                matches.push(format!("{name}:{}: {line}", idx + 1));
                                if matches.len() >= 40 {
                                    break;
                                }
                            }
                        }
                    }
                }
                ToolOutput::ok(if matches.is_empty() {
                    format!("No memory matches for `{q}`.")
                } else {
                    matches.join("\n")
                })
            }
            other => ToolOutput::err(format!("unknown memory action `{other}`")),
        }
    }
}

fn collect_mem_files(mem_base: &Path, ws_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let g = mem_base.join("GLOBAL.md");
    if g.is_file() {
        out.push(("GLOBAL.md".into(), g));
    }
    if let Ok(rd) = std::fs::read_dir(ws_dir) {
        for e in rd.flatten() {
            if e.path().is_file() {
                out.push((e.file_name().to_string_lossy().into_owned(), e.path()));
            }
        }
    }
    out
}

/// Spawns parallel worktree-isolated subagents returning optional JSON-Schema-validated outputs.
pub struct SubagentTaskTool {
    manager: Arc<SubagentManager>,
    config_fn: Arc<dyn Fn() -> emu_core::EmuConfig + Send + Sync>,
}

impl SubagentTaskTool {
    pub fn new(
        manager: Arc<SubagentManager>,
        config_fn: Arc<dyn Fn() -> emu_core::EmuConfig + Send + Sync>,
    ) -> Self {
        Self { manager, config_fn }
    }
}

#[async_trait]
impl Tool for SubagentTaskTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "task".into(),
            category: ToolCategory::Subagent,
            description: "Delegate parallel tasks to isolated Git-worktree subagents with optional JSON Schema validation on their returned outputs.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "prompt": { "type": "string" },
                                "role": { "type": "string", "enum": ["task", "plan", "advisor", "smol", "vision", "designer", "default"] },
                                "isolate_worktree": { "type": "boolean" },
                                "output_schema": { "type": "object" }
                            },
                            "required": ["title", "prompt"]
                        }
                    }
                },
                "required": ["tasks"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::WriteWorkspace,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let Some(tasks) = input.get("tasks").and_then(|v| v.as_array()) else {
            return ToolOutput::err("missing `tasks` array");
        };
        let base_cfg = (self.config_fn)();
        let mut handles = Vec::new();
        for t in tasks {
            let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("Subtask").to_string();
            let prompt = t.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let role = match t.get("role").and_then(|v| v.as_str()).unwrap_or("task") {
                "plan" => ModelRole::Plan,
                "advisor" => ModelRole::Advisor,
                "smol" => ModelRole::Smol,
                "vision" => ModelRole::Vision,
                "designer" => ModelRole::Designer,
                "default" => ModelRole::Default,
                _ => ModelRole::Task,
            };
            let isolate = t
                .get("isolate_worktree")
                .and_then(|v| v.as_bool())
                .unwrap_or(base_cfg.subagent_use_worktrees);
            let output_schema = t.get("output_schema").cloned();
            let (_id, h) = self.manager.spawn_worker(
                base_cfg.clone(),
                SubagentTaskSpec {
                    title,
                    prompt,
                    role,
                    parent_tool_call_id: Some(ctx.tool_call_id.clone()),
                    output_schema,
                    isolate_worktree: isolate,
                    is_background: false,
                },
            );
            handles.push(h);
        }

        let outcomes = futures::future::join_all(handles).await;
        let mut results_json = Vec::new();
        let mut any_failed = false;
        for res in outcomes {
            match res {
                Ok(out) => {
                    if out.status != emu_protocol::emu_ext::SubagentStatus::Completed {
                        any_failed = true;
                    }
                    results_json.push(json!({
                        "subagentId": out.subagent_id,
                        "title": out.title,
                        "status": out.status,
                        "text": out.text,
                        "structuredResult": out.structured_result,
                        "error": out.error,
                    }));
                }
                Err(e) => {
                    any_failed = true;
                    results_json.push(json!({ "status": "failed", "error": e.to_string() }));
                }
            }
        }
        ToolOutput {
            content: serde_json::to_string_pretty(&results_json).unwrap_or_default(),
            is_error: any_failed,
            meta: json!({ "results": results_json }),
            ..Default::default()
        }
    }
}

/// Native peer-to-peer Agent IRC tool.
pub struct IrcSendTool {
    irc: Arc<IrcBus>,
}

impl IrcSendTool {
    pub fn new(irc: Arc<IrcBus>) -> Self {
        Self { irc }
    }
}

#[async_trait]
impl Tool for IrcSendTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "irc_send".into(),
            category: ToolCategory::Subagent,
            description: "Send a structured peer-to-peer IRC message to the main agent or a sibling subagent.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "description": "Recipient agent ID (`main` or worker ID)" },
                    "body": { "type": "string" },
                    "channel": { "type": "string" }
                },
                "required": ["to", "body"]
            }),
            load_mode: ToolLoadMode::Essential,
            side_effect: ToolSideEffect::ReadOnly,
        }
    }

    async fn execute(&self, ctx: &ToolContext, input: Value) -> ToolOutput {
        let to = input.get("to").and_then(|v| v.as_str()).unwrap_or("main");
        let body = input.get("body").and_then(|v| v.as_str()).unwrap_or("");
        let channel = input
            .get("channel")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let pkt = self.irc.send(&ctx.agent_id, to, body, channel);
        ToolOutput::ok(format!("Sent IRC message {} to `{}`.", pkt.message_id, pkt.to))
    }
}
