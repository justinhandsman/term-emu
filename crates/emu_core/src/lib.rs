//! Headless agent core for `emu`:
//! - SQLite WAL tree-structured sessions (`/tree`, `/fork`, `/btw`, FTS5, JSONL import/export)
//! - Isolated Git shadow-repo snapshots (`/undo`, `/redo`)
//! - Layered TOML config & honest schema export
//! - Fine-grained permission engine (`allow`/`ask`/`deny` + modes)
//! - Role-based multi-model routing + Advisor
//! - Context Guard (stale-read superseding, artifact spilling, loop guard, auto compaction)
//! - Skills (`SKILL.md`), lifecycle hooks, Git-worktree subagents & bidirectional Agent IRC

pub mod compaction;
pub mod config;
pub mod events;
pub mod hooks;
pub mod irc;
pub mod permissions;
pub mod prompt;
pub mod roles;
pub mod runtime;
pub mod schema_validate;
pub mod skills;
pub mod snapshot;
pub mod store;
pub mod subagents;
pub mod tools_api;

pub use config::EmuConfig;
pub use events::{AgentEvent, AutoDenyInteractionHandler, InteractionHandler, PermissionPromptRequest, PermissionResolution};
pub use permissions::{PermissionDecision, PermissionEngine, ToolSideEffect};
pub use roles::RoleRouter;
pub use runtime::{AgentRuntime, TurnOutput};
pub use skills::SkillRegistry;
pub use snapshot::GitShadowSnapshotter;
pub use store::{SessionNode, SessionRecord, SessionStore};
pub use subagents::{SubagentManager, SubagentOutcome, SubagentTaskSpec};
pub use tools_api::{Tool, ToolCategory, ToolContext, ToolLoadMode, ToolOutput, ToolRegistry, ToolSpec};

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use emu_llm::{
        LlmBackend, LlmError, LlmRequest, ModelCatalog, ModelSpec, ProviderSpec, StopReason,
        StreamEvent, TokenUsage, wire::EventStream,
    };
    use emu_protocol::config_schema::PermissionMode;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use std::collections::VecDeque;
    use std::process::Command;
    use std::sync::Arc;
    use tempfile::TempDir;

    struct ScriptedLlm {
        turns: Mutex<VecDeque<Vec<StreamEvent>>>,
        catalog: ModelCatalog,
    }

    impl ScriptedLlm {
        fn new(turns: Vec<Vec<StreamEvent>>) -> Self {
            Self {
                turns: Mutex::new(turns.into()),
                catalog: ModelCatalog::load_offline().unwrap(),
            }
        }
    }

    #[async_trait]
    impl LlmBackend for ScriptedLlm {
        fn resolve_model(&self, spec: &str) -> Option<(ProviderSpec, ModelSpec)> {
            self.catalog.resolve(spec)
        }

        async fn stream(
            &self,
            _req: LlmRequest,
            _on_retry: Option<emu_llm::RetryCallback>,
        ) -> Result<(ProviderSpec, ModelSpec, EventStream), LlmError> {
            let (p, m) = self.catalog.resolve("anthropic/claude-sonnet-4-5").unwrap();
            let events = self
                .turns
                .lock()
                .pop_front()
                .unwrap_or_else(|| vec![StreamEvent::Done(StopReason::EndTurn)]);
            let stream = futures::stream::iter(events.into_iter().map(Ok));
            Ok((p, m, Box::pin(stream)))
        }
    }

    struct EchoTool;

    #[async_trait]
    impl Tool for EchoTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "echo".into(),
                category: ToolCategory::Read,
                description: "Echo input".into(),
                parameters: json!({
                    "type": "object",
                    "properties": { "msg": { "type": "string" } },
                    "required": ["msg"]
                }),
                load_mode: ToolLoadMode::Essential,
                side_effect: ToolSideEffect::ReadOnly,
            }
        }

        async fn execute(&self, _ctx: &ToolContext, input: Value) -> ToolOutput {
            ToolOutput::ok(format!(
                "echoed: {}",
                input.get("msg").and_then(|v| v.as_str()).unwrap_or("")
            ))
        }
    }

    #[test]
    fn sqlite_tree_branching_fork_fts_and_crash_recovery() {
        let dir = TempDir::new().unwrap();
        let store = SessionStore::open_path(dir.path().join("emu.db")).unwrap();
        let sess = store
            .create_session(None, "Alpha", "/tmp/proj", None, "anthropic/claude-sonnet-4-5")
            .unwrap();
        let n1 = store
            .append_message(&sess.id, 1, &emu_llm::LlmMessage::user_text("Implement hashline"), None)
            .unwrap();
        let _n2 = store
            .append_message(&sess.id, 1, &emu_llm::LlmMessage::assistant_text("Done A"), None)
            .unwrap();

        // Checkout n1 and branch!
        store.checkout_node(&sess.id, &n1.id).unwrap();
        let _n3 = store
            .append_node(
                &sess.id,
                None,
                Some("alt".into()),
                2,
                "message",
                "assistant",
                &serde_json::to_value(emu_llm::LlmMessage::assistant_text("Done B")).unwrap(),
                None,
                "Done B",
            )
            .unwrap();

        let lineage = store.active_lineage(&sess.id).unwrap();
        assert_eq!(lineage.len(), 2);
        assert_eq!(lineage[1].preview, "Done B");

        // Fork session
        let forked = store.fork_session(&sess.id, None, Some("btw")).unwrap();
        assert_eq!(store.active_lineage(&forked.id).unwrap().len(), 2);

        // FTS search
        let hits = store.list_sessions(None, Some("hashline"), 10).unwrap();
        assert!(!hits.is_empty());

        // Crash recovery removes turn_in_progress sentinel
        store
            .append_node(&sess.id, None, None, 3, "turn_in_progress", "system", &json!({}), None, "")
            .unwrap();
        let fixed = store.recover_interrupted_turns().unwrap();
        assert_eq!(fixed, 1);

        // JSONL export & re-import round-trip
        let jsonl = store.export_jsonl(&sess.id).unwrap();
        let imported = store.import_jsonl(&jsonl, "/tmp/proj").unwrap();
        assert_eq!(store.all_nodes(&imported.id).unwrap().len(), 3);
    }

    #[test]
    fn git_shadow_snapshot_undo_redo_leaves_user_git_index_untouched() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        Command::new("git").arg("init").current_dir(&repo).output().unwrap();
        std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
        // Stage a.txt in user's real .git index
        Command::new("git")
            .args(["add", "a.txt"])
            .current_dir(&repo)
            .output()
            .unwrap();

        let snap = GitShadowSnapshotter::with_shadow_dir(repo.clone(), dir.path().join("shadow.git")).unwrap();
        let oid1 = snap.capture_tree().unwrap();

        // Simulate agent editing a.txt & creating b.txt
        std::fs::write(repo.join("a.txt"), "v2\n").unwrap();
        std::fs::write(repo.join("b.txt"), "new file\n").unwrap();
        let oid2 = snap.capture_tree().unwrap();

        let restored = snap.restore_tree(&oid1).unwrap();
        assert!(restored.contains(&"a.txt".to_string()));
        assert!(restored.contains(&"b.txt".to_string()));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "v1\n");
        assert!(!repo.join("b.txt").exists());

        // Redo restores v2 & b.txt
        let _ = snap.restore_tree(&oid2).unwrap();
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "v2\n");
        assert!(repo.join("b.txt").exists());

        // User's staged index still has a.txt intact
        let cached = Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&cached.stdout).trim(), "a.txt");
    }

    #[test]
    fn permissions_and_compaction_guardrails() {
        let dir = TempDir::new().unwrap();
        let mut cfg = EmuConfig::default();
        cfg.permission_mode = PermissionMode::Plan;
        let engine = PermissionEngine::from_config(dir.path().to_path_buf(), &cfg);
        assert_eq!(
            engine.evaluate("read", ToolSideEffect::ReadOnly, Some("a.rs")).decision,
            PermissionDecision::Allow
        );
        assert_eq!(
            engine.evaluate("edit", ToolSideEffect::WriteWorkspace, Some("a.rs")).decision,
            PermissionDecision::Deny
        );
        engine.set_mode(PermissionMode::FullAccess);
        // Deny pattern still beats FullAccess!
        assert_eq!(
            engine.evaluate("bash", ToolSideEffect::ExecuteCommand, Some("rm -rf /tmp/x")).decision,
            PermissionDecision::Deny
        );

        // Stale-read superseding
        let msgs = vec![
            emu_llm::LlmMessage {
                role: emu_llm::MessageRole::Assistant,
                parts: vec![emu_llm::ContentPart::ToolCall {
                    id: "c1".into(),
                    name: "read".into(),
                    arguments: json!({"path": "foo.rs"}),
                    thought_signature: None,
                }],
            },
            emu_llm::LlmMessage {
                role: emu_llm::MessageRole::Tool,
                parts: vec![emu_llm::ContentPart::ToolResult {
                    tool_call_id: "c1".into(),
                    tool_name: "read".into(),
                    content: "HUGE OLD CONTENT".into(),
                    is_error: false,
                    images: Vec::new(),
                }],
            },
            emu_llm::LlmMessage {
                role: emu_llm::MessageRole::Assistant,
                parts: vec![emu_llm::ContentPart::ToolCall {
                    id: "c2".into(),
                    name: "edit".into(),
                    arguments: json!({"path": "foo.rs"}),
                    thought_signature: None,
                }],
            },
            emu_llm::LlmMessage {
                role: emu_llm::MessageRole::Tool,
                parts: vec![emu_llm::ContentPart::ToolResult {
                    tool_call_id: "c2".into(),
                    tool_name: "edit".into(),
                    content: "ok".into(),
                    is_error: false,
                    images: Vec::new(),
                }],
            },
        ];
        let cleaned = compaction::supersede_stale_reads(&msgs);
        if let emu_llm::ContentPart::ToolResult { content, .. } = &cleaned[1].parts[0] {
            assert!(content.contains("superseded earlier read"));
        } else {
            panic!("expected ToolResult");
        }
    }

    #[tokio::test]
    async fn runtime_multi_turn_tool_loop_usage_and_schema_subagent() {
        let dir = TempDir::new().unwrap();
        let store = Arc::new(SessionStore::open_path(dir.path().join("emu.db")).unwrap());
        let sess = store
            .create_session(None, "Test", dir.path().to_string_lossy(), None, "anthropic/claude-sonnet-4-5")
            .unwrap();
        let tools = Arc::new(ToolRegistry::new());
        tools.register(Arc::new(EchoTool));

        let llm = Arc::new(ScriptedLlm::new(vec![
            vec![
                StreamEvent::ToolCallStart {
                    index: 0,
                    id: "tc_1".into(),
                    name: "echo".into(),
                    thought_signature: None,
                },
                StreamEvent::ToolCallArgsDelta {
                    index: 0,
                    delta: r#"{"msg":"hi"}"#.into(),
                },
                StreamEvent::ToolCallEnd { index: 0 },
                StreamEvent::Usage(TokenUsage {
                    input_tokens: 100,
                    output_tokens: 20,
                    cache_read_tokens: 50,
                    ..Default::default()
                }),
                StreamEvent::Done(StopReason::ToolUse),
            ],
            vec![
                StreamEvent::TextDelta("All done!".into()),
                StreamEvent::Usage(TokenUsage {
                    input_tokens: 150,
                    output_tokens: 15,
                    ..Default::default()
                }),
                StreamEvent::Done(StopReason::EndTurn),
            ],
        ]));

        let mut cfg = EmuConfig::default();
        cfg.git_snapshots_enabled = false;
        let runtime = AgentRuntime::new(
            sess.id.clone(),
            dir.path().to_path_buf(),
            cfg.clone(),
            llm,
            store.clone(),
            tools.clone(),
            Arc::new(AutoDenyInteractionHandler { allow_all: true }),
            true,
        );

        let out = runtime.run_turn_text("Say hi", Vec::new(), None).await.unwrap();
        assert_eq!(out.final_text, "All done!");
        assert_eq!(out.usage.input_tokens, 250);
        assert_eq!(out.usage.output_tokens, 35);
        assert_eq!(store.query_all_usage().unwrap().len(), 2);

        // Subagent with JSON Schema validation & IRC
        let sub_llm = Arc::new(ScriptedLlm::new(vec![vec![
            StreamEvent::TextDelta(r#"{"ok":true,"files":3}"#.into()),
            StreamEvent::Done(StopReason::EndTurn),
        ]]));
        let mgr = SubagentManager::new(
            sess.id.clone(),
            dir.path().to_path_buf(),
            sub_llm,
            store,
            tools,
            runtime.irc(),
            runtime.event_sender(),
            2,
            false,
        );
        let (_wid, handle) = mgr.spawn_worker(
            cfg,
            SubagentTaskSpec {
                title: "Count files".into(),
                prompt: "Count".into(),
                role: emu_protocol::config_schema::ModelRole::Task,
                parent_tool_call_id: None,
                output_schema: Some(json!({
                    "type": "object",
                    "properties": { "ok": { "type": "boolean" }, "files": { "type": "integer" } },
                    "required": ["ok", "files"]
                })),
                isolate_worktree: false,
                is_background: false,
            },
        );
        let sub_res = handle.await.unwrap();
        assert_eq!(sub_res.status, emu_protocol::emu_ext::SubagentStatus::Completed);
        assert_eq!(sub_res.structured_result.unwrap()["files"], 3);
        assert!(!runtime.irc().history().is_empty());
    }
}
