use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use term_core::{
    AutomationWebhookServer, AutomationsStore, EventSource, IncomingAutomationEvent,
    MAX_EVENT_LOG, MAX_RUN_HISTORY, RunExecutionOptions, RunMode, RunTriggerKind, TriggerSpec,
    WorkflowNotifyPayload, WorkflowRun, automations_now_ms, describe_cron_human,
    execute_workflow_run, load_automations_store, local_tz_offset_secs, matches_event_trigger,
    sample_event_for_source, save_automations_store, schedule_due_minute, seed_starter_store,
};
use uuid::Uuid;

/// Shared, thread-safe runtime owning the persistent `AutomationsStore`, live workflow
/// executions, cancellation flags, scheduler state, and the local loopback webhook server.
pub struct AutomationRuntime {
    store: RwLock<AutomationsStore>,
    store_path: Option<PathBuf>,
    revision: AtomicU64,
    active_cancels: Mutex<HashMap<Uuid, Arc<AtomicBool>>>,
    webhook_server: Mutex<Option<AutomationWebhookServer>>,
    webhook_error: RwLock<Option<String>>,
    pending_notifications: Mutex<Vec<WorkflowNotifyPayload>>,
    fallback_cwd: RwLock<PathBuf>,
    omp_binary_override: RwLock<Option<String>>,
}

impl AutomationRuntime {
    pub fn new(
        store_path: Option<PathBuf>,
        fallback_cwd: PathBuf,
        omp_binary_override: Option<String>,
        start_webhook_listener: bool,
    ) -> Arc<Self> {
        let store = match &store_path {
            Some(p) => load_automations_store(p),
            None => seed_starter_store(),
        };
        let rt = Arc::new(Self {
            store: RwLock::new(store),
            store_path,
            revision: AtomicU64::new(1),
            active_cancels: Mutex::new(HashMap::new()),
            webhook_server: Mutex::new(None),
            webhook_error: RwLock::new(None),
            pending_notifications: Mutex::new(Vec::new()),
            fallback_cwd: RwLock::new(fallback_cwd),
            omp_binary_override: RwLock::new(omp_binary_override),
        });
        if start_webhook_listener {
            rt.sync_webhook_server();
        }
        rt
    }

    pub fn set_environment(&self, fallback_cwd: PathBuf, omp_binary_override: Option<String>) {
        *self.fallback_cwd.write() = fallback_cwd;
        *self.omp_binary_override.write() = omp_binary_override;
    }

    pub fn fallback_cwd(&self) -> PathBuf {
        self.fallback_cwd.read().clone()
    }

    pub fn omp_binary_override(&self) -> Option<String> {
        self.omp_binary_override.read().clone()
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> AutomationsStore {
        self.store.read().clone()
    }

    pub fn active_run_count(&self) -> usize {
        self.active_cancels.lock().len()
    }

    pub fn active_run_for_workflow(&self, wf_id: Uuid) -> Option<Uuid> {
        let active = self.active_cancels.lock();
        if active.is_empty() {
            return None;
        }
        let store = self.store.read();
        store
            .runs
            .iter()
            .find(|r| r.workflow_id == wf_id && active.contains_key(&r.id))
            .map(|r| r.id)
    }

    pub fn mutate_store<R>(&self, f: impl FnOnce(&mut AutomationsStore) -> R) -> R {
        let res = {
            let mut guard = self.store.write();
            f(&mut guard)
        };
        self.bump();
        self.persist_store();
        res
    }

    fn persist_store(&self) {
        let Some(path) = &self.store_path else {
            return;
        };
        let snap = self.store.read().clone();
        if let Err(err) = save_automations_store(path, &snap) {
            tracing::warn!("Failed to persist automations store: {err}");
        }
    }

    pub fn webhook_status(&self) -> (bool, Option<u16>, Option<String>) {
        let srv = self.webhook_server.lock();
        let err = self.webhook_error.read().clone();
        match srv.as_ref() {
            Some(s) => (true, Some(s.addr.port()), err),
            None => (false, None, err),
        }
    }

    pub fn sync_webhook_server(self: &Arc<Self>) {
        let cfg = self.store.read().webhook.clone();
        let mut guard = self.webhook_server.lock();

        if !cfg.enabled {
            *guard = None;
            *self.webhook_error.write() = None;
            self.bump();
            return;
        }

        if let Some(existing) = guard.as_ref()
            && existing.addr.port() == cfg.port
        {
            existing.update_secrets(cfg.secrets);
            *self.webhook_error.write() = None;
            self.bump();
            return;
        }

        // Stop old listener before binding new port.
        *guard = None;
        let weak_rt = Arc::downgrade(self);
        match AutomationWebhookServer::start(cfg.port, cfg.secrets, move |event, force_simulate| {
            if let Some(rt) = weak_rt.upgrade() {
                rt.dispatch_incoming_event(event, force_simulate);
            }
        }) {
            Ok(server) => {
                *guard = Some(server);
                *self.webhook_error.write() = None;
            }
            Err(err) => {
                *self.webhook_error.write() = Some(err.to_string());
            }
        }
        self.bump();
    }

    pub fn cancel_run(&self, run_id: Uuid) {
        if let Some(flag) = self.active_cancels.lock().get(&run_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn drain_pending_notifications(&self) -> Vec<WorkflowNotifyPayload> {
        let mut guard = self.pending_notifications.lock();
        std::mem::take(&mut *guard)
    }

    /// Launches a workflow in either `RunMode::Simulation` or `RunMode::Live` on a background thread.
    pub fn launch_workflow_run(
        self: &Arc<Self>,
        workflow_id: Uuid,
        mode: RunMode,
        trigger: RunTriggerKind,
        trigger_detail: String,
        event: Option<IncomingAutomationEvent>,
        simulate_fail_branch: bool,
    ) -> Option<Uuid> {
        let wf = self
            .store
            .read()
            .workflows
            .iter()
            .find(|w| w.id == workflow_id)
            .cloned()?;

        let resolved_event = event.or_else(|| {
            if mode == RunMode::Simulation
                && let TriggerSpec::Event(filter) = wf.trigger_spec()
            {
                return Some(sample_event_for_source(filter.source));
            }
            None
        });

        let fallback_cwd = self.fallback_cwd();
        let omp_binary_override = self.omp_binary_override();

        // Reserve run slot synchronously so callers immediately get the `RunId` to select on canvas.
        let run_placeholder = WorkflowRun {
            id: Uuid::new_v4(),
            workflow_id: wf.id,
            workflow_name: wf.name.clone(),
            mode,
            trigger,
            trigger_detail: trigger_detail.clone(),
            cwd: if wf.cwd.trim().is_empty() {
                fallback_cwd.to_string_lossy().into_owned()
            } else {
                wf.cwd.clone()
            },
            status: term_core::RunStatus::Queued,
            started_at_ms: automations_now_ms(),
            finished_at_ms: None,
            steps: Vec::new(),
            traversed_edges: Vec::new(),
            total_cost_usd: 0.0,
            event_payload: resolved_event.clone(),
        };
        let run_id = run_placeholder.id;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active_cancels.lock().insert(run_id, Arc::clone(&cancel));
        {
            let mut st = self.store.write();
            st.runs.insert(0, run_placeholder);
            if st.runs.len() > MAX_RUN_HISTORY {
                st.runs.truncate(MAX_RUN_HISTORY);
            }
        }
        self.bump();

        let rt = Arc::clone(self);
        let opts = RunExecutionOptions {
            mode,
            trigger,
            trigger_detail,
            fallback_cwd,
            omp_binary_override,
            event: resolved_event,
            simulate_fail_branch,
            simulation_step_delay_ms: if mode == RunMode::Simulation { 150 } else { 0 },
        };

        let _ = thread::Builder::new()
            .name(format!("workflow-run-{}", &run_id.to_string()[..8]))
            .spawn(move || {
                let rt_prog = Arc::clone(&rt);
                let rt_notif = Arc::clone(&rt);
                let mut final_run = execute_workflow_run(
                    &wf,
                    opts,
                    cancel,
                    move |progress| {
                        let mut patched = progress.clone();
                        patched.id = run_id;
                        rt_prog.upsert_run(patched, false);
                    },
                    move |notif| {
                        rt_notif.pending_notifications.lock().push(notif);
                        rt_notif.bump();
                    },
                );
                final_run.id = run_id;
                rt.active_cancels.lock().remove(&run_id);
                rt.upsert_run(final_run, true);
            });

        Some(run_id)
    }

    fn upsert_run(&self, run: WorkflowRun, persist: bool) {
        {
            let mut st = self.store.write();
            if let Some(slot) = st.runs.iter_mut().find(|r| r.id == run.id) {
                *slot = run;
            } else {
                st.runs.insert(0, run);
                if st.runs.len() > MAX_RUN_HISTORY {
                    st.runs.truncate(MAX_RUN_HISTORY);
                }
            }
        }
        self.bump();
        if persist {
            self.persist_store();
        }
    }

    /// Routes an incoming GitHub, Slack, Linear, or Sentry event to matching enabled workflows
    /// and logs the delivery in `store.event_logs`. Returns the spawned `RunId`s.
    pub fn dispatch_incoming_event(
        self: &Arc<Self>,
        mut event: IncomingAutomationEvent,
        force_simulate: bool,
    ) -> Vec<Uuid> {
        let matched_ids: Vec<(Uuid, String)> = {
            let st = self.store.read();
            st.workflows
                .iter()
                .filter(|wf| {
                    // When simulating an explicit test event, match enabled workflows first;
                    // if none are enabled for that source, fall back to any matching workflow.
                    if let TriggerSpec::Event(filter) = wf.trigger_spec() {
                        wf.enabled && matches_event_trigger(&filter, &event)
                    } else {
                        false
                    }
                })
                .map(|wf| (wf.id, wf.name.clone()))
                .collect()
        };

        let matched_ids = if matched_ids.is_empty() && force_simulate {
            let st = self.store.read();
            st.workflows
                .iter()
                .filter(|wf| {
                    if let TriggerSpec::Event(filter) = wf.trigger_spec() {
                        matches_event_trigger(&filter, &event)
                    } else {
                        false
                    }
                })
                .map(|wf| (wf.id, wf.name.clone()))
                .collect()
        } else {
            matched_ids
        };

        event.matched_workflows = matched_ids.iter().map(|(id, _)| *id).collect();
        event.simulated = force_simulate;

        {
            let mut st = self.store.write();
            st.event_logs.insert(0, event.clone());
            if st.event_logs.len() > MAX_EVENT_LOG {
                st.event_logs.truncate(MAX_EVENT_LOG);
            }
        }
        self.bump();
        self.persist_store();

        let mode = if force_simulate {
            RunMode::Simulation
        } else {
            RunMode::Live
        };
        let detail = format!("{} · {}: {}", event.source.label(), event.event_type, event.title);

        let mut spawned = Vec::new();
        for (wf_id, _) in matched_ids {
            if let Some(rid) = self.launch_workflow_run(
                wf_id,
                mode,
                RunTriggerKind::Event(event.source),
                detail.clone(),
                Some(event.clone()),
                false,
            ) {
                spawned.push(rid);
            }
        }
        spawned
    }

    /// Periodic scheduler check (called every ~15s by `ShellView`). Fires any enabled
    /// schedule-triggered workflow whose cron expression matches the current local minute.
    pub fn tick_scheduler(self: &Arc<Self>) -> usize {
        let now_ms = automations_now_ms();
        let tz = local_tz_offset_secs();
        let mut due: Vec<(Uuid, String, i64)> = Vec::new();
        {
            let st = self.store.read();
            for wf in &st.workflows {
                if let Some(minute_bucket) = schedule_due_minute(wf, now_ms, tz) {
                    let detail = match wf.trigger_spec() {
                        TriggerSpec::Schedule(s) => {
                            format!("Scheduled · {}", describe_cron_human(&s.cron))
                        }
                        _ => "Scheduled run".to_string(),
                    };
                    due.push((wf.id, detail, minute_bucket));
                }
            }
        }

        if due.is_empty() {
            return 0;
        }

        {
            let mut st = self.store.write();
            for (wf_id, _, minute_bucket) in &due {
                if let Some(wf) = st.workflows.iter_mut().find(|w| w.id == *wf_id) {
                    wf.last_scheduled_minute = Some(*minute_bucket);
                }
            }
        }
        self.persist_store();

        let mut fired = 0;
        for (wf_id, detail, _) in due {
            if self
                .launch_workflow_run(
                    wf_id,
                    RunMode::Live,
                    RunTriggerKind::Schedule,
                    detail,
                    None,
                    false,
                )
                .is_some()
            {
                fired += 1;
            }
        }
        fired
    }

    pub fn count_workflows_for_source(&self, source: EventSource) -> (usize, usize) {
        let st = self.store.read();
        let mut total = 0;
        let mut enabled = 0;
        for wf in &st.workflows {
            if wf.trigger_spec().event_source() == Some(source) {
                total += 1;
                if wf.enabled {
                    enabled += 1;
                }
            }
        }
        (enabled, total)
    }
}
