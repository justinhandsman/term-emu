//! Git-worktree-isolated parallel subagent orchestrator with schema-validated JSON results,
//! per-call identity (`call_id` per ADR-012), live steering, and idempotent worktree cleanup.

use crate::config::EmuConfig;
use crate::events::{AgentEvent, AutoDenyInteractionHandler};
use crate::irc::IrcBus;
use crate::runtime::AgentRuntime;
use crate::schema_validate::validate_json_schema;
use crate::store::SessionStore;
use crate::tools_api::ToolRegistry;
use anyhow::{Context, Result};
use emu_llm::LlmBackend;
use emu_protocol::config_schema::ModelRole;
use emu_protocol::emu_ext::{SubagentProgressNotification, SubagentStatus, SubagentStepSummary};
use emu_protocol::usage::DetailedUsageBreakdown;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tokio::sync::{Semaphore, broadcast, mpsc};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SubagentTaskSpec {
    pub title: String,
    pub prompt: String,
    pub role: ModelRole,
    pub parent_tool_call_id: Option<String>,
    pub output_schema: Option<Value>,
    pub isolate_worktree: bool,
    pub is_background: bool,
}

#[derive(Debug, Clone)]
pub struct SubagentOutcome {
    pub subagent_id: String,
    pub title: String,
    pub status: SubagentStatus,
    pub worktree_path: Option<PathBuf>,
    pub text: String,
    pub structured_result: Option<Value>,
    pub error: Option<String>,
    pub usage: DetailedUsageBreakdown,
}

struct LiveWorkerHandle {
    steer_tx: mpsc::UnboundedSender<String>,
    cancel: tokio_util::sync::CancellationToken,
    latest: SubagentProgressNotification,
    worktree_path: Option<PathBuf>,
}

pub struct SubagentManager {
    session_id: String,
    workspace_root: PathBuf,
    llm: Arc<dyn LlmBackend>,
    store: Arc<SessionStore>,
    tools: Arc<ToolRegistry>,
    irc: Arc<IrcBus>,
    event_tx: broadcast::Sender<AgentEvent>,
    semaphore: Arc<Semaphore>,
    workers: Arc<Mutex<HashMap<String, LiveWorkerHandle>>>,
    cleanup_worktrees: bool,
}

impl SubagentManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: String,
        workspace_root: PathBuf,
        llm: Arc<dyn LlmBackend>,
        store: Arc<SessionStore>,
        tools: Arc<ToolRegistry>,
        irc: Arc<IrcBus>,
        event_tx: broadcast::Sender<AgentEvent>,
        max_concurrency: usize,
        cleanup_worktrees: bool,
    ) -> Self {
        Self {
            session_id,
            workspace_root,
            llm,
            store,
            tools,
            irc,
            event_tx,
            semaphore: Arc::new(Semaphore::new(max_concurrency.max(1))),
            workers: Arc::new(Mutex::new(HashMap::new())),
            cleanup_worktrees,
        }
    }

    /// Steers a live running subagent mid-turn (`_emu/subagent/steer`).
    pub fn steer_worker(&self, subagent_id: &str, message: impl Into<String>) -> Result<()> {
        let msg = message.into();
        let workers = self.workers.lock();
        let handle = workers
            .get(subagent_id)
            .with_context(|| format!("subagent `{subagent_id}` not found"))?;
        let _ = self.irc.send("main", subagent_id, &msg, Some("steer".into()));
        handle
            .steer_tx
            .send(msg)
            .map_err(|_| anyhow::anyhow!("subagent `{subagent_id}` is no longer accepting steering"))
    }

    pub fn cancel_worker(&self, subagent_id: &str) {
        if let Some(w) = self.workers.lock().get(subagent_id) {
            w.cancel.cancel();
        }
    }

    pub fn list_snapshots(&self) -> Vec<SubagentProgressNotification> {
        self.workers
            .lock()
            .values()
            .map(|w| w.latest.clone())
            .collect()
    }

    /// Idempotent cleanup of stale `.worktrees/emu-*` directories left behind after crashes.
    pub fn prune_stale_worktrees(repo_root: &Path) {
        let _ = Command::new("git")
            .args(["worktree", "prune"])
            .current_dir(repo_root)
            .output();
    }

    /// Spawns a subagent (optionally isolated in its own Git worktree) and returns a JoinHandle.
    pub fn spawn_worker(
        &self,
        base_cfg: EmuConfig,
        spec: SubagentTaskSpec,
    ) -> (String, tokio::task::JoinHandle<SubagentOutcome>) {
        let subagent_id = format!("w-{}", &Uuid::new_v4().to_string()[..8]);
        let (steer_tx, mut steer_rx) = mpsc::unbounded_channel::<String>();
        let cancel = tokio_util::sync::CancellationToken::new();

        let target = crate::roles::RoleRouter::resolve(&base_cfg, spec.role);
        let model_label = format!("{}/{}", target.provider_id, target.model_id);

        let initial = SubagentProgressNotification {
            session_id: self.session_id.clone(),
            subagent_id: subagent_id.clone(),
            parent_tool_call_id: spec.parent_tool_call_id.clone(),
            title: spec.title.clone(),
            role: spec.role.as_str().to_string(),
            model: model_label.clone(),
            status: SubagentStatus::Queued,
            is_background: spec.is_background,
            worktree_path: None,
            current_tool: None,
            recent_steps: Vec::new(),
            output_preview: None,
            structured_result: None,
            error: None,
            usage: DetailedUsageBreakdown::default(),
        };
        let _ = self
            .event_tx
            .send(AgentEvent::SubagentProgress(initial.clone()));

        self.workers.lock().insert(
            subagent_id.clone(),
            LiveWorkerHandle {
                steer_tx,
                cancel: cancel.clone(),
                latest: initial.clone(),
                worktree_path: None,
            },
        );

        let sem = self.semaphore.clone();
        let workers = self.workers.clone();
        let parent_session_id = self.session_id.clone();
        let workspace_root = self.workspace_root.clone();
        let llm = self.llm.clone();
        let store = self.store.clone();
        let tools = self.tools.clone();
        let irc = self.irc.clone();
        let event_tx = self.event_tx.clone();
        let cleanup_wt = self.cleanup_worktrees;
        let wid = subagent_id.clone();

        let join = tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();

            let worktree_path = if spec.isolate_worktree {
                create_git_worktree(&workspace_root, &wid).ok()
            } else {
                None
            };
            let run_cwd = worktree_path.clone().unwrap_or_else(|| workspace_root.clone());

            {
                let mut map = workers.lock();
                if let Some(h) = map.get_mut(&wid) {
                    h.worktree_path = worktree_path.clone();
                    h.latest.worktree_path = worktree_path
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned());
                    h.latest.status = SubagentStatus::Running;
                    let _ = event_tx.send(AgentEvent::SubagentProgress(h.latest.clone()));
                }
            }

            let mut worker_cfg = base_cfg;
            worker_cfg.default_provider = target.provider_id;
            worker_cfg.default_model = target.model_id;
            worker_cfg.default_effort = target.effort;
            worker_cfg.git_snapshots_enabled = false;
            worker_cfg.advisor_enabled = false;

            let child_sess = store
                .create_session(
                    None,
                    format!("[subagent:{wid}] {}", spec.title),
                    run_cwd.to_string_lossy().into_owned(),
                    None,
                    model_label.clone(),
                )
                .ok();
            let child_sid = child_sess
                .map(|s| s.id)
                .unwrap_or_else(|| Uuid::new_v4().to_string());

            let runtime = AgentRuntime::new_worker(
                child_sid.clone(),
                wid.clone(),
                run_cwd.clone(),
                worker_cfg,
                llm,
                store,
                tools,
                Arc::new(AutoDenyInteractionHandler { allow_all: true }),
                irc.clone(),
            );

            // Forward child AgentEvents into structured SubagentProgressNotification frames (ADR-012 call_id tracking!)
            let mut sub_rx = runtime.subscribe();
            let workers_obs = workers.clone();
            let event_tx_obs = event_tx.clone();
            let wid_obs = wid.clone();
            let obs_task = tokio::spawn(async move {
                let mut acc_text = String::new();
                while let Ok(ev) = sub_rx.recv().await {
                    let mut map = workers_obs.lock();
                    let Some(h) = map.get_mut(&wid_obs) else {
                        break;
                    };
                    match ev {
                        AgentEvent::TextDelta { delta, .. } => {
                            acc_text.push_str(&delta);
                            let preview: String = acc_text.chars().rev().take(240).collect();
                            h.latest.output_preview = Some(preview.chars().rev().collect());
                            let _ = event_tx_obs
                                .send(AgentEvent::SubagentProgress(h.latest.clone()));
                        }
                        AgentEvent::ToolCallStarted {
                            call_id,
                            tool_name,
                            title,
                            ..
                        } => {
                            h.latest.current_tool = Some(format!("{tool_name}: {title}"));
                            if let Some(step) =
                                h.latest.recent_steps.iter_mut().find(|s| s.call_id == call_id)
                            {
                                step.status = "running".into();
                            } else {
                                h.latest.recent_steps.push(SubagentStepSummary {
                                    call_id,
                                    tool_name,
                                    label: title,
                                    status: "running".into(),
                                    duration_ms: None,
                                });
                                if h.latest.recent_steps.len() > 16 {
                                    h.latest.recent_steps.remove(0);
                                }
                            }
                            let _ = event_tx_obs
                                .send(AgentEvent::SubagentProgress(h.latest.clone()));
                        }
                        AgentEvent::ToolCallCompleted {
                            call_id,
                            is_error,
                            duration_ms,
                            ..
                        } => {
                            h.latest.current_tool = None;
                            if let Some(step) =
                                h.latest.recent_steps.iter_mut().find(|s| s.call_id == call_id)
                            {
                                step.status = if is_error { "failed" } else { "completed" }.into();
                                step.duration_ms = Some(duration_ms);
                            }
                            let _ = event_tx_obs
                                .send(AgentEvent::SubagentProgress(h.latest.clone()));
                        }
                        AgentEvent::UsageUpdated { cumulative, .. } => {
                            h.latest.usage = cumulative;
                            let _ = event_tx_obs
                                .send(AgentEvent::SubagentProgress(h.latest.clone()));
                        }
                        _ => {}
                    }
                }
            });

            // Forward mid-turn steering messages into the child runtime
            let runtime_steer = runtime.clone();
            let cancel_steer = cancel.clone();
            let steer_task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = cancel_steer.cancelled() => {
                            runtime_steer.cancel_active_turn();
                            break;
                        }
                        msg = steer_rx.recv() => {
                            match msg {
                                Some(m) => runtime_steer.enqueue_steering(m),
                                None => break,
                            }
                        }
                    }
                }
            });

            let mut prompt_text = spec.prompt.clone();
            if let Some(ref schema) = spec.output_schema {
                prompt_text.push_str(&format!(
                    "\n\nReturn your final answer strictly as valid JSON matching this JSON Schema:\n```json\n{}\n```",
                    serde_json::to_string_pretty(schema).unwrap_or_default()
                ));
            }

            let run_res = runtime.run_turn_text(&prompt_text, Vec::new(), None).await;
            steer_task.abort();
            obs_task.abort();

            let (mut status, text, mut structured_result, mut error, usage) = match run_res {
                Ok(out) => {
                    let st = if cancel.is_cancelled() {
                        SubagentStatus::Cancelled
                    } else {
                        SubagentStatus::Completed
                    };
                    (st, out.final_text, None, None, out.usage)
                }
                Err(e) => (
                    SubagentStatus::Failed,
                    String::new(),
                    None,
                    Some(e.to_string()),
                    DetailedUsageBreakdown::default(),
                ),
            };

            // Validate structured output schema if requested
            if status == SubagentStatus::Completed
                && let Some(ref schema) = spec.output_schema
            {
                match extract_json_payload(&text) {
                    Some(parsed) => match validate_json_schema(schema, &parsed) {
                        Ok(()) => structured_result = Some(parsed),
                        Err(errs) => {
                            status = SubagentStatus::Failed;
                            error = Some(format!(
                                "Subagent output failed JSON Schema validation: {}",
                                errs.join("; ")
                            ));
                        }
                    },
                    None => {
                        status = SubagentStatus::Failed;
                        error = Some("Subagent did not emit valid JSON for required schema".into());
                    }
                }
            }

            // Publish completion IRC packet back to parent
            let summary_msg = if let Some(ref err) = error {
                format!("Failed: {err}")
            } else {
                text.chars().take(400).collect()
            };
            let _ = irc.send(&wid, "main", summary_msg, Some("result".into()));

            if cleanup_wt && let Some(ref wt) = worktree_path {
                let _ = remove_git_worktree(&workspace_root, wt);
            }

            {
                let mut map = workers.lock();
                if let Some(h) = map.get_mut(&wid) {
                    h.latest.session_id = parent_session_id;
                    h.latest.status = status;
                    h.latest.current_tool = None;
                    h.latest.structured_result = structured_result.clone();
                    h.latest.error = error.clone();
                    h.latest.usage = usage.clone();
                    let _ = event_tx.send(AgentEvent::SubagentProgress(h.latest.clone()));
                }
            }

            SubagentOutcome {
                subagent_id: wid,
                title: spec.title,
                status,
                worktree_path,
                text,
                structured_result,
                error,
                usage,
            }
        });

        (subagent_id, join)
    }
}

fn create_git_worktree(repo_root: &Path, worker_id: &str) -> Result<PathBuf> {
    let wt_dir = repo_root.join(".worktrees").join(format!("emu-{worker_id}"));
    if let Some(parent) = wt_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let out = Command::new("git")
        .args(["worktree", "add", "--detach"])
        .arg(&wt_dir)
        .arg("HEAD")
        .current_dir(repo_root)
        .output()
        .context("spawning git worktree add")?;
    if !out.status.success() {
        anyhow::bail!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(wt_dir)
}

fn remove_git_worktree(repo_root: &Path, wt_dir: &Path) -> Result<()> {
    let _ = Command::new("git")
        .args(["worktree", "remove", "--force"])
        .arg(wt_dir)
        .current_dir(repo_root)
        .output();
    if wt_dir.exists() {
        let _ = std::fs::remove_dir_all(wt_dir);
    }
    Ok(())
}

fn extract_json_payload(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    if let Some(start) = trimmed.find("```json") {
        let after = &trimmed[start + 7..];
        if let Some(end) = after.find("```")
            && let Ok(v) = serde_json::from_str::<Value>(after[..end].trim())
        {
            return Some(v);
        }
    }
    if let (Some(s), Some(e)) = (trimmed.find('{'), trimmed.rfind('}'))
        && e > s
        && let Ok(v) = serde_json::from_str::<Value>(&trimmed[s..=e])
    {
        return Some(v);
    }
    None
}
