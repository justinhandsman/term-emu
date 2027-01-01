use crate::agent::{
    find_omp_session_jsonl, parse_omp_session_jsonl_usage, resolve_omp_binary,
};
use crate::automations::graph::{
    ValidationSeverity, render_template, topological_order, validate_workflow,
};
use crate::automations::model::{
    AutomationWorkflow, ConditionRule, EdgeCondition, GitOperation, IncomingAutomationEvent,
    RunMode, RunStatus, RunTriggerKind, SimMockOutcome, StepRunRecord, StepRunStatus, TriggerSpec,
    WorkflowNode, WorkflowNodeKind, WorkflowRun, automations_now_ms, format_duration_compact,
    truncate_one_line,
};
use crate::automations::schedule::describe_cron_human;
use crate::files::collect_git_modified_paths;
use crate::notifications::NotificationKind;
use crate::workspace::detect_git_context;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct WorkflowNotifyPayload {
    pub workflow_name: String,
    pub title: String,
    pub body: String,
    pub kind: NotificationKind,
    pub cwd: String,
}

#[derive(Debug, Clone)]
pub struct RunExecutionOptions {
    pub mode: RunMode,
    pub trigger: RunTriggerKind,
    pub trigger_detail: String,
    pub fallback_cwd: PathBuf,
    pub omp_binary_override: Option<String>,
    pub event: Option<IncomingAutomationEvent>,
    /// When simulating, optionally force Tests/Condition failure path to verify error recovery branches.
    pub simulate_fail_branch: bool,
    /// Visual step pacing delay in milliseconds during simulation (0 for tests).
    pub simulation_step_delay_ms: u64,
}

/// Executes a workflow end-to-end in either `RunMode::Simulation` (zero mutations, full
/// preflight checks, template rendering, branch routing) or `RunMode::Live` (real OMP agent,
/// real tests, real git commands, real notifications).
pub fn execute_workflow_run<F, N>(
    wf: &AutomationWorkflow,
    opts: RunExecutionOptions,
    cancel: Arc<AtomicBool>,
    on_progress: F,
    on_notify: N,
) -> WorkflowRun
where
    F: Fn(&WorkflowRun),
    N: Fn(WorkflowNotifyPayload),
{
    let effective_cwd = if wf.cwd.trim().is_empty() {
        opts.fallback_cwd.clone()
    } else {
        expand_tilde_path(wf.cwd.trim())
    };
    let cwd_str = effective_cwd.to_string_lossy().into_owned();

    let mut run = WorkflowRun {
        id: Uuid::new_v4(),
        workflow_id: wf.id,
        workflow_name: wf.name.clone(),
        mode: opts.mode,
        trigger: opts.trigger,
        trigger_detail: opts.trigger_detail.clone(),
        cwd: cwd_str.clone(),
        status: RunStatus::Running,
        started_at_ms: automations_now_ms(),
        finished_at_ms: None,
        steps: Vec::new(),
        traversed_edges: Vec::new(),
        total_cost_usd: 0.0,
        event_payload: opts.event.clone(),
    };

    // 1. Structural DAG validation gate
    let issues = validate_workflow(wf);
    let errors: Vec<_> = issues
        .iter()
        .filter(|i| i.severity == ValidationSeverity::Error)
        .collect();
    if !errors.is_empty() {
        let joined = errors
            .iter()
            .map(|e| format!("• {}", e.message))
            .collect::<Vec<_>>()
            .join("\n");
        run.steps.push(StepRunRecord {
            node_id: "validation".to_string(),
            node_label: "Graph Validation".to_string(),
            node_type: "trigger".to_string(),
            status: StepRunStatus::Failed,
            started_at_ms: run.started_at_ms,
            finished_at_ms: Some(automations_now_ms()),
            summary: format!("{} validation error(s)", errors.len()),
            command_preview: String::new(),
            resolved_prompt: String::new(),
            output: joined,
            warnings: Vec::new(),
            exit_code: Some(1),
            omp_session_id: None,
            cost_usd: 0.0,
            tokens_total: 0,
        });
        run.status = RunStatus::Failed;
        run.finished_at_ms = Some(automations_now_ms());
        on_progress(&run);
        return run;
    }

    let Ok(order) = topological_order(wf) else {
        run.status = RunStatus::Failed;
        run.finished_at_ms = Some(automations_now_ms());
        on_progress(&run);
        return run;
    };

    // Pre-populate pending step records so the UI canvas shows the full planned pipeline immediately.
    for node_id in &order {
        if let Some(node) = wf.node_by_id(node_id) {
            run.steps.push(StepRunRecord {
                node_id: node.id.clone(),
                node_label: node.label.clone(),
                node_type: node.kind.type_key().to_string(),
                status: StepRunStatus::Pending,
                started_at_ms: run.started_at_ms,
                finished_at_ms: None,
                summary: "Waiting…".to_string(),
                command_preview: String::new(),
                resolved_prompt: String::new(),
                output: String::new(),
                warnings: Vec::new(),
                exit_code: None,
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            });
        }
    }
    on_progress(&run);

    let primary_trigger_id = wf.trigger_node().map(|n| n.id.clone());
    let mut node_status: HashMap<String, StepRunStatus> = HashMap::new();
    let mut step_outputs: HashMap<String, String> = HashMap::new();
    let mut activated: HashSet<String> = HashSet::new();
    if let Some(tid) = primary_trigger_id {
        activated.insert(tid);
    }

    let mut had_warning = false;
    let mut had_unhandled_failure = false;
    let mut cancelled = false;

    for node_id in &order {
        let Some(node) = wf.node_by_id(node_id) else {
            continue;
        };

        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            if let Some(rec) = run.steps.iter_mut().find(|s| s.node_id == *node_id) {
                rec.status = StepRunStatus::Cancelled;
                rec.summary = "Cancelled".to_string();
                rec.finished_at_ms = Some(automations_now_ms());
            }
            node_status.insert(node_id.clone(), StepRunStatus::Cancelled);
            continue;
        }

        // Determine whether any incoming edge activates this node.
        let incoming = wf.incoming_edges(node_id);
        let is_active = if incoming.is_empty() {
            activated.contains(node_id)
        } else {
            let mut active_via_edge = false;
            for edge in &incoming {
                if let Some(&src_status) = node_status.get(&edge.from)
                    && edge_matches_status(edge.condition, src_status)
                {
                    active_via_edge = true;
                    if !run.traversed_edges.contains(&edge.id) {
                        run.traversed_edges.push(edge.id.clone());
                    }
                }
            }
            active_via_edge
        };

        if !is_active {
            if let Some(rec) = run.steps.iter_mut().find(|s| s.node_id == *node_id) {
                rec.status = StepRunStatus::Skipped;
                rec.summary = "Branch not taken".to_string();
                rec.finished_at_ms = Some(automations_now_ms());
            }
            node_status.insert(node_id.clone(), StepRunStatus::Skipped);
            on_progress(&run);
            continue;
        }

        // Compute predecessor status & output for template interpolation (`{{prev.output}}`) and Condition steps.
        let (prev_status, prev_output) = latest_active_predecessor(&incoming, &node_status, &step_outputs);

        let step_start = automations_now_ms();
        if let Some(rec) = run.steps.iter_mut().find(|s| s.node_id == *node_id) {
            rec.status = StepRunStatus::Running;
            rec.started_at_ms = step_start;
            rec.summary = if opts.mode == RunMode::Simulation {
                "Simulating preflight…".to_string()
            } else {
                "Running…".to_string()
            };
        }
        on_progress(&run);

        if opts.mode == RunMode::Simulation && opts.simulation_step_delay_ms > 0 {
            thread::sleep(Duration::from_millis(opts.simulation_step_delay_ms));
        }

        let outcome = match opts.mode {
            RunMode::Simulation => simulate_node(
                wf,
                node,
                &effective_cwd,
                &cwd_str,
                &opts,
                prev_status,
                &prev_output,
                &step_outputs,
            ),
            RunMode::Live => execute_live_node(
                wf,
                node,
                &effective_cwd,
                &cwd_str,
                &opts,
                prev_status,
                &prev_output,
                &step_outputs,
                &cancel,
                &on_notify,
            ),
        };

        let finished_ms = automations_now_ms();
        if !outcome.warnings.is_empty() || outcome.status == StepRunStatus::Warning {
            had_warning = true;
        }

        // Check whether a failed node has an explicit OnFailure recovery branch downstream.
        if outcome.status == StepRunStatus::Failed {
            let has_recovery = wf
                .outgoing_edges(node_id)
                .iter()
                .any(|e| e.condition == EdgeCondition::OnFailure);
            if !has_recovery {
                had_unhandled_failure = true;
            }
        }

        run.total_cost_usd += outcome.cost_usd;
        node_status.insert(node_id.clone(), outcome.status);
        step_outputs.insert(node_id.clone(), outcome.output.clone());

        if let Some(rec) = run.steps.iter_mut().find(|s| s.node_id == *node_id) {
            rec.status = outcome.status;
            rec.finished_at_ms = Some(finished_ms);
            rec.summary = outcome.summary;
            rec.command_preview = outcome.command_preview;
            rec.resolved_prompt = outcome.resolved_prompt;
            rec.output = outcome.output;
            rec.warnings = outcome.warnings;
            rec.exit_code = outcome.exit_code;
            rec.omp_session_id = outcome.omp_session_id;
            rec.cost_usd = outcome.cost_usd;
            rec.tokens_total = outcome.tokens_total;
        }
        on_progress(&run);
    }

    run.status = if cancelled || cancel.load(Ordering::Relaxed) {
        RunStatus::Cancelled
    } else if had_unhandled_failure {
        RunStatus::Failed
    } else if had_warning {
        RunStatus::Warning
    } else {
        RunStatus::Succeeded
    };
    run.finished_at_ms = Some(automations_now_ms());
    on_progress(&run);
    run
}

struct StepOutcome {
    status: StepRunStatus,
    summary: String,
    command_preview: String,
    resolved_prompt: String,
    output: String,
    warnings: Vec<String>,
    exit_code: Option<i32>,
    omp_session_id: Option<String>,
    cost_usd: f64,
    tokens_total: u64,
}

fn edge_matches_status(cond: EdgeCondition, src: StepRunStatus) -> bool {
    match src {
        StepRunStatus::Skipped | StepRunStatus::Pending | StepRunStatus::Cancelled => false,
        StepRunStatus::Succeeded | StepRunStatus::Warning => {
            matches!(cond, EdgeCondition::Always | EdgeCondition::OnSuccess)
        }
        StepRunStatus::Failed => {
            matches!(cond, EdgeCondition::Always | EdgeCondition::OnFailure)
        }
        StepRunStatus::Running => false,
    }
}

fn latest_active_predecessor(
    incoming: &[&crate::automations::model::WorkflowEdge],
    statuses: &HashMap<String, StepRunStatus>,
    outputs: &HashMap<String, String>,
) -> (StepRunStatus, String) {
    let mut best_status = StepRunStatus::Succeeded;
    let mut best_output = String::new();
    for edge in incoming {
        if let Some(&st) = statuses.get(&edge.from)
            && !matches!(st, StepRunStatus::Skipped | StepRunStatus::Pending)
        {
            best_status = st;
            if let Some(out) = outputs.get(&edge.from) {
                best_output = out.clone();
            }
        }
    }
    (best_status, best_output)
}

// ── Dry-Run Preflight Simulation Engine ──────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn simulate_node(
    wf: &AutomationWorkflow,
    node: &WorkflowNode,
    cwd: &Path,
    cwd_str: &str,
    opts: &RunExecutionOptions,
    prev_status: StepRunStatus,
    prev_output: &str,
    step_outputs: &HashMap<String, String>,
) -> StepOutcome {
    match &node.kind {
        WorkflowNodeKind::Trigger { trigger } => {
            let mut lines = vec![format!("Mode: Simulation (dry run — zero side effects)")];
            lines.push(format!("Workspace: {cwd_str}"));
            match trigger {
                TriggerSpec::Schedule(s) => {
                    lines.push(format!("Schedule: {} ({})", s.cron, describe_cron_human(&s.cron)));
                }
                TriggerSpec::Event(f) => {
                    lines.push(format!("Event source: {}", f.source.label()));
                    if !f.event_types.is_empty() {
                        lines.push(format!("Filter events: {}", f.event_types.join(", ")));
                    }
                }
                TriggerSpec::Manual => {
                    lines.push("Trigger: Manual invocation".to_string());
                }
            }
            if let Some(ev) = &opts.event {
                lines.push(format!(
                    "Payload: [{} · {}] {}",
                    ev.source.label(),
                    ev.event_type,
                    ev.title
                ));
                if !ev.repo_or_project.is_empty() {
                    lines.push(format!("Repo/Project: {}", ev.repo_or_project));
                }
                if !ev.branch_or_channel.is_empty() {
                    lines.push(format!("Branch/Channel: {}", ev.branch_or_channel));
                }
            }
            let mut warnings = Vec::new();
            if !cwd.is_dir() {
                warnings.push(format!("Working directory does not exist: {cwd_str}"));
            }
            StepOutcome {
                status: if warnings.is_empty() {
                    StepRunStatus::Succeeded
                } else {
                    StepRunStatus::Warning
                },
                summary: opts.trigger_detail.clone(),
                command_preview: trigger.short_label(),
                resolved_prompt: String::new(),
                output: lines.join("\n"),
                warnings,
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
        WorkflowNodeKind::Agent {
            prompt,
            model,
            thinking,
            approval_mode,
            tools,
            read_only,
            max_cost_usd,
            timeout_secs,
        } => {
            let rendered_prompt = render_template(
                prompt,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let omp_bin = resolve_omp_binary(opts.omp_binary_override.as_deref());
            let mut warnings = Vec::new();
            if omp_bin.is_none() {
                warnings.push(
                    "OMP binary not found on PATH. Install `omp` or set its path in Settings → Agent."
                        .to_string(),
                );
            }
            if !cwd.is_dir() {
                warnings.push(format!("Workspace directory `{cwd_str}` does not exist."));
            }
            if !*read_only && approval_mode.eq_ignore_ascii_case("yolo") {
                warnings.push(
                    "Approval mode is `yolo` (auto-approves edits & commands during live runs)."
                        .to_string(),
                );
            }

            let argv = build_omp_argv(
                omp_bin.as_deref(),
                cwd,
                "<new-session-uuid>",
                model,
                thinking,
                approval_mode,
                tools,
                *read_only,
                *max_cost_usd,
                *timeout_secs,
            );
            let est_prompt_tokens = ((rendered_prompt.len() as u64) / 4).max(1);
            let cmd_preview = argv.join(" ");

            let mut out = Vec::new();
            out.push(format!(
                "OMP binary: {}",
                omp_bin
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "NOT FOUND".to_string())
            ));
            out.push(format!(
                "Policy: {} · thinking={} · timeout={}s{}",
                if *read_only {
                    "read-only tools".to_string()
                } else {
                    format!("approval={approval_mode}")
                },
                thinking,
                timeout_secs,
                max_cost_usd
                    .map(|c| format!(" · max_cost=${c:.2}"))
                    .unwrap_or_default()
            ));
            out.push(format!(
                "Estimated prompt size: ~{est_prompt_tokens} tokens (0 tokens spent in simulation)"
            ));
            out.push(String::new());
            out.push("── Rendered OMP Prompt ──".to_string());
            out.push(rendered_prompt.clone());

            StepOutcome {
                status: if warnings.is_empty() {
                    StepRunStatus::Succeeded
                } else {
                    StepRunStatus::Warning
                },
                summary: format!(
                    "Preflight OK · ~{est_prompt_tokens} prompt tok{}",
                    if warnings.is_empty() {
                        ""
                    } else {
                        " · has notes"
                    }
                ),
                command_preview: cmd_preview,
                resolved_prompt: rendered_prompt,
                output: out.join("\n"),
                warnings,
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: est_prompt_tokens,
            }
        }
        WorkflowNodeKind::Tests {
            command,
            subdir,
            timeout_secs,
            sim_outcome,
        } => {
            let rendered_cmd = render_template(
                command,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let target_dir = if subdir.trim().is_empty() {
                cwd.to_path_buf()
            } else {
                cwd.join(subdir.trim())
            };
            let mut warnings = Vec::new();
            if !target_dir.is_dir() {
                warnings.push(format!(
                    "Test working directory `{}` does not exist.",
                    target_dir.display()
                ));
            }
            if let Some(bin_name) = first_command_token(&rendered_cmd)
                && !executable_exists_in_path(bin_name)
            {
                warnings.push(format!("Test runner `{bin_name}` was not found in PATH."));
            }

            let should_fail = match sim_outcome {
                SimMockOutcome::ForceFail => true,
                SimMockOutcome::ForcePass => false,
                SimMockOutcome::Auto => opts.simulate_fail_branch,
            };

            let status = if should_fail {
                StepRunStatus::Failed
            } else if !warnings.is_empty() {
                StepRunStatus::Warning
            } else {
                StepRunStatus::Succeeded
            };

            let summary = if should_fail {
                "Simulated test failure (testing fail branch)".to_string()
            } else {
                format!("Would run `{}` (timeout {}s)", truncate_one_line(&rendered_cmd, 34), timeout_secs)
            };

            let output = format!(
                "Directory: {}\nCommand: {}\nTimeout: {}s\nSimulated outcome: {}",
                target_dir.display(),
                rendered_cmd,
                timeout_secs,
                if should_fail {
                    "FAIL (exit 1 — exercises OnFailure recovery path)"
                } else {
                    "PASS (exit 0 — dry run, command not executed)"
                }
            );

            StepOutcome {
                status,
                summary,
                command_preview: rendered_cmd,
                resolved_prompt: String::new(),
                output,
                warnings,
                exit_code: Some(if should_fail { 1 } else { 0 }),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
        WorkflowNodeKind::Git {
            operation,
            branch,
            commit_message,
            pr_title,
            pr_body,
            custom_args,
        } => {
            let rendered_branch = render_template(
                branch,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_commit = render_template(
                commit_message,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_pr_title = render_template(
                pr_title,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_pr_body = render_template(
                pr_body,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_custom = render_template(
                custom_args,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );

            let cmd_preview = format_git_command_preview(
                *operation,
                &rendered_branch,
                &rendered_commit,
                &rendered_pr_title,
                &rendered_custom,
            );
            let git_ctx = detect_git_context(cwd);
            let dirty_files = if git_ctx.is_some() {
                collect_git_modified_paths(cwd).len()
            } else {
                0
            };

            let mut warnings = Vec::new();
            if git_ctx.is_none() {
                warnings.push(format!("`{cwd_str}` is not inside a Git repository."));
            }
            if *operation == GitOperation::CreateBranch && dirty_files > 0 {
                warnings.push(format!(
                    "Working tree currently has {dirty_files} uncommitted file(s)."
                ));
            }
            if *operation == GitOperation::CreatePr && !executable_exists_in_path("gh") {
                warnings.push("GitHub CLI (`gh`) not found in PATH for PR creation.".to_string());
            }
            if operation.is_mutating() {
                warnings.push(format!(
                    "Live run performs mutating Git step ({}) — skipped during simulation.",
                    operation.label()
                ));
            }

            let mut out = vec![format!("Planned command: {cmd_preview}")];
            if let Some(ctx) = git_ctx {
                out.push(format!(
                    "Detected repo: {} (branch: {}, dirty files: {})",
                    ctx.repo_root.display(),
                    ctx.branch.as_deref().unwrap_or("detached"),
                    dirty_files
                ));
            }
            if *operation == GitOperation::CreatePr && !rendered_pr_body.trim().is_empty() {
                out.push(format!("PR body preview:\n{rendered_pr_body}"));
            }
            out.push("Simulation result: 0 repository mutations performed.".to_string());

            StepOutcome {
                status: if warnings.is_empty() {
                    StepRunStatus::Succeeded
                } else {
                    StepRunStatus::Warning
                },
                summary: format!("Dry run: {}", operation.label()),
                command_preview: cmd_preview,
                resolved_prompt: String::new(),
                output: out.join("\n"),
                warnings,
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
        WorkflowNodeKind::Condition { rule, pattern } => {
            evaluate_condition_step(*rule, pattern, prev_status, prev_output, opts.event.as_ref(), true)
        }
        WorkflowNodeKind::Notify {
            title,
            body,
            severity,
        } => {
            let rendered_title = render_template(
                title,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_body = render_template(
                body,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            StepOutcome {
                status: StepRunStatus::Succeeded,
                summary: format!("Would notify: {}", truncate_one_line(&rendered_title, 42)),
                command_preview: format!("notify [{severity}]"),
                resolved_prompt: String::new(),
                output: format!(
                    "Severity: {severity}\nTitle: {rendered_title}\nBody: {rendered_body}\n(Suppressed in simulation)"
                ),
                warnings: Vec::new(),
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
    }
}

// ── Live Workflow Execution Engine ───────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn execute_live_node<N>(
    wf: &AutomationWorkflow,
    node: &WorkflowNode,
    cwd: &Path,
    cwd_str: &str,
    opts: &RunExecutionOptions,
    prev_status: StepRunStatus,
    prev_output: &str,
    step_outputs: &HashMap<String, String>,
    cancel: &Arc<AtomicBool>,
    on_notify: &N,
) -> StepOutcome
where
    N: Fn(WorkflowNotifyPayload),
{
    match &node.kind {
        WorkflowNodeKind::Trigger { trigger } => {
            let mut out = format!(
                "Triggered live run in {cwd_str}\nTrigger: {}\nDetail: {}",
                trigger.short_label(),
                opts.trigger_detail
            );
            if let Some(ev) = &opts.event {
                out.push_str(&format!(
                    "\nEvent: {} ({})\nTitle: {}",
                    ev.source.label(),
                    ev.event_type,
                    ev.title
                ));
                if !ev.body.is_empty() {
                    out.push_str(&format!("\nBody:\n{}", ev.body));
                }
            }
            StepOutcome {
                status: StepRunStatus::Succeeded,
                summary: opts.trigger_detail.clone(),
                command_preview: trigger.short_label(),
                resolved_prompt: String::new(),
                output: out,
                warnings: Vec::new(),
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
        WorkflowNodeKind::Agent {
            prompt,
            model,
            thinking,
            approval_mode,
            tools,
            read_only,
            max_cost_usd,
            timeout_secs,
        } => {
            let rendered_prompt = render_template(
                prompt,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let session_id = Uuid::new_v4().to_string();

            // Prefer first-party `emu ask --json` when available; fall back to `omp` if absent.
            if let Some(emu_bin) =
                crate::agent::resolve_agent_binary(crate::agent::AgentKind::Emu, None)
            {
                let mut emu_args: Vec<String> = vec![
                    "ask".to_string(),
                    "--json".to_string(),
                    "--cwd".to_string(),
                    cwd.to_string_lossy().into_owned(),
                    "--session".to_string(),
                    session_id.clone(),
                ];
                if !model.trim().is_empty() {
                    emu_args.push("--model".to_string());
                    emu_args.push(model.trim().to_string());
                }
                if !thinking.trim().is_empty() {
                    emu_args.push("--effort".to_string());
                    emu_args.push(thinking.trim().to_string());
                }
                let perm = if *read_only {
                    "supervised"
                } else {
                    match approval_mode.trim().to_ascii_lowercase().as_str() {
                        "yolo" | "full_access" | "full" => "full_access",
                        "write" | "auto_accept_edits" => "auto_accept_edits",
                        "auto" => "auto",
                        _ => "supervised",
                    }
                };
                emu_args.push("--permission-mode".to_string());
                emu_args.push(perm.to_string());
                if *read_only {
                    emu_args.push("--sandbox-mode".to_string());
                    emu_args.push("read_only".to_string());
                }
                let cmd_preview = format!("{} {}", emu_bin.display(), emu_args.join(" "));
                let mut cmd = Command::new(&emu_bin);
                cmd.args(&emu_args)
                    .arg(&rendered_prompt)
                    .current_dir(cwd)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                for (k, v) in crate::secrets::collect_agent_env_vars() {
                    cmd.env(k, v);
                }
                let timeout = Duration::from_secs((*timeout_secs).max(10));
                return match run_command_with_cancel(cmd, timeout, cancel) {
                    Ok(res) => {
                        let parsed = serde_json::from_str::<serde_json::Value>(
                            res.combined_output.trim(),
                        )
                        .ok();
                        let cost_usd = parsed
                            .as_ref()
                            .and_then(|v| v.pointer("/usage/costUsd").and_then(|c| c.as_f64()))
                            .unwrap_or(0.0);
                        let tokens_total = parsed
                            .as_ref()
                            .and_then(|v| {
                                v.pointer("/usage/totalTokens").and_then(|t| t.as_u64())
                            })
                            .unwrap_or(0);
                        let out_text = parsed
                            .as_ref()
                            .and_then(|v| v.get("text").and_then(|t| t.as_str()))
                            .map(str::to_string)
                            .unwrap_or(res.combined_output);
                        let status = if res.cancelled {
                            StepRunStatus::Cancelled
                        } else if res.exit_code == 0 {
                            StepRunStatus::Succeeded
                        } else {
                            StepRunStatus::Failed
                        };
                        let summary = if res.cancelled {
                            "Cancelled".to_string()
                        } else if res.timed_out {
                            format!("Timed out after {}s", timeout_secs)
                        } else if res.exit_code == 0 {
                            if cost_usd > 0.0 {
                                format!(
                                    "Emu completed · ${cost_usd:.3} · {}",
                                    format_duration_compact(res.duration_ms)
                                )
                            } else {
                                format!(
                                    "Emu completed · {}",
                                    format_duration_compact(res.duration_ms)
                                )
                            }
                        } else {
                            format!("Emu exited with code {}", res.exit_code)
                        };
                        StepOutcome {
                            status,
                            summary,
                            command_preview: cmd_preview,
                            resolved_prompt: rendered_prompt,
                            output: out_text,
                            warnings: Vec::new(),
                            exit_code: Some(res.exit_code),
                            omp_session_id: Some(session_id),
                            cost_usd,
                            tokens_total,
                        }
                    }
                    Err(err) => StepOutcome {
                        status: StepRunStatus::Failed,
                        summary: "Failed to spawn Emu".to_string(),
                        command_preview: cmd_preview,
                        resolved_prompt: rendered_prompt,
                        output: err,
                        warnings: Vec::new(),
                        exit_code: Some(1),
                        omp_session_id: None,
                        cost_usd: 0.0,
                        tokens_total: 0,
                    },
                };
            }

            let Some(omp_bin) = resolve_omp_binary(opts.omp_binary_override.as_deref()) else {
                return StepOutcome {
                    status: StepRunStatus::Failed,
                    summary: "Emu / OMP binary not found".to_string(),
                    command_preview: "emu ask ...".to_string(),
                    resolved_prompt: rendered_prompt,
                    output: "Could not locate `emu` or `omp` binary. Configure paths in Settings → Agent.".to_string(),
                    warnings: Vec::new(),
                    exit_code: Some(127),
                    omp_session_id: None,
                    cost_usd: 0.0,
                    tokens_total: 0,
                };
            };

            let argv = build_omp_argv(
                Some(&omp_bin),
                cwd,
                &session_id,
                model,
                thinking,
                approval_mode,
                tools,
                *read_only,
                *max_cost_usd,
                *timeout_secs,
            );
            let cmd_preview = argv.join(" ");

            let mut cmd = Command::new(&omp_bin);
            for arg in argv.iter().skip(1) {
                cmd.arg(arg);
            }
            cmd.arg(&rendered_prompt)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let timeout = Duration::from_secs((*timeout_secs).max(10));
            match run_command_with_cancel(cmd, timeout, cancel) {
                Ok(res) => {
                    let usage = find_omp_session_jsonl(&session_id)
                        .and_then(|p| parse_omp_session_jsonl_usage(&p));
                    let cost_usd = usage.as_ref().map(|u| u.cost_usd).unwrap_or(0.0);
                    let tokens_total = usage
                        .as_ref()
                        .map(|u| u.input_tokens + u.output_tokens + u.reasoning_tokens)
                        .unwrap_or(0);
                    let status = if res.cancelled {
                        StepRunStatus::Cancelled
                    } else if res.exit_code == 0 {
                        StepRunStatus::Succeeded
                    } else {
                        StepRunStatus::Failed
                    };
                    let summary = if res.cancelled {
                        "Cancelled".to_string()
                    } else if res.timed_out {
                        format!("Timed out after {}s", timeout_secs)
                    } else if res.exit_code == 0 {
                        if cost_usd > 0.0 {
                            format!(
                                "OMP completed · ${cost_usd:.3} · {}",
                                format_duration_compact(res.duration_ms)
                            )
                        } else {
                            format!(
                                "OMP completed · {}",
                                format_duration_compact(res.duration_ms)
                            )
                        }
                    } else {
                        format!("OMP exited with code {}", res.exit_code)
                    };
                    StepOutcome {
                        status,
                        summary,
                        command_preview: cmd_preview,
                        resolved_prompt: rendered_prompt,
                        output: res.combined_output,
                        warnings: Vec::new(),
                        exit_code: Some(res.exit_code),
                        omp_session_id: Some(session_id),
                        cost_usd,
                        tokens_total,
                    }
                }
                Err(err) => StepOutcome {
                    status: StepRunStatus::Failed,
                    summary: "Failed to spawn OMP".to_string(),
                    command_preview: cmd_preview,
                    resolved_prompt: rendered_prompt,
                    output: err,
                    warnings: Vec::new(),
                    exit_code: Some(1),
                    omp_session_id: None,
                    cost_usd: 0.0,
                    tokens_total: 0,
                },
            }
        }
        WorkflowNodeKind::Tests {
            command,
            subdir,
            timeout_secs,
            ..
        } => {
            let rendered_cmd = render_template(
                command,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let target_dir = if subdir.trim().is_empty() {
                cwd.to_path_buf()
            } else {
                cwd.join(subdir.trim())
            };
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-lc")
                .arg(&rendered_cmd)
                .current_dir(&target_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            let timeout = Duration::from_secs((*timeout_secs).max(5));
            match run_command_with_cancel(cmd, timeout, cancel) {
                Ok(res) => {
                    let parsed_summary = extract_test_summary(&res.combined_output);
                    let status = if res.cancelled {
                        StepRunStatus::Cancelled
                    } else if res.exit_code == 0 {
                        StepRunStatus::Succeeded
                    } else {
                        StepRunStatus::Failed
                    };
                    let summary = if res.cancelled {
                        "Cancelled".to_string()
                    } else if res.timed_out {
                        format!("Timed out after {}s", timeout_secs)
                    } else if let Some(s) = parsed_summary {
                        s
                    } else if res.exit_code == 0 {
                        format!("Tests passed · {}", format_duration_compact(res.duration_ms))
                    } else {
                        format!("Tests failed (exit {})", res.exit_code)
                    };
                    StepOutcome {
                        status,
                        summary,
                        command_preview: rendered_cmd,
                        resolved_prompt: String::new(),
                        output: res.combined_output,
                        warnings: Vec::new(),
                        exit_code: Some(res.exit_code),
                        omp_session_id: None,
                        cost_usd: 0.0,
                        tokens_total: 0,
                    }
                }
                Err(err) => StepOutcome {
                    status: StepRunStatus::Failed,
                    summary: "Failed to run tests".to_string(),
                    command_preview: rendered_cmd,
                    resolved_prompt: String::new(),
                    output: err,
                    warnings: Vec::new(),
                    exit_code: Some(1),
                    omp_session_id: None,
                    cost_usd: 0.0,
                    tokens_total: 0,
                },
            }
        }
        WorkflowNodeKind::Git {
            operation,
            branch,
            commit_message,
            pr_title,
            pr_body,
            custom_args,
        } => {
            let rendered_branch = render_template(
                branch,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_commit = render_template(
                commit_message,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_pr_title = render_template(
                pr_title,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_pr_body = render_template(
                pr_body,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_custom = render_template(
                custom_args,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            execute_live_git_step(
                *operation,
                cwd,
                &rendered_branch,
                &rendered_commit,
                &rendered_pr_title,
                &rendered_pr_body,
                &rendered_custom,
                cancel,
            )
        }
        WorkflowNodeKind::Condition { rule, pattern } => {
            evaluate_condition_step(*rule, pattern, prev_status, prev_output, opts.event.as_ref(), false)
        }
        WorkflowNodeKind::Notify {
            title,
            body,
            severity,
        } => {
            let rendered_title = render_template(
                title,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let rendered_body = render_template(
                body,
                &wf.name,
                cwd_str,
                opts.event.as_ref(),
                prev_output,
                step_outputs,
            );
            let kind = NotificationKind::parse_loose(severity).unwrap_or(NotificationKind::Completed);
            on_notify(WorkflowNotifyPayload {
                workflow_name: wf.name.clone(),
                title: rendered_title.clone(),
                body: rendered_body.clone(),
                kind,
                cwd: cwd_str.to_string(),
            });
            StepOutcome {
                status: StepRunStatus::Succeeded,
                summary: format!("Notified: {}", truncate_one_line(&rendered_title, 42)),
                command_preview: format!("notify [{severity}]"),
                resolved_prompt: String::new(),
                output: format!("Sent notification:\nTitle: {rendered_title}\nBody: {rendered_body}"),
                warnings: Vec::new(),
                exit_code: Some(0),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
    }
}

fn evaluate_condition_step(
    rule: ConditionRule,
    pattern: &str,
    prev_status: StepRunStatus,
    prev_output: &str,
    event: Option<&IncomingAutomationEvent>,
    is_simulation: bool,
) -> StepOutcome {
    let passed = match rule {
        ConditionRule::PreviousSucceeded => prev_status.is_terminal_ok(),
        ConditionRule::PreviousFailed => prev_status == StepRunStatus::Failed,
        ConditionRule::OutputContains => {
            let pat = pattern.trim();
            if pat.is_empty() {
                prev_status.is_terminal_ok()
            } else {
                prev_output
                    .to_ascii_lowercase()
                    .contains(&pat.to_ascii_lowercase())
            }
        }
        ConditionRule::OutputMatchesRegex => {
            let pat = pattern.trim();
            if pat.is_empty() {
                prev_status.is_terminal_ok()
            } else {
                Regex::new(pat)
                    .map(|re| re.is_match(prev_output))
                    .unwrap_or(false)
            }
        }
        ConditionRule::EventContains => {
            let pat = pattern.trim().to_ascii_lowercase();
            if pat.is_empty() {
                true
            } else if let Some(ev) = event {
                ev.title.to_ascii_lowercase().contains(&pat)
                    || ev.body.to_ascii_lowercase().contains(&pat)
            } else {
                false
            }
        }
    };

    let status = if passed {
        StepRunStatus::Succeeded
    } else {
        StepRunStatus::Failed
    };
    let mode_tag = if is_simulation { "Simulated " } else { "" };
    StepOutcome {
        status,
        summary: format!(
            "{mode_tag}{} → {}",
            rule.label(),
            if passed { "Pass branch" } else { "Fail branch" }
        ),
        command_preview: if pattern.trim().is_empty() {
            rule.label().to_string()
        } else {
            format!("{} ({})", rule.label(), pattern.trim())
        },
        resolved_prompt: String::new(),
        output: format!(
            "Rule: {}\nPattern: {}\nPredecessor status: {:?}\nEvaluation: {}",
            rule.label(),
            if pattern.trim().is_empty() { "—" } else { pattern.trim() },
            prev_status,
            if passed { "TRUE (routing OnSuccess)" } else { "FALSE (routing OnFailure)" }
        ),
        warnings: Vec::new(),
        exit_code: Some(if passed { 0 } else { 1 }),
        omp_session_id: None,
        cost_usd: 0.0,
        tokens_total: 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_live_git_step(
    operation: GitOperation,
    cwd: &Path,
    branch: &str,
    commit_message: &str,
    pr_title: &str,
    pr_body: &str,
    custom_args: &str,
    cancel: &Arc<AtomicBool>,
) -> StepOutcome {
    let preview = format_git_command_preview(operation, branch, commit_message, pr_title, custom_args);
    let timeout = Duration::from_secs(120);

    let run_git = |args: &[&str]| -> Result<CmdRunResult, String> {
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        run_command_with_cancel(cmd, timeout, cancel)
    };

    let result = match operation {
        GitOperation::Status => run_git(&["status", "--short", "--branch"]),
        GitOperation::Diff => run_git(&["diff", "--stat"]),
        GitOperation::CreateBranch => {
            let b = if branch.trim().is_empty() {
                "auto/workflow-update"
            } else {
                branch.trim()
            };
            run_git(&["checkout", "-B", b])
        }
        GitOperation::StageAndCommit => {
            let msg = if commit_message.trim().is_empty() {
                "chore: automated workflow update"
            } else {
                commit_message.trim()
            };
            match run_git(&["add", "-A"]) {
                Ok(add_res) if add_res.exit_code == 0 => run_git(&["commit", "-m", msg]),
                other => other,
            }
        }
        GitOperation::Push => {
            let b = if branch.trim().is_empty() {
                "HEAD"
            } else {
                branch.trim()
            };
            run_git(&["push", "-u", "origin", b])
        }
        GitOperation::CreatePr => {
            let title = if pr_title.trim().is_empty() {
                "Automated PR from TermEmu"
            } else {
                pr_title.trim()
            };
            let body = if pr_body.trim().is_empty() {
                "Created automatically by a TermEmu OMP workflow."
            } else {
                pr_body.trim()
            };
            let mut cmd = Command::new("gh");
            cmd.args(["pr", "create", "--title", title, "--body", body])
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            run_command_with_cancel(cmd, timeout, cancel)
        }
        GitOperation::Custom => {
            let tokens: Vec<&str> = custom_args.split_whitespace().collect();
            if tokens.is_empty() {
                Err("No git arguments specified".to_string())
            } else {
                run_git(&tokens)
            }
        }
    };

    match result {
        Ok(res) => {
            let status = if res.cancelled {
                StepRunStatus::Cancelled
            } else if res.exit_code == 0 {
                StepRunStatus::Succeeded
            } else {
                StepRunStatus::Failed
            };
            let summary = if res.exit_code == 0 {
                format!("{} OK", operation.label())
            } else {
                format!("{} failed (exit {})", operation.label(), res.exit_code)
            };
            StepOutcome {
                status,
                summary,
                command_preview: preview,
                resolved_prompt: String::new(),
                output: res.combined_output,
                warnings: Vec::new(),
                exit_code: Some(res.exit_code),
                omp_session_id: None,
                cost_usd: 0.0,
                tokens_total: 0,
            }
        }
        Err(err) => StepOutcome {
            status: StepRunStatus::Failed,
            summary: format!("{} error", operation.label()),
            command_preview: preview,
            resolved_prompt: String::new(),
            output: err,
            warnings: Vec::new(),
            exit_code: Some(1),
            omp_session_id: None,
            cost_usd: 0.0,
            tokens_total: 0,
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_omp_argv(
    omp_bin: Option<&Path>,
    cwd: &Path,
    session_id: &str,
    model: &str,
    thinking: &str,
    approval_mode: &str,
    tools: &str,
    read_only: bool,
    max_cost_usd: Option<f64>,
    timeout_secs: u64,
) -> Vec<String> {
    let mut argv = vec![
        omp_bin
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "omp".to_string()),
        "-p".to_string(),
        "--mode".to_string(),
        "text".to_string(),
        "--cwd".to_string(),
        cwd.display().to_string(),
        "--session-id".to_string(),
        session_id.to_string(),
    ];
    if !model.trim().is_empty() {
        argv.push("--model".to_string());
        argv.push(model.trim().to_string());
    }
    if !thinking.trim().is_empty() {
        argv.push("--thinking".to_string());
        argv.push(thinking.trim().to_string());
    }
    if read_only {
        argv.push("--no-tools".to_string());
        argv.push("--tools".to_string());
        argv.push("read,grep,glob,find,lsp,web_search".to_string());
    } else {
        if !tools.trim().is_empty() {
            argv.push("--tools".to_string());
            argv.push(tools.trim().to_string());
        }
        let ap = approval_mode.trim();
        if !ap.is_empty() {
            argv.push("--approval-mode".to_string());
            argv.push(ap.to_string());
        }
    }
    if let Some(cost) = max_cost_usd
        && cost > 0.0
    {
        argv.push("--max-cost".to_string());
        argv.push(format!("{cost:.2}"));
    }
    if timeout_secs > 0 {
        argv.push("--max-time".to_string());
        argv.push(timeout_secs.to_string());
    }
    argv
}

fn format_git_command_preview(
    operation: GitOperation,
    branch: &str,
    commit_message: &str,
    pr_title: &str,
    custom_args: &str,
) -> String {
    match operation {
        GitOperation::Status => "git status --short --branch".to_string(),
        GitOperation::Diff => "git diff --stat".to_string(),
        GitOperation::CreateBranch => {
            let b = if branch.trim().is_empty() {
                "auto/workflow-update"
            } else {
                branch.trim()
            };
            format!("git checkout -B {b}")
        }
        GitOperation::StageAndCommit => {
            let msg = if commit_message.trim().is_empty() {
                "chore: automated workflow update"
            } else {
                commit_message.trim()
            };
            format!("git add -A && git commit -m \"{msg}\"")
        }
        GitOperation::Push => {
            let b = if branch.trim().is_empty() {
                "HEAD"
            } else {
                branch.trim()
            };
            format!("git push -u origin {b}")
        }
        GitOperation::CreatePr => {
            let t = if pr_title.trim().is_empty() {
                "Automated PR from TermEmu"
            } else {
                pr_title.trim()
            };
            format!("gh pr create --title \"{t}\"")
        }
        GitOperation::Custom => format!("git {}", custom_args.trim()),
    }
}

struct CmdRunResult {
    exit_code: i32,
    combined_output: String,
    duration_ms: u64,
    cancelled: bool,
    timed_out: bool,
}

fn run_command_with_cancel(
    mut cmd: Command,
    timeout: Duration,
    cancel: &Arc<AtomicBool>,
) -> Result<CmdRunResult, String> {
    let start = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn process: {e}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut r) = stdout {
            let _ = r.read_to_string(&mut s);
        }
        s
    });
    let err_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut r) = stderr {
            let _ = r.read_to_string(&mut s);
        }
        s
    });

    let mut cancelled = false;
    let mut timed_out = false;
    let exit_code = loop {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = child.kill();
            let _ = child.wait();
            break -1;
        }
        if start.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break 124;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => thread::sleep(Duration::from_millis(60)),
            Err(_) => break -1,
        }
    };

    let stdout_str = out_handle.join().unwrap_or_default();
    let stderr_str = err_handle.join().unwrap_or_default();
    let mut combined = stdout_str;
    if !stderr_str.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_str);
    }
    if combined.len() > 64_000 {
        let cut = combined.len() - 48_000;
        let safe = combined.ceil_char_boundary(cut);
        combined.drain(..safe);
        combined.insert_str(0, "…(truncated)…\n");
    }

    Ok(CmdRunResult {
        exit_code,
        combined_output: combined,
        duration_ms: start.elapsed().as_millis() as u64,
        cancelled,
        timed_out,
    })
}

fn extract_test_summary(output: &str) -> Option<String> {
    for line in output.lines().rev() {
        let l = line.trim();
        if l.starts_with("test result:") {
            return Some(truncate_one_line(l, 56));
        }
        if (l.contains("passed") || l.contains("failed"))
            && (l.starts_with("Tests:") || l.contains(" in ") || l.starts_with("==="))
        {
            return Some(truncate_one_line(l, 56));
        }
    }
    None
}

fn first_command_token(cmd: &str) -> Option<&str> {
    for token in cmd.split_whitespace() {
        if token.contains('=') && !token.starts_with('/') {
            continue; // skip env var prefixes like RUST_LOG=info
        }
        return Some(token);
    }
    None
}

fn executable_exists_in_path(bin: &str) -> bool {
    let p = Path::new(bin);
    if p.is_absolute() || bin.contains('/') {
        return p.is_file();
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.join(bin).is_file() {
                return true;
            }
        }
    }
    false
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if raw == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(raw)
}
