//! Headless event-driven `AgentRuntime` powering `emu acp`, `emu` scrollback CLI,
//! `emu --tui`, `emu ask`, and isolated worktree subagents.

use crate::compaction::{
    LoopGuard, build_compaction_prompt, deterministic_fallback_summary, estimate_tokens,
    spill_large_tool_output, supersede_stale_reads,
};
use crate::config::EmuConfig;
use crate::events::{
    AgentEvent, InteractionHandler, PermissionPromptRequest, PermissionResolution,
};
use crate::hooks::{HookEvent, HookRunner};
use crate::irc::IrcBus;
use crate::permissions::{PermissionDecision, PermissionEngine, ToolSideEffect};
use crate::prompt::{PromptContext, build_system_blocks};
use crate::roles::RoleRouter;
use crate::skills::SkillRegistry;
use crate::snapshot::GitShadowSnapshotter;
use crate::store::{SessionStore, now_ms};
use crate::tools_api::{
    ClientFsBridge, ElicitationBridge, PostEditHook, ToolContext, ToolOutput, ToolRegistry,
    ToolStreamDelta,
};
use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use emu_llm::{
    CacheConfig, CacheTtl, ContentPart, ImageAttachment, LlmBackend, LlmMessage, LlmRequest,
    MessageRole, ReasoningConfig, SamplingConfig, StopReason, StreamEvent, TokenUsage,
};
use emu_protocol::acp::PlanEntryWire;
use emu_protocol::config_schema::{ModelRole, PermissionMode, SandboxMode, ThinkingEffort};
use emu_protocol::emu_ext::{
    CheckpointRecordedNotification, CompactionEndNotification, CompactionStartNotification,
    NoticeSeverity, RetryEndNotification, RetryStartNotification, SkillInvocationMeta,
    UndoRedoResult,
};
use emu_protocol::usage::{DetailedUsageBreakdown, UsageEventRecord};
use futures::StreamExt;
use parking_lot::RwLock;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TurnOutput {
    pub stop_reason: StopReason,
    pub final_text: String,
    pub usage: DetailedUsageBreakdown,
}

#[derive(Debug, Clone)]
struct UndoEntry {
    turn_idx: usize,
    before_oid: String,
    after_oid: String,
    prompt_text: String,
}

struct RuntimeElicitationAdapter {
    session_id: String,
    handler: Arc<dyn InteractionHandler>,
}

#[async_trait]
impl ElicitationBridge for RuntimeElicitationAdapter {
    async fn elicit(&self, message: String, schema: Value, meta: Option<Value>) -> Result<Value> {
        self.handler
            .request_elicitation(&self.session_id, message, schema, meta)
            .await
    }
}

#[derive(Clone)]
pub struct AgentRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    session_id: String,
    agent_id: String,
    cwd: PathBuf,
    connected_to_termemu: RwLock<bool>,
    config: RwLock<EmuConfig>,
    llm: Arc<dyn LlmBackend>,
    store: Arc<SessionStore>,
    tools: Arc<ToolRegistry>,
    permissions: Arc<PermissionEngine>,
    skills: Arc<SkillRegistry>,
    hooks: Arc<HookRunner>,
    interaction: Arc<dyn InteractionHandler>,
    client_fs: RwLock<Option<Arc<dyn ClientFsBridge>>>,
    post_edit: RwLock<Option<Arc<dyn PostEditHook>>>,
    secret_values: RwLock<Arc<Vec<String>>>,
    irc: Arc<IrcBus>,
    snapshotter: Option<GitShadowSnapshotter>,
    event_tx: broadcast::Sender<AgentEvent>,
    turn_lock: AsyncMutex<()>,
    active_cancel: RwLock<Option<CancellationToken>>,
    steering_queue: RwLock<VecDeque<String>>,
    followup_queue: RwLock<VecDeque<String>>,
    cumulative_usage: RwLock<DetailedUsageBreakdown>,
    active_plan: RwLock<Vec<PlanEntryWire>>,
    turn_counter: RwLock<usize>,
    undo_stack: RwLock<Vec<UndoEntry>>,
    redo_stack: RwLock<Vec<UndoEntry>>,
}

impl AgentRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        cwd: PathBuf,
        config: EmuConfig,
        llm: Arc<dyn LlmBackend>,
        store: Arc<SessionStore>,
        tools: Arc<ToolRegistry>,
        interaction: Arc<dyn InteractionHandler>,
        connected_to_termemu: bool,
    ) -> Self {
        let (event_tx, _) = broadcast::channel(512);
        let irc = Arc::new(IrcBus::new(session_id.clone(), event_tx.clone()));
        let permissions = Arc::new(PermissionEngine::from_config(cwd.clone(), &config));
        let skills = Arc::new(SkillRegistry::discover(cwd.clone()));
        let hooks = Arc::new(HookRunner::load_for_workspace(&cwd));
        let snapshotter = if config.git_snapshots_enabled {
            GitShadowSnapshotter::for_workspace(&cwd).ok()
        } else {
            None
        };
        let initial_turns = store
            .active_lineage(&session_id)
            .map(|l| l.iter().map(|n| n.turn_idx).max().unwrap_or(0))
            .unwrap_or(0);

        Self {
            inner: Arc::new(RuntimeInner {
                session_id,
                agent_id: "main".to_string(),
                cwd,
                connected_to_termemu: RwLock::new(connected_to_termemu),
                config: RwLock::new(config),
                llm,
                store,
                tools,
                permissions,
                skills,
                hooks,
                interaction,
                client_fs: RwLock::new(None),
                post_edit: RwLock::new(None),
                secret_values: RwLock::new(Arc::new(Vec::new())),
                irc,
                snapshotter,
                event_tx,
                turn_lock: AsyncMutex::new(()),
                active_cancel: RwLock::new(None),
                steering_queue: RwLock::new(VecDeque::new()),
                followup_queue: RwLock::new(VecDeque::new()),
                cumulative_usage: RwLock::new(DetailedUsageBreakdown::default()),
                active_plan: RwLock::new(Vec::new()),
                turn_counter: RwLock::new(initial_turns),
                undo_stack: RwLock::new(Vec::new()),
                redo_stack: RwLock::new(Vec::new()),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_worker(
        session_id: String,
        agent_id: String,
        cwd: PathBuf,
        config: EmuConfig,
        llm: Arc<dyn LlmBackend>,
        store: Arc<SessionStore>,
        tools: Arc<ToolRegistry>,
        interaction: Arc<dyn InteractionHandler>,
        irc: Arc<IrcBus>,
    ) -> Self {
        let (event_tx, _) = broadcast::channel(256);
        let permissions = Arc::new(PermissionEngine::from_config(cwd.clone(), &config));
        let skills = Arc::new(SkillRegistry::discover(cwd.clone()));
        Self {
            inner: Arc::new(RuntimeInner {
                session_id,
                agent_id,
                cwd,
                connected_to_termemu: RwLock::new(false),
                config: RwLock::new(config),
                llm,
                store,
                tools,
                permissions,
                skills,
                hooks: Arc::new(HookRunner::empty()),
                interaction,
                client_fs: RwLock::new(None),
                post_edit: RwLock::new(None),
                secret_values: RwLock::new(Arc::new(Vec::new())),
                irc,
                snapshotter: None,
                event_tx,
                turn_lock: AsyncMutex::new(()),
                active_cancel: RwLock::new(None),
                steering_queue: RwLock::new(VecDeque::new()),
                followup_queue: RwLock::new(VecDeque::new()),
                cumulative_usage: RwLock::new(DetailedUsageBreakdown::default()),
                active_plan: RwLock::new(Vec::new()),
                turn_counter: RwLock::new(0),
                undo_stack: RwLock::new(Vec::new()),
                redo_stack: RwLock::new(Vec::new()),
            }),
        }
    }

    pub fn session_id(&self) -> &str {
        &self.inner.session_id
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.inner.cwd
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.inner.event_tx.subscribe()
    }

    pub fn event_sender(&self) -> broadcast::Sender<AgentEvent> {
        self.inner.event_tx.clone()
    }

    pub fn irc(&self) -> Arc<IrcBus> {
        self.inner.irc.clone()
    }

    pub fn store(&self) -> Arc<SessionStore> {
        self.inner.store.clone()
    }

    pub fn tools(&self) -> Arc<ToolRegistry> {
        self.inner.tools.clone()
    }

    pub fn skills(&self) -> Arc<SkillRegistry> {
        self.inner.skills.clone()
    }

    pub fn config_snapshot(&self) -> EmuConfig {
        self.inner.config.read().clone()
    }

    pub fn set_connected_to_termemu(&self, connected: bool) {
        *self.inner.connected_to_termemu.write() = connected;
    }

    pub fn set_client_fs(&self, bridge: Option<Arc<dyn ClientFsBridge>>) {
        *self.inner.client_fs.write() = bridge;
    }

    pub fn set_post_edit_hook(&self, hook: Option<Arc<dyn PostEditHook>>) {
        *self.inner.post_edit.write() = hook;
    }

    pub fn set_secret_values(&self, secrets: Vec<String>) {
        *self.inner.secret_values.write() = Arc::new(secrets);
    }

    /// Hot-reloads permission & sandbox policy mid-session without process restart.
    pub fn update_policy(
        &self,
        permission_mode: Option<PermissionMode>,
        sandbox_mode: Option<SandboxMode>,
        network_access: Option<bool>,
    ) {
        let mut cfg = self.inner.config.write();
        if let Some(pm) = permission_mode {
            cfg.permission_mode = pm;
            self.inner.permissions.set_mode(pm);
        }
        if let Some(sm) = sandbox_mode {
            cfg.sandbox_mode = sm;
            self.inner.permissions.set_sandbox_mode(sm);
        }
        if let Some(net) = network_access {
            cfg.network_access = net;
            self.inner.permissions.set_network_access(net);
        }
    }

    /// Hot-reloads model & thinking effort mid-session.
    pub fn set_model_and_effort(&self, model_spec: Option<&str>, effort: Option<ThinkingEffort>) {
        let mut cfg = self.inner.config.write();
        if let Some(spec) = model_spec {
            if let Some((p, m)) = spec.split_once('/') {
                cfg.default_provider = p.to_string();
                cfg.default_model = m.to_string();
            } else if let Some((p, m)) = self.inner.llm.resolve_model(spec) {
                cfg.default_provider = p.id;
                cfg.default_model = m.id;
            } else {
                cfg.default_model = spec.to_string();
            }
            let qualified = format!("{}/{}", cfg.default_provider, cfg.default_model);
            let _ = self
                .inner
                .store
                .update_session_model(&self.inner.session_id, &qualified);
        }
        if let Some(eff) = effort {
            cfg.default_effort = eff;
        }
        // Clear any explicit `roles[Default]` override so live model/effort changes take effect immediately.
        cfg.roles.remove(&ModelRole::Default);
    }

    pub fn update_config_key(&self, key: &str, value: Value) -> Result<()> {
        let mut cfg = self.inner.config.write();
        cfg.set_key(key, value)?;
        self.inner.permissions.apply_config(&cfg);
        Ok(())
    }

    /// Deterministic atomic cancellation (`session/cancel`) — zero cancel retry races!
    pub fn cancel_active_turn(&self) {
        if let Some(tok) = self.inner.active_cancel.read().as_ref() {
            tok.cancel();
        }
    }

    /// Enqueues an immediate mid-turn steering note injected before the next LLM step.
    pub fn enqueue_steering(&self, text: impl Into<String>) {
        self.inner.steering_queue.write().push_back(text.into());
    }

    /// Enqueues a follow-up prompt processed automatically when the current turn ends.
    pub fn enqueue_followup(&self, text: impl Into<String>) {
        self.inner.followup_queue.write().push_back(text.into());
    }

    /// Rolls back the most recent turn's workspace edits via Git shadow snapshots (`/undo`).
    pub fn undo_last_turn(&self) -> UndoRedoResult {
        let Some(ref snap) = self.inner.snapshotter else {
            return UndoRedoResult {
                ok: false,
                turn_idx: 0,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some("Git shadow snapshots are disabled or unavailable".into()),
            };
        };
        let entry = self.inner.undo_stack.write().pop();
        let Some(entry) = entry else {
            return UndoRedoResult {
                ok: false,
                turn_idx: 0,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some("Nothing to undo".into()),
            };
        };
        match snap.restore_tree(&entry.before_oid) {
            Ok(files) => {
                let prompt = entry.prompt_text.clone();
                let turn_idx = entry.turn_idx;
                self.inner.redo_stack.write().push(entry);
                UndoRedoResult {
                    ok: true,
                    turn_idx,
                    restored_files: files,
                    restored_prompt: Some(prompt),
                    message: Some(format!("Reverted turn {turn_idx}")),
                }
            }
            Err(e) => UndoRedoResult {
                ok: false,
                turn_idx: entry.turn_idx,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some(format!("Undo failed: {e}")),
            },
        }
    }

    /// Re-applies the last undone turn (`/redo`).
    pub fn redo_last_turn(&self) -> UndoRedoResult {
        let Some(ref snap) = self.inner.snapshotter else {
            return UndoRedoResult {
                ok: false,
                turn_idx: 0,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some("Git shadow snapshots unavailable".into()),
            };
        };
        let entry = self.inner.redo_stack.write().pop();
        let Some(entry) = entry else {
            return UndoRedoResult {
                ok: false,
                turn_idx: 0,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some("Nothing to redo".into()),
            };
        };
        match snap.restore_tree(&entry.after_oid) {
            Ok(files) => {
                let turn_idx = entry.turn_idx;
                self.inner.undo_stack.write().push(entry);
                UndoRedoResult {
                    ok: true,
                    turn_idx,
                    restored_files: files,
                    restored_prompt: None,
                    message: Some(format!("Restored turn {turn_idx}")),
                }
            }
            Err(e) => UndoRedoResult {
                ok: false,
                turn_idx: entry.turn_idx,
                restored_files: Vec::new(),
                restored_prompt: None,
                message: Some(format!("Redo failed: {e}")),
            },
        }
    }

    /// Manually or automatically compacts conversation history, emitting exact before/after token counts.
    pub async fn compact_now(&self, reason: &str) -> Result<CompactionEndNotification> {
        let msgs = self
            .inner
            .store
            .active_messages_for_llm(&self.inner.session_id)?;
        let tokens_before = estimate_tokens(&msgs, 4000);
        let _ = self
            .inner
            .event_tx
            .send(AgentEvent::CompactionStarted(CompactionStartNotification {
                session_id: self.inner.session_id.clone(),
                tokens_before,
                reason: reason.to_string(),
            }));

        let keep_recent = 4usize;
        if msgs.len() <= keep_recent {
            let end = CompactionEndNotification {
                session_id: self.inner.session_id.clone(),
                tokens_before,
                tokens_after: tokens_before,
                summary_preview: Some("Conversation is already compact".into()),
                error_message: None,
            };
            let _ = self
                .inner
                .event_tx
                .send(AgentEvent::CompactionEnded(end.clone()));
            return Ok(end);
        }

        let plan_str = {
            let plan = self.inner.active_plan.read();
            if plan.is_empty() {
                None
            } else {
                Some(
                    plan.iter()
                        .map(|p| format!("- [{}] {}", p.status, p.content))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
        };

        let cfg = self.config_snapshot();
        let target = RoleRouter::resolve(&cfg, ModelRole::Smol);
        let prompt_str = build_compaction_prompt(&msgs[..msgs.len() - keep_recent], plan_str.as_deref());

        let summary = match self
            .run_ephemeral_text(&target.provider_id, &target.model_id, &prompt_str)
            .await
        {
            Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => deterministic_fallback_summary(&msgs, keep_recent),
        };

        let turn_idx = *self.inner.turn_counter.read();
        self.inner.store.append_node(
            &self.inner.session_id,
            None,
            None,
            turn_idx,
            "compaction",
            "system",
            &json!({ "summary": summary, "reason": reason }),
            None,
            &summary.chars().take(180).collect::<String>(),
        )?;
        // Re-append the most recent turns after the compaction node so immediate continuity stays intact
        for m in &msgs[msgs.len() - keep_recent..] {
            let _ = self
                .inner
                .store
                .append_message(&self.inner.session_id, turn_idx, m, None);
        }

        let new_msgs = self
            .inner
            .store
            .active_messages_for_llm(&self.inner.session_id)?;
        let tokens_after = estimate_tokens(&new_msgs, 4000);
        let end = CompactionEndNotification {
            session_id: self.inner.session_id.clone(),
            tokens_before,
            tokens_after,
            summary_preview: Some(summary.chars().take(240).collect()),
            error_message: None,
        };
        let _ = self
            .inner
            .event_tx
            .send(AgentEvent::CompactionEnded(end.clone()));
        Ok(end)
    }

    async fn run_ephemeral_text(&self, provider_id: &str, model_id: &str, prompt: &str) -> Result<String> {
        let req = LlmRequest {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            system: vec![emu_llm::SystemBlock {
                text: "You are a concise technical summarizer.".into(),
                cache_breakpoint: false,
            }],
            messages: vec![LlmMessage::user_text(prompt)],
            tools: Vec::new(),
            reasoning: ReasoningConfig::default(),
            cache: CacheConfig {
                enabled: false,
                ..Default::default()
            },
            sampling: SamplingConfig::default(),
            max_output_tokens: 2048,
            cancel: CancellationToken::new(),
        };
        let (_, _, mut stream) = self.inner.llm.stream(req, None).await?;
        let mut text = String::new();
        while let Some(ev) = stream.next().await {
            if let Ok(StreamEvent::TextDelta(t)) = ev {
                text.push_str(&t);
            }
        }
        Ok(text)
    }

    /// Executes a complete user turn (with multi-step parallel tool dispatch, permissions,
    /// context guard, compaction, snapshots, and follow-up draining).
    pub async fn run_turn_text(
        &self,
        prompt_text: &str,
        images: Vec<ImageAttachment>,
        skill: Option<SkillInvocationMeta>,
    ) -> Result<TurnOutput> {
        let _guard = self.inner.turn_lock.lock().await;
        let cancel = CancellationToken::new();
        *self.inner.active_cancel.write() = Some(cancel.clone());

        let turn_idx = {
            let mut tc = self.inner.turn_counter.write();
            *tc += 1;
            *tc
        };

        let _ = self.inner.event_tx.send(AgentEvent::TurnStarted {
            session_id: self.inner.session_id.clone(),
            turn_idx,
        });

        let hook_out = self
            .inner
            .hooks
            .run(
                HookEvent::BeforePrompt,
                None,
                &json!({ "session_id": self.inner.session_id, "prompt": prompt_text }),
                &self.inner.cwd,
            )
            .await;
        if hook_out.blocked {
            *self.inner.active_cancel.write() = None;
            anyhow::bail!(
                "{}",
                hook_out
                    .message
                    .unwrap_or_else(|| "Blocked by BeforePrompt hook".into())
            );
        }

        // Capture pre-turn Git shadow snapshot for atomic `/undo`
        let before_oid = self
            .inner
            .snapshotter
            .as_ref()
            .and_then(|s| s.capture_tree().ok());

        // Expand structured skill invocation cleanly for the model while keeping display compact
        let mut effective_text = prompt_text.to_string();
        if let Some(ref sk) = skill
            && let Some((_, body)) = self.inner.skills.load_body(&sk.name)
        {
            let args_part = sk.args.as_deref().unwrap_or("");
            effective_text = format!(
                "<skill name=\"{}\" path=\"{}\">\n{}\n</skill>\n\n{}",
                sk.name, sk.path, body, args_part
            );
        }

        let mut user_parts = vec![ContentPart::Text {
            text: effective_text,
        }];
        for img in images {
            user_parts.push(ContentPart::Image(img));
        }
        let user_msg = LlmMessage {
            role: MessageRole::User,
            parts: user_parts,
        };
        self.inner.store.append_message(
            &self.inner.session_id,
            turn_idx,
            &user_msg,
            before_oid.clone(),
        )?;

        // Auto-title new session on turn 1
        if turn_idx == 1 {
            let short_title: String = prompt_text
                .lines()
                .next()
                .unwrap_or("New session")
                .trim()
                .chars()
                .take(64)
                .collect();
            if !short_title.is_empty() {
                let _ = self
                    .inner
                    .store
                    .update_session_title(&self.inner.session_id, &short_title);
                let _ = self.inner.event_tx.send(AgentEvent::SessionTitleUpdated {
                    session_id: self.inner.session_id.clone(),
                    title: short_title,
                });
            }
        }

        let mut loop_guard = LoopGuard::new(self.config_snapshot().loop_guard_max_repeats);
        let mut final_text = String::new();
        let mut final_stop = StopReason::EndTurn;
        let max_steps = self.config_snapshot().max_turns.max(1);

        for _step in 0..max_steps {
            if cancel.is_cancelled() {
                final_stop = StopReason::Cancelled;
                break;
            }

            // Inject any queued steering notes or IRC inbox messages
            let mut injected = Vec::new();
            {
                let mut sq = self.inner.steering_queue.write();
                while let Some(s) = sq.pop_front() {
                    injected.push(format!("<user-steering>\n{s}\n</user-steering>"));
                }
            }
            for pkt in self.inner.irc.drain_inbox(&self.inner.agent_id) {
                injected.push(format!(
                    "<agent-irc from=\"{}\">{}</agent-irc>",
                    pkt.from, pkt.body
                ));
            }
            if !injected.is_empty() {
                let steer_msg = LlmMessage::user_text(injected.join("\n"));
                let _ = self
                    .inner
                    .store
                    .append_message(&self.inner.session_id, turn_idx, &steer_msg, None);
            }

            let cfg = self.config_snapshot();
            let role = if cfg.permission_mode == PermissionMode::Plan {
                ModelRole::Plan
            } else {
                ModelRole::Default
            };
            let target = RoleRouter::resolve(&cfg, role);

            let mut history = self
                .inner
                .store
                .active_messages_for_llm(&self.inner.session_id)?;

            // Context Guard: supersede stale file reads
            if cfg.stale_read_supersede {
                history = supersede_stale_reads(&history);
            }

            let prompt_ctx = PromptContext {
                cwd: self.inner.cwd.to_string_lossy().into_owned(),
                mode: cfg.permission_mode,
                connected_to_termemu: *self.inner.connected_to_termemu.read(),
                skills: self.inner.skills.index_items(),
                discoverable_mcp_summary: self.inner.tools.discoverable_summary(),
                shared_memory_summary: load_shared_memory_summary(&self.inner.cwd),
                custom_instructions: None,
            };
            let system_blocks = build_system_blocks(&prompt_ctx);
            let sys_chars: usize = system_blocks.iter().map(|b| b.text.len()).sum();

            // Auto-compaction check before invoking provider
            if cfg.auto_compact_enabled
                && let Some((_, mspec)) = self
                    .inner
                    .llm
                    .resolve_model(&format!("{}/{}", target.provider_id, target.model_id))
            {
                let est = estimate_tokens(&history, sys_chars);
                let threshold = (mspec.context_window as f64
                    * (cfg.auto_compact_threshold_pct as f64 / 100.0))
                    as u64;
                if est >= threshold && history.len() > 6 {
                    let _ = self.compact_now("auto_threshold").await;
                    history = self
                        .inner
                        .store
                        .active_messages_for_llm(&self.inner.session_id)?;
                }
            }

            let llm_req = LlmRequest {
                provider_id: target.provider_id.clone(),
                model_id: target.model_id.clone(),
                system: system_blocks,
                messages: history,
                tools: self.inner.tools.essential_llm_definitions(),
                reasoning: ReasoningConfig {
                    effort: target.effort,
                    budget_tokens: None,
                    include_summary: true,
                },
                cache: CacheConfig {
                    enabled: cfg.prompt_cache_enabled,
                    ttl: if cfg.prompt_cache_ttl_1h {
                        CacheTtl::Extended1h
                    } else {
                        CacheTtl::Short5m
                    },
                    session_cache_key: Some(self.inner.session_id.clone()),
                },
                sampling: SamplingConfig::default(),
                max_output_tokens: target.max_output_tokens,
                cancel: cancel.clone(),
            };

            let sid_retry = self.inner.session_id.clone();
            let ev_retry = self.inner.event_tx.clone();
            let retry_cb = Arc::new(move |r: emu_llm::RetryStatusEvent| {
                if r.finished {
                    let _ = ev_retry.send(AgentEvent::RetryEnded(RetryEndNotification {
                        session_id: sid_retry.clone(),
                        success: r.success,
                        attempt: r.attempt,
                        final_error: if r.success {
                            None
                        } else {
                            Some(r.error_message)
                        },
                    }));
                } else {
                    let _ = ev_retry.send(AgentEvent::RetryStarted(RetryStartNotification {
                        session_id: sid_retry.clone(),
                        attempt: r.attempt,
                        max_attempts: r.max_attempts,
                        delay_ms: r.delay_ms,
                        error_message: r.error_message,
                    }));
                }
            });

            let (provider_spec, model_spec, mut stream) =
                match self.inner.llm.stream(llm_req, Some(retry_cb)).await {
                    Ok(ok) => ok,
                    Err(e) if e.kind == emu_llm::LlmErrorKind::Cancelled => {
                        final_stop = StopReason::Cancelled;
                        break;
                    }
                    Err(e) => {
                        *self.inner.active_cancel.write() = None;
                        return Err(e.into());
                    }
                };

            let mut thinking_buf = String::new();
            let mut thinking_sig: Option<String> = None;
            let mut thinking_opaque: Option<Value> = None;
            let mut text_buf = String::new();
            let mut pending_tools: BTreeMap<usize, (String, String, String, Option<String>)> =
                BTreeMap::new();
            let mut step_usage = TokenUsage::default();
            let mut step_stop = StopReason::EndTurn;

            while let Some(item) = stream.next().await {
                match item {
                    Ok(StreamEvent::ThinkingDelta(d)) => {
                        thinking_buf.push_str(&d);
                        let _ = self.inner.event_tx.send(AgentEvent::ThinkingDelta {
                            session_id: self.inner.session_id.clone(),
                            delta: d,
                        });
                    }
                    Ok(StreamEvent::ThinkingSignature {
                        signature,
                        provider_opaque,
                    }) => {
                        thinking_sig = Some(signature);
                        thinking_opaque = provider_opaque;
                    }
                    Ok(StreamEvent::TextDelta(d)) => {
                        text_buf.push_str(&d);
                        let _ = self.inner.event_tx.send(AgentEvent::TextDelta {
                            session_id: self.inner.session_id.clone(),
                            delta: d,
                        });
                    }
                    Ok(StreamEvent::ToolCallStart {
                        index,
                        id,
                        name,
                        thought_signature,
                    }) => {
                        pending_tools.insert(index, (id, name, String::new(), thought_signature));
                    }
                    Ok(StreamEvent::ToolCallArgsDelta { index, delta }) => {
                        if let Some(entry) = pending_tools.get_mut(&index) {
                            entry.2.push_str(&delta);
                        }
                    }
                    Ok(StreamEvent::ToolCallEnd { .. }) => {}
                    Ok(StreamEvent::Usage(u)) => {
                        step_usage.merge(&u);
                    }
                    Ok(StreamEvent::Done(sr)) => {
                        step_stop = sr;
                        break;
                    }
                    Err(e) => {
                        if e.kind == emu_llm::LlmErrorKind::Cancelled {
                            step_stop = StopReason::Cancelled;
                            break;
                        }
                        *self.inner.active_cancel.write() = None;
                        return Err(e.into());
                    }
                }
            }

            // Record exact step usage & USD cost into SQLite WAL and broadcast `_emu/usage`
            let cost_usd = model_spec.cost.estimate_usd(&step_usage);
            let step_breakdown = DetailedUsageBreakdown {
                input_tokens: step_usage.input_tokens,
                output_tokens: step_usage.output_tokens,
                cache_read_tokens: step_usage.cache_read_tokens,
                cache_write_tokens: step_usage.cache_write_tokens,
                reasoning_tokens: step_usage.reasoning_tokens,
                total_tokens: step_usage.total_tokens(),
                context_tokens: step_usage.context_tokens(),
                context_window: model_spec.context_window,
                cost_usd,
                provider: Some(provider_spec.id.clone()),
                model: Some(model_spec.id.clone()),
                role: Some(role.as_str().to_string()),
            };
            let cumulative_snap = {
                let mut cum = self.inner.cumulative_usage.write();
                cum.accumulate(&step_breakdown);
                cum.clone()
            };
            let _ = self.inner.event_tx.send(AgentEvent::UsageUpdated {
                session_id: self.inner.session_id.clone(),
                step: step_breakdown.clone(),
                cumulative: cumulative_snap,
            });
            let _ = self.record_sqlite_usage(&provider_spec.id, &model_spec.id, role, &step_usage, cost_usd);

            // Build & persist assistant message preserving thinking signatures & tool calls verbatim
            let mut assistant_parts = Vec::new();
            if !thinking_buf.is_empty() || thinking_sig.is_some() {
                assistant_parts.push(ContentPart::Thinking {
                    text: thinking_buf,
                    signature: thinking_sig,
                    provider_opaque: thinking_opaque,
                });
            }
            if !text_buf.is_empty() {
                final_text = text_buf.clone();
                assistant_parts.push(ContentPart::Text { text: text_buf });
            }

            let mut parsed_calls = Vec::new();
            for (_, (id, name, raw_args, thought_sig)) in pending_tools {
                let args: Value = serde_json::from_str(&raw_args).unwrap_or_else(|_| json!({}));
                assistant_parts.push(ContentPart::ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: args.clone(),
                    thought_signature: thought_sig,
                });
                parsed_calls.push((id, name, args));
            }

            if !assistant_parts.is_empty() {
                let amsg = LlmMessage {
                    role: MessageRole::Assistant,
                    parts: assistant_parts,
                };
                let _ = self
                    .inner
                    .store
                    .append_message(&self.inner.session_id, turn_idx, &amsg, None);
            }

            if step_stop == StopReason::Cancelled || parsed_calls.is_empty() {
                final_stop = step_stop;
                break;
            }

            // Optional Advisor interjection before mutating tool execution
            if cfg.advisor_enabled
                && parsed_calls.iter().any(|(_, n, _)| {
                    self.inner
                        .tools
                        .get(n)
                        .map(|t| t.spec().side_effect != ToolSideEffect::ReadOnly)
                        .unwrap_or(false)
                })
                && let Some(advice) = self.run_advisor_check(&parsed_calls).await
            {
                let _ = self.inner.event_tx.send(AgentEvent::Notice {
                    session_id: self.inner.session_id.clone(),
                    severity: NoticeSeverity::Info,
                    source: "advisor".into(),
                    message: advice.clone(),
                });
                self.enqueue_steering(format!("[Advisor review]: {advice}"));
            }

            // Dispatch tools: concurrent batch for pure read-only calls, sequential for mutations
            let all_readonly = parsed_calls.iter().all(|(_, name, _)| {
                self.inner
                    .tools
                    .get(name)
                    .map(|t| t.spec().side_effect == ToolSideEffect::ReadOnly)
                    .unwrap_or(false)
            });

            let results: Vec<(String, String, ToolOutput)> = if all_readonly && parsed_calls.len() > 1 {
                let futs = parsed_calls
                    .iter()
                    .map(|(cid, name, args)| self.execute_single_tool(cid, name, args, &cancel));
                futures::future::join_all(futs).await
            } else {
                let mut out = Vec::with_capacity(parsed_calls.len());
                for (cid, name, args) in &parsed_calls {
                    if cancel.is_cancelled() {
                        break;
                    }
                    out.push(self.execute_single_tool(cid, name, args, &cancel).await);
                }
                out
            };

            let mut result_parts = Vec::new();
            let mut loop_nudge: Option<String> = None;
            let artifacts_dir = dirs::home_dir()
                .map(|h| h.join(".emu").join("artifacts").join(&self.inner.session_id))
                .unwrap_or_else(|| PathBuf::from("/tmp/emu-artifacts"));

            for (cid, name, out) in results {
                let args_str = parsed_calls
                    .iter()
                    .find(|(id, _, _)| id == &cid)
                    .map(|(_, _, a)| a.to_string())
                    .unwrap_or_default();
                if let Some(nudge) = loop_guard.observe(&name, &args_str, out.is_error) {
                    loop_nudge = Some(nudge);
                }
                let (bounded_content, _) = spill_large_tool_output(
                    &artifacts_dir,
                    &cid,
                    &name,
                    &out.content,
                    cfg.tool_output_spill_bytes,
                );
                result_parts.push(ContentPart::ToolResult {
                    tool_call_id: cid,
                    tool_name: name,
                    content: bounded_content,
                    is_error: out.is_error,
                    images: out.images,
                });
            }

            if let Some(nudge) = loop_nudge {
                result_parts.push(ContentPart::Text { text: nudge });
            }

            if !result_parts.is_empty() {
                let tool_msg = LlmMessage {
                    role: MessageRole::Tool,
                    parts: result_parts,
                };
                let _ = self
                    .inner
                    .store
                    .append_message(&self.inner.session_id, turn_idx, &tool_msg, None);
            }
        }

        // Capture post-turn Git shadow snapshot for `/undo` & emit `_emu/checkpoint/recorded`
        if let (Some(snap), Some(before)) = (&self.inner.snapshotter, before_oid)
            && let Ok(after) = snap.capture_tree()
            && after != before
        {
            let changed: Vec<String> = snap
                .diff_changes(&before, &after)
                .unwrap_or_default()
                .into_iter()
                .map(|c| c.path)
                .collect();
            if !changed.is_empty() {
                self.inner.undo_stack.write().push(UndoEntry {
                    turn_idx,
                    before_oid: before,
                    after_oid: after.clone(),
                    prompt_text: prompt_text.to_string(),
                });
                self.inner.redo_stack.write().clear();
                let _ = self
                    .inner
                    .event_tx
                    .send(AgentEvent::CheckpointRecorded(CheckpointRecordedNotification {
                        session_id: self.inner.session_id.clone(),
                        turn_idx,
                        label: prompt_text.chars().take(60).collect(),
                        snapshot_oid: after,
                        files: changed,
                    }));
            }
        }

        let _ = self
            .inner
            .hooks
            .run(
                HookEvent::TurnEnd,
                None,
                &json!({ "session_id": self.inner.session_id, "turn_idx": turn_idx }),
                &self.inner.cwd,
            )
            .await;

        let cum = self.inner.cumulative_usage.read().clone();
        let _ = self.inner.event_tx.send(AgentEvent::TurnFinished {
            session_id: self.inner.session_id.clone(),
            turn_idx,
            stop_reason: final_stop,
            usage: cum.clone(),
        });

        *self.inner.active_cancel.write() = None;

        // Drain queued follow-up if present and not cancelled
        if final_stop != StopReason::Cancelled {
            let next_followup = self.inner.followup_queue.write().pop_front();
            if let Some(next_prompt) = next_followup {
                drop(_guard);
                return Box::pin(self.run_turn_text(&next_prompt, Vec::new(), None)).await;
            }
        }

        Ok(TurnOutput {
            stop_reason: final_stop,
            final_text,
            usage: cum,
        })
    }

    async fn execute_single_tool(
        &self,
        call_id: &str,
        tool_name: &str,
        args: &Value,
        cancel: &CancellationToken,
    ) -> (String, String, ToolOutput) {
        let Some(tool) = self.inner.tools.get(tool_name) else {
            return (
                call_id.to_string(),
                tool_name.to_string(),
                ToolOutput::err(format!("Unknown tool `{tool_name}`")),
            );
        };
        let spec = tool.spec();
        let target = tool.permission_target(args);
        let title = target
            .clone()
            .unwrap_or_else(|| spec.name.clone());

        let _ = self.inner.event_tx.send(AgentEvent::ToolCallStarted {
            session_id: self.inner.session_id.clone(),
            call_id: call_id.to_string(),
            tool_name: tool_name.to_string(),
            category: spec.category,
            title: title.clone(),
            raw_input: args.clone(),
        });

        // PreToolUse lifecycle hook
        let pre = self
            .inner
            .hooks
            .run(
                HookEvent::PreToolUse,
                Some(tool_name),
                &json!({ "tool": tool_name, "input": args }),
                &self.inner.cwd,
            )
            .await;
        if pre.blocked {
            let out = ToolOutput::err(
                pre.message
                    .unwrap_or_else(|| format!("Blocked by PreToolUse hook for `{tool_name}`")),
            );
            self.emit_tool_done(call_id, tool_name, spec.category, &out, 0);
            return (call_id.to_string(), tool_name.to_string(), out);
        }

        // Permission evaluation + human approval prompt if needed
        let check = self
            .inner
            .permissions
            .evaluate(tool_name, spec.side_effect, target.as_deref());
        match check.decision {
            PermissionDecision::Deny => {
                let out = ToolOutput::err(format!("Permission denied: {}", check.reason));
                self.emit_tool_done(call_id, tool_name, spec.category, &out, 0);
                return (call_id.to_string(), tool_name.to_string(), out);
            }
            PermissionDecision::Ask => {
                let res = self
                    .inner
                    .interaction
                    .request_permission(PermissionPromptRequest {
                        session_id: self.inner.session_id.clone(),
                        tool_call_id: call_id.to_string(),
                        tool_name: tool_name.to_string(),
                        title: title.clone(),
                        reason: check.reason,
                        pattern_key: check.pattern_key.clone(),
                        raw_input: args.clone(),
                    })
                    .await;
                match res {
                    PermissionResolution::AllowOnce => {}
                    PermissionResolution::AllowSession => {
                        self.inner.permissions.grant_session_pattern(check.pattern_key);
                    }
                    PermissionResolution::Deny => {
                        let out = ToolOutput::err("User denied tool execution");
                        self.emit_tool_done(call_id, tool_name, spec.category, &out, 0);
                        return (call_id.to_string(), tool_name.to_string(), out);
                    }
                }
            }
            PermissionDecision::Allow => {}
        }

        // Wire live output delta streaming (e.g. bash stdout/stderr)
        let (stream_tx, mut stream_rx) = mpsc::unbounded_channel::<ToolStreamDelta>();
        let ev_tx = self.inner.event_tx.clone();
        let sid_str = self.inner.session_id.clone();
        let stream_fwd = tokio::spawn(async move {
            while let Some(d) = stream_rx.recv().await {
                let _ = ev_tx.send(AgentEvent::ToolCallOutputDelta {
                    session_id: sid_str.clone(),
                    call_id: d.tool_call_id,
                    chunk: d.chunk,
                });
            }
        });

        let cfg = self.config_snapshot();
        let ctx = ToolContext {
            session_id: self.inner.session_id.clone(),
            agent_id: self.inner.agent_id.clone(),
            tool_call_id: call_id.to_string(),
            cwd: self.inner.cwd.clone(),
            cancel: cancel.clone(),
            output_tx: Some(stream_tx),
            elicitation: Some(Arc::new(RuntimeElicitationAdapter {
                session_id: self.inner.session_id.clone(),
                handler: self.inner.interaction.clone(),
            })),
            client_fs: self.inner.client_fs.read().clone(),
            post_edit: self.inner.post_edit.read().clone(),
            secret_values: self.inner.secret_values.read().clone(),
            redact_secrets: cfg.redact_secrets,
        };

        let started = Instant::now();
        let mut out = tool.execute(&ctx, args.clone()).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        drop(ctx);
        let _ = stream_fwd.await;

        if cfg.redact_secrets {
            let secrets = self.inner.secret_values.read().clone();
            for s in secrets.iter() {
                if s.len() >= 8 && out.content.contains(s.as_str()) {
                    out.content = out.content.replace(s.as_str(), "[REDACTED]");
                }
            }
        }

        if let Some(ref entries) = out.plan_entries {
            *self.inner.active_plan.write() = entries.clone();
            let _ = self.inner.event_tx.send(AgentEvent::PlanUpdated {
                session_id: self.inner.session_id.clone(),
                entries: entries.clone(),
            });
        }

        let _ = self
            .inner
            .hooks
            .run(
                HookEvent::PostToolUse,
                Some(tool_name),
                &json!({ "tool": tool_name, "is_error": out.is_error, "duration_ms": elapsed_ms }),
                &self.inner.cwd,
            )
            .await;

        self.emit_tool_done(call_id, tool_name, spec.category, &out, elapsed_ms);
        (call_id.to_string(), tool_name.to_string(), out)
    }

    fn emit_tool_done(
        &self,
        call_id: &str,
        tool_name: &str,
        category: crate::tools_api::ToolCategory,
        out: &ToolOutput,
        duration_ms: u64,
    ) {
        let _ = self.inner.event_tx.send(AgentEvent::ToolCallCompleted {
            session_id: self.inner.session_id.clone(),
            call_id: call_id.to_string(),
            tool_name: tool_name.to_string(),
            category,
            content: out.content.clone(),
            is_error: out.is_error,
            diffs: out.diffs.clone(),
            exit_code: out.exit_code,
            duration_ms,
            meta: out.meta.clone(),
        });
    }

    async fn run_advisor_check(&self, calls: &[(String, String, Value)]) -> Option<String> {
        let cfg = self.config_snapshot();
        let target = RoleRouter::resolve(&cfg, ModelRole::Advisor);
        let summary = calls
            .iter()
            .map(|(_, n, a)| format!("- {n}({})", a.to_string().chars().take(200).collect::<String>()))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "Review these planned agent actions. Reply with 'OK' if safe and sound, or a brief 1-2 sentence warning if you spot a bug or risk:\n{summary}"
        );
        let reply = self
            .run_ephemeral_text(&target.provider_id, &target.model_id, &prompt)
            .await
            .ok()?;
        let trimmed = reply.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("ok") || trimmed.starts_with("OK") {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn record_sqlite_usage(
        &self,
        provider: &str,
        model: &str,
        role: ModelRole,
        usage: &TokenUsage,
        cost_usd: f64,
    ) -> Result<()> {
        let project_key = self.inner.cwd.to_string_lossy().into_owned();
        let project_label = self
            .inner
            .cwd
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| project_key.clone());
        let day_epoch = Utc::now().timestamp().div_euclid(86_400);
        self.inner.store.record_usage(&UsageEventRecord {
            id: Uuid::new_v4().to_string(),
            session_id: self.inner.session_id.clone(),
            node_id: None,
            day_epoch,
            created_ms: now_ms(),
            project_key,
            project_label,
            provider: provider.to_string(),
            model: model.to_string(),
            role: role.as_str().to_string(),
            harness: "emu".to_string(),
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            total_tokens: usage.total_tokens(),
            cost_usd,
        })
    }
}

fn load_shared_memory_summary(cwd: &PathBuf) -> Option<String> {
    let base = std::env::var("OMP_AGENT_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".omp").join("agent")))?;
    let slug = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>();
    let mem_dir = base.join("memories");
    let mut blocks = Vec::new();
    if let Ok(global) = std::fs::read_to_string(mem_dir.join("GLOBAL.md"))
        && !global.trim().is_empty()
    {
        blocks.push(global);
    }
    let ws_dir = mem_dir.join(format!("--{slug}--"));
    for name in ["memory_summary.md", "MEMORY.md"] {
        if let Ok(txt) = std::fs::read_to_string(ws_dir.join(name))
            && !txt.trim().is_empty()
        {
            blocks.push(txt);
            break;
        }
    }
    if blocks.is_empty() {
        None
    } else {
        Some(blocks.join("\n\n"))
    }
}
