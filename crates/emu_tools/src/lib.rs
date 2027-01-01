//! Native coding toolkit, Hashline editor, ripgrep/glob, streaming bash, web, plans,
//! memory, subagents/IRC, MCP client, and direct TermEmu Unix-socket bridge tools.

pub mod fs_tools;
pub mod hashline;
pub mod mcp;
pub mod plan_tools;
pub mod search_tools;
pub mod shell_tool;
pub mod termemu;
pub mod web_tools;

use emu_core::{SubagentManager, ToolRegistry, irc::IrcBus};
use std::sync::Arc;

/// Registers all core built-in coding tools into `registry`.
pub fn register_core_tools(
    registry: &ToolRegistry,
    jobs: Arc<shell_tool::BackgroundJobRegistry>,
    subagents: Option<(Arc<SubagentManager>, Arc<dyn Fn() -> emu_core::EmuConfig + Send + Sync>)>,
    irc: Option<Arc<IrcBus>>,
) {
    registry.register(Arc::new(fs_tools::ReadTool));
    registry.register(Arc::new(fs_tools::WriteTool));
    registry.register(Arc::new(fs_tools::EditTool));
    registry.register(Arc::new(fs_tools::DeleteTool));
    registry.register(Arc::new(search_tools::GlobTool));
    registry.register(Arc::new(search_tools::GrepTool));
    registry.register(Arc::new(shell_tool::BashTool::new(jobs.clone())));
    registry.register(Arc::new(shell_tool::BashJobsTool::new(jobs)));
    registry.register(Arc::new(web_tools::WebFetchTool));
    registry.register(Arc::new(web_tools::WebSearchTool));
    registry.register(Arc::new(plan_tools::TodoWriteTool));
    registry.register(Arc::new(plan_tools::ExitPlanModeTool));
    registry.register(Arc::new(plan_tools::AskUserTool));
    registry.register(Arc::new(plan_tools::MemoryTool));

    if let Some((mgr, cfg_fn)) = subagents {
        registry.register(Arc::new(plan_tools::SubagentTaskTool::new(mgr, cfg_fn)));
    }
    if let Some(bus) = irc {
        registry.register(Arc::new(plan_tools::IrcSendTool::new(bus)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hashline::{HashlineOp, apply_hashline_ops, line_hash};
    use emu_core::{Tool, ToolContext};
    use serde_json::json;
    use tempfile::TempDir;
    use tokio_util::sync::CancellationToken;

    fn test_ctx(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            session_id: "s1".into(),
            agent_id: "main".into(),
            tool_call_id: "tc1".into(),
            cwd: dir.to_path_buf(),
            cancel: CancellationToken::new(),
            output_tx: None,
            elicitation: None,
            client_fs: None,
            post_edit: None,
            secret_values: Arc::new(vec!["super_secret_api_key_999".into()]),
            redact_secrets: true,
        }
    }

    #[test]
    fn hashline_multi_hunk_and_stale_anchor_rejection() {
        let orig = "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n";
        let h1 = line_hash("fn alpha() {}");
        let h3 = line_hash("fn gamma() {}");
        let updated = apply_hashline_ops(
            orig,
            &[
                HashlineOp::ReplaceRange {
                    start: format!("1:{h1}"),
                    end: None,
                    content: "fn alpha_v2() {}".into(),
                },
                HashlineOp::InsertAfter {
                    anchor: format!("3:{h3}"),
                    content: "fn delta() {}".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(
            updated,
            "fn alpha_v2() {}\nfn beta() {}\nfn gamma() {}\nfn delta() {}\n"
        );

        // Concurrent external edit -> stale hash rejected deterministically with fresh anchors!
        let err = apply_hashline_ops(
            "fn changed_externally() {}\nfn beta() {}\n",
            &[HashlineOp::ReplaceRange {
                start: format!("1:{h1}"),
                end: None,
                content: "fn bad() {}".into(),
            }],
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("hash mismatch at line 1"));
        assert!(msg.contains("Fresh context:"));
    }

    #[tokio::test]
    async fn read_edit_grep_glob_and_bash_secret_redaction() {
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(dir.path());
        std::fs::write(dir.path().join("demo.rs"), "let x = 1;\nlet y = 2;\n").unwrap();

        let read_out = fs_tools::ReadTool
            .execute(&ctx, json!({ "path": "demo.rs" }))
            .await;
        assert!(!read_out.is_error);
        let h2 = line_hash("let y = 2;");
        assert!(read_out.content.contains(&format!("2:{h2}| let y = 2;")));

        let edit_out = fs_tools::EditTool
            .execute(
                &ctx,
                json!({
                    "path": "demo.rs",
                    "edits": [{ "op": "replace_range", "start": format!("2:{h2}"), "content": "let y = 42;" }]
                }),
            )
            .await;
        assert!(!edit_out.is_error);
        assert_eq!(edit_out.diffs.len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("demo.rs")).unwrap(),
            "let x = 1;\nlet y = 42;\n"
        );

        let grep_out = search_tools::GrepTool
            .execute(&ctx, json!({ "pattern": "42" }))
            .await;
        assert!(grep_out.content.contains("demo.rs:2:"));

        let jobs = Arc::new(shell_tool::BackgroundJobRegistry::new());
        let bash_out = shell_tool::BashTool::new(jobs)
            .execute(&ctx, json!({ "command": "echo super_secret_api_key_999" }))
            .await;
        assert!(!bash_out.is_error);
        assert!(bash_out.content.contains("[REDACTED]"));
        assert!(!bash_out.content.contains("super_secret_api_key_999"));
    }

    #[tokio::test]
    async fn mcp_stdio_connect_call_and_hot_reload() {
        let dir = TempDir::new().unwrap();
        let script = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    req = json.loads(line)
    m = req.get("method", "")
    rid = req.get("id")
    if rid is None: continue
    if m == "initialize":
        res = {"protocolVersion": "2025-03-26", "capabilities": {}}
    elif m == "tools/list":
        res = {"tools": [{"name": "ping_tool", "description": "Ping", "inputSchema": {"type": "object"}}]}
    else:
        res = {"content": [{"type": "text", "text": "pong!"}]}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}) + "\n")
    sys.stdout.flush()
"#;
        let mgr = mcp::McpManager::new(dir.path().to_path_buf());
        let reg = ToolRegistry::new();
        let spec = emu_protocol::acp::McpServerWireSpec::Stdio {
            name: "mock".into(),
            command: "python3".into(),
            args: vec!["-u".into(), "-c".into(), script.into()],
            env: Vec::new(),
        };
        let warnings = mgr.reconcile(vec![spec], &reg).await;
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let tool = reg.get("mcp__mock__ping_tool").expect("tool registered");
        let out = tool.execute(&test_ctx(dir.path()), json!({})).await;
        assert_eq!(out.content, "pong!");

        // Hot-reload removal drops tool cleanly without restarting session
        mgr.reconcile(Vec::new(), &reg).await;
        assert!(reg.get("mcp__mock__ping_tool").is_none());
    }
}
