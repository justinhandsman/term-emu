use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use term_core::{
    AutomationWebhookServer, AutomationWorkflow, CivilDate, CivilDateTime, ConditionRule,
    CronSchedule, EdgeCondition, EventSource, EventTriggerFilter, GitOperation, RunExecutionOptions,
    RunMode, RunStatus, RunTriggerKind, SimMockOutcome, StepRunStatus, TriggerSpec,
    ValidationSeverity, WebhookSecrets, WorkflowEdge, WorkflowNode, WorkflowNodeKind, WorkflowRun,
    WorkflowTemplateKind, automations_now_ms, build_calendar_entries, build_omp_argv,
    create_workflow_from_template, detect_git_context, execute_workflow_run, hmac_sha256_hex,
    load_automations_store, matches_event_trigger, parse_incoming_event,
    post_event_to_local_webhook, sample_event_for_source, sample_webhook_payload,
    save_automations_store, schedule_due_minute, seed_starter_store,
    slack_url_verification_challenge, validate_workflow, verify_webhook_signature,
    would_create_cycle,
};
use uuid::Uuid;

#[test]
fn cron_day_week_month_projection_and_due_minute() {
    let cron = CronSchedule::parse("0 9 * * 1-5").expect("valid weekday cron");
    let mon = CivilDate::new(2026, 12, 28);
    assert_eq!(mon.weekday_sun0(), 1);
    let mon_9am = CivilDateTime {
        date: mon,
        hour: 9,
        minute: 0,
        second: 0,
    };
    assert!(cron.matches(mon_9am));

    let sat = CivilDate::new(2026, 12, 26);
    assert_eq!(sat.weekday_sun0(), 6);
    assert!(!cron.matches(CivilDateTime {
        date: sat,
        hour: 9,
        minute: 0,
        second: 0,
    }));

    // Full week Mon Dec 28..Mon Jan 4 -> exactly 5 weekday runs
    let start_ms = mon.start_of_day_ms(0);
    let end_ms = mon.add_days(7).start_of_day_ms(0);
    assert_eq!(cron.occurrences_in_range(start_ms, end_ms, 0, 50).len(), 5);

    // Month grid is always 42 cells starting Monday
    let grid = CivilDate::new(2026, 12, 1).month_grid_42();
    assert_eq!(grid.len(), 42);
    assert_eq!(grid[0].weekday_mon0(), 0);

    // Scheduler due-minute deduplication
    let mut wf = create_workflow_from_template(WorkflowTemplateKind::WeekdayHealthSweep);
    wf.enabled = true;
    let ts = mon_9am.to_unix_ms(0);
    let due = schedule_due_minute(&wf, ts, 0).expect("due at 09:00 Monday");
    wf.last_scheduled_minute = Some(due);
    assert!(schedule_due_minute(&wf, ts + 20_000, 0).is_none());
}

#[test]
fn dag_validation_detects_cycles_and_disconnections() {
    let mut wf = create_workflow_from_template(WorkflowTemplateKind::GitHubPrReviewGate);
    let issues = validate_workflow(&wf);
    assert!(
        issues.iter().all(|i| i.severity != ValidationSeverity::Error),
        "starter template must validate cleanly: {issues:?}"
    );
    assert!(would_create_cycle(&wf, "tests_ci", "trigger"));

    wf.edges.push(WorkflowEdge {
        id: "cycle_edge".into(),
        from: "tests_ci".into(),
        to: "trigger".into(),
        condition: EdgeCondition::Always,
        label: String::new(),
    });
    let cyc = validate_workflow(&wf);
    assert!(
        cyc.iter()
            .any(|i| i.severity == ValidationSeverity::Error && i.message.contains("cycle"))
    );
}

#[test]
fn event_parsing_hmac_verification_and_matching_for_all_four_providers() {
    // GitHub
    let (mut gh_hdrs, gh_body) = sample_webhook_payload(EventSource::GitHub);
    let gh_secret = "gh-secret-key";
    gh_hdrs.insert(
        "x-hub-signature-256".into(),
        format!("sha256={}", hmac_sha256_hex(gh_secret.as_bytes(), gh_body.as_bytes())),
    );
    assert!(verify_webhook_signature(EventSource::GitHub, gh_secret, &gh_hdrs, gh_body.as_bytes()).is_ok());
    assert!(verify_webhook_signature(EventSource::GitHub, "bad", &gh_hdrs, gh_body.as_bytes()).is_err());

    let gh_ev = parse_incoming_event(EventSource::GitHub, &gh_hdrs, &gh_body, false);
    assert_eq!(gh_ev.event_type, "pull_request.opened");
    assert_eq!(gh_ev.repo_or_project, "acme/term-emu");
    assert_eq!(gh_ev.branch_or_channel, "feat/pty-resize-coalescing");

    let filter = EventTriggerFilter {
        source: EventSource::GitHub,
        event_types: vec!["pull_request".into()],
        repo_or_project: "term-emu".into(),
        branch_or_label: "needs-review".into(),
        text_contains: "PTY".into(),
    };
    assert!(matches_event_trigger(&filter, &gh_ev));

    // Slack challenge + HMAC
    let slack_body = r#"{"type":"url_verification","challenge":"chal-99"}"#;
    assert_eq!(slack_url_verification_challenge(slack_body).as_deref(), Some("chal-99"));
    let mut sl_hdrs = HashMap::new();
    sl_hdrs.insert("x-slack-request-timestamp".into(), "1700000123".into());
    let base = format!("v0:1700000123:{slack_body}");
    sl_hdrs.insert(
        "x-slack-signature".into(),
        format!("v0={}", hmac_sha256_hex(b"sl-sec", base.as_bytes())),
    );
    assert!(verify_webhook_signature(EventSource::Slack, "sl-sec", &sl_hdrs, slack_body.as_bytes()).is_ok());

    // Linear HMAC + parsing
    let (mut ln_hdrs, ln_body) = sample_webhook_payload(EventSource::Linear);
    ln_hdrs.insert(
        "linear-signature".into(),
        hmac_sha256_hex(b"lin-sec", ln_body.as_bytes()),
    );
    assert!(verify_webhook_signature(EventSource::Linear, "lin-sec", &ln_hdrs, ln_body.as_bytes()).is_ok());
    let ln_ev = parse_incoming_event(EventSource::Linear, &ln_hdrs, &ln_body, false);
    assert!(ln_ev.title.starts_with("ENG-412:"));
    assert_eq!(ln_ev.repo_or_project, "ENG");

    // Sentry HMAC + parsing
    let (mut sn_hdrs, sn_body) = sample_webhook_payload(EventSource::Sentry);
    sn_hdrs.insert(
        "sentry-hook-signature".into(),
        hmac_sha256_hex(b"sen-sec", sn_body.as_bytes()),
    );
    assert!(verify_webhook_signature(EventSource::Sentry, "sen-sec", &sn_hdrs, sn_body.as_bytes()).is_ok());
    let sn_ev = parse_incoming_event(EventSource::Sentry, &sn_hdrs, &sn_body, false);
    assert_eq!(sn_ev.repo_or_project, "term-emu-desktop");
    assert!(sn_ev.body.contains("terminal.rs:412"));
}

#[test]
fn simulation_traces_pass_and_fail_branches_without_side_effects() {
    let wf = create_workflow_from_template(WorkflowTemplateKind::GitHubPrReviewGate);
    let ev = sample_event_for_source(EventSource::GitHub);
    let dir = tempfile::tempdir().unwrap();

    let pass_run = execute_workflow_run(
        &wf,
        RunExecutionOptions {
            mode: RunMode::Simulation,
            trigger: RunTriggerKind::Event(EventSource::GitHub),
            trigger_detail: "Sim pass".into(),
            fallback_cwd: dir.path().to_path_buf(),
            omp_binary_override: None,
            event: Some(ev.clone()),
            simulate_fail_branch: false,
            simulation_step_delay_ms: 0,
        },
        Arc::new(AtomicBool::new(false)),
        |_| {},
        |_| panic!("simulation must not emit live notifications"),
    );
    assert!(matches!(pass_run.status, RunStatus::Succeeded | RunStatus::Warning));
    assert_eq!(pass_run.step_for_node("notify_ok").unwrap().status, StepRunStatus::Succeeded);
    assert_eq!(pass_run.step_for_node("agent_fix").unwrap().status, StepRunStatus::Skipped);
    assert!(pass_run.step_for_node("agent_review").unwrap().resolved_prompt.contains("PR #418"));

    let fail_run = execute_workflow_run(
        &wf,
        RunExecutionOptions {
            mode: RunMode::Simulation,
            trigger: RunTriggerKind::Event(EventSource::GitHub),
            trigger_detail: "Sim fail".into(),
            fallback_cwd: dir.path().to_path_buf(),
            omp_binary_override: None,
            event: Some(ev),
            simulate_fail_branch: true,
            simulation_step_delay_ms: 0,
        },
        Arc::new(AtomicBool::new(false)),
        |_| {},
        |_| panic!("simulation must not emit live notifications"),
    );
    assert_eq!(fail_run.step_for_node("tests_ci").unwrap().status, StepRunStatus::Failed);
    assert!(fail_run.step_for_node("agent_fix").unwrap().status.is_terminal_ok());
    assert_eq!(fail_run.step_for_node("notify_fix").unwrap().status, StepRunStatus::Succeeded);
    assert_eq!(fail_run.step_for_node("notify_ok").unwrap().status, StepRunStatus::Skipped);
}

#[test]
fn live_runner_executes_real_git_tests_condition_and_notify_and_webhook_server() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();

    let run_git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .status()
            .expect("git installed");
        assert!(st.success(), "git {args:?} failed");
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "test@term-emu.local"]);
    run_git(&["config", "user.name", "TermEmu Test"]);
    std::fs::write(cwd.join("hello.txt"), "initial\n").unwrap();
    run_git(&["add", "-A"]);
    run_git(&["commit", "-m", "init"]);

    let now = automations_now_ms();
    let wf = AutomationWorkflow {
        id: Uuid::new_v4(),
        name: "Live Git + Tests Pipeline".into(),
        description: "End-to-end live test".into(),
        enabled: true,
        cwd: cwd.to_string_lossy().into_owned(),
        nodes: vec![
            WorkflowNode {
                id: "trigger".into(),
                label: "Manual".into(),
                x: 0.0,
                y: 0.0,
                kind: WorkflowNodeKind::Trigger {
                    trigger: TriggerSpec::Manual,
                },
            },
            WorkflowNode {
                id: "git_branch".into(),
                label: "Create Branch".into(),
                x: 0.0,
                y: 0.0,
                kind: WorkflowNodeKind::Git {
                    operation: GitOperation::CreateBranch,
                    branch: "auto/live-test".into(),
                    commit_message: String::new(),
                    pr_title: String::new(),
                    pr_body: String::new(),
                    custom_args: String::new(),
                },
            },
            WorkflowNode {
                id: "tests_ok".into(),
                label: "Run Check".into(),
                x: 0.0,
                y: 0.0,
                kind: WorkflowNodeKind::Tests {
                    command: "echo 'test result: ok. 3 passed; 0 failed'".into(),
                    subdir: String::new(),
                    timeout_secs: 30,
                    sim_outcome: SimMockOutcome::Auto,
                },
            },
            WorkflowNode {
                id: "cond_ok".into(),
                label: "Check Passed".into(),
                x: 0.0,
                y: 0.0,
                kind: WorkflowNodeKind::Condition {
                    rule: ConditionRule::OutputContains,
                    pattern: "3 passed".into(),
                },
            },
            WorkflowNode {
                id: "notify_done".into(),
                label: "Notify".into(),
                x: 0.0,
                y: 0.0,
                kind: WorkflowNodeKind::Notify {
                    title: "{{workflow.name}} passed".into(),
                    body: "Branch ready".into(),
                    severity: "completed".into(),
                },
            },
        ],
        edges: vec![
            WorkflowEdge {
                id: "e1".into(),
                from: "trigger".into(),
                to: "git_branch".into(),
                condition: EdgeCondition::Always,
                label: String::new(),
            },
            WorkflowEdge {
                id: "e2".into(),
                from: "git_branch".into(),
                to: "tests_ok".into(),
                condition: EdgeCondition::OnSuccess,
                label: String::new(),
            },
            WorkflowEdge {
                id: "e3".into(),
                from: "tests_ok".into(),
                to: "cond_ok".into(),
                condition: EdgeCondition::OnSuccess,
                label: String::new(),
            },
            WorkflowEdge {
                id: "e4".into(),
                from: "cond_ok".into(),
                to: "notify_done".into(),
                condition: EdgeCondition::OnSuccess,
                label: String::new(),
            },
        ],
        created_at_ms: now,
        updated_at_ms: now,
        last_scheduled_minute: None,
    };

    let notifications = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let n_cb = Arc::clone(&notifications);
    let run = execute_workflow_run(
        &wf,
        RunExecutionOptions {
            mode: RunMode::Live,
            trigger: RunTriggerKind::Manual,
            trigger_detail: "Integration test".into(),
            fallback_cwd: cwd.to_path_buf(),
            omp_binary_override: None,
            event: None,
            simulate_fail_branch: false,
            simulation_step_delay_ms: 0,
        },
        Arc::new(AtomicBool::new(false)),
        |_| {},
        move |p| n_cb.lock().push(p),
    );
    assert_eq!(run.status, RunStatus::Succeeded);
    assert_eq!(detect_git_context(cwd).unwrap().branch.as_deref(), Some("auto/live-test"));
    assert_eq!(notifications.lock().len(), 1);
    assert_eq!(notifications.lock()[0].title, "Live Git + Tests Pipeline passed");

    // Live loopback HTTP webhook server test
    let received = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let rec_bg = Arc::clone(&received);
    let server = AutomationWebhookServer::start(0, WebhookSecrets::default(), move |ev, sim| {
        rec_bg.lock().push((ev, sim));
    })
    .expect("bind webhook server");
    let (_, gh_body) = sample_webhook_payload(EventSource::GitHub);
    let resp = post_event_to_local_webhook(
        server.addr.port(),
        EventSource::GitHub,
        Some("pull_request"),
        &gh_body,
        true,
    )
    .expect("POST github event");
    assert!(resp.contains("\"accepted\":true"));
    assert_eq!(received.lock().len(), 1);
    assert!(received.lock()[0].1);

    // OMP argv builder + store round-trip + calendar filtering
    let argv = build_omp_argv(
        Some(Path::new("/usr/local/bin/omp")),
        cwd,
        "11111111-2222-3333-4444-555555555555",
        "claude-sonnet",
        "high",
        "yolo",
        "",
        true,
        Some(1.25),
        240,
    );
    assert!(argv.contains(&"--session-id".to_string()));
    assert!(argv.contains(&"--no-tools".to_string()));

    let store_path = cwd.join("automations.json");
    let mut store = seed_starter_store();
    let day = CivilDate::new(2026, 12, 28);
    let run_ts = CivilDateTime {
        date: day,
        hour: 10,
        minute: 30,
        second: 0,
    }
    .to_unix_ms(0);
    store.runs.push(WorkflowRun {
        id: Uuid::new_v4(),
        workflow_id: store.workflows[0].id,
        workflow_name: store.workflows[0].name.clone(),
        mode: RunMode::Simulation,
        trigger: RunTriggerKind::Event(EventSource::GitHub),
        trigger_detail: "Sim run".into(),
        cwd: "/tmp".into(),
        status: RunStatus::Succeeded,
        started_at_ms: run_ts,
        finished_at_ms: Some(run_ts + 500),
        steps: Vec::new(),
        traversed_edges: Vec::new(),
        total_cost_usd: 0.0,
        event_payload: None,
    });
    save_automations_store(&store_path, &store).expect("save store");
    let loaded = load_automations_store(&store_path);
    let entries = build_calendar_entries(
        &loaded.workflows,
        &loaded.runs,
        day.start_of_day_ms(0),
        day.add_days(7).start_of_day_ms(0),
        day.start_of_day_ms(0),
        0,
        true,
        true,
    );
    assert_eq!(entries.len(), 6);
}
