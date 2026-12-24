use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use term_core::*;

#[test]
fn split_tree_three_pane_layout_and_directional_nav() {
    let top = PaneId::new();
    let bottom_left = PaneId::new();
    let bottom_right = PaneId::new();

    // Recreate the reference screenshot layout: top full, bottom split 50/50 left & right.
    let mut root = SplitNode::leaf(top);
    assert!(root.split_pane(top, SplitAxis::Vertical, bottom_left));
    assert!(root.split_pane(bottom_left, SplitAxis::Horizontal, bottom_right));

    assert_eq!(root.pane_count(), 3);
    assert_eq!(root.pane_ids(), vec![top, bottom_left, bottom_right]);

    let bounds = Rect::new(0.0, 0.0, 1000.0, 800.0);
    let gutter = 6.0;
    let rects: HashMap<PaneId, Rect> = root.compute_rects(bounds, gutter).into_iter().collect();

    assert!(rects[&top].height > 390.0 && rects[&top].width == 1000.0);
    assert!(rects[&bottom_left].y > rects[&top].bottom());
    assert!(rects[&bottom_right].x > rects[&bottom_left].right());

    // Directional focus navigation
    assert_eq!(
        root.find_neighbor(bottom_left, Direction::Right, bounds, gutter),
        Some(bottom_right)
    );
    assert_eq!(
        root.find_neighbor(bottom_right, Direction::Left, bounds, gutter),
        Some(bottom_left)
    );
    assert_eq!(
        root.find_neighbor(bottom_left, Direction::Up, bounds, gutter),
        Some(top)
    );
    assert_eq!(
        root.find_neighbor(bottom_right, Direction::Up, bounds, gutter),
        Some(top)
    );
    assert!(root
        .find_neighbor(top, Direction::Down, bounds, gutter)
        .is_some());
    assert_eq!(
        root.find_neighbor(top, Direction::Up, bounds, gutter),
        None
    );

    // Ratio clamping
    if let SplitNode::Split { id, .. } = root {
        assert!(root.set_ratio(id, 0.01));
        let clamped_rects: HashMap<PaneId, Rect> =
            root.compute_rects(bounds, gutter).into_iter().collect();
        assert!((clamped_rects[&top].height / (800.0 - gutter) - 0.15).abs() < 0.01);
    }

    // Swap and move panes back and forth
    assert!(root.swap_panes(bottom_left, bottom_right));
    assert_eq!(root.pane_ids(), vec![top, bottom_right, bottom_left]);
    assert!(root.swap_panes(bottom_left, bottom_right));
    assert_eq!(root.pane_ids(), vec![top, bottom_left, bottom_right]);

    // Move top pane to the right of bottom_right (re-dock across splits)
    assert!(root.move_pane(top, bottom_right, PaneDropZone::Right));
    assert_eq!(root.pane_ids(), vec![bottom_left, bottom_right, top]);

    // Move top pane back above bottom_left
    assert!(root.move_pane(top, bottom_left, PaneDropZone::Top));
    assert_eq!(root.pane_ids(), vec![top, bottom_left, bottom_right]);

    // Remove bottom_left -> bottom_right collapses up cleanly
    assert_eq!(root.remove_pane(bottom_left), RemoveResult::Removed);
    assert_eq!(root.pane_ids(), vec![top, bottom_right]);
    assert_eq!(root.remove_pane(top), RemoveResult::Removed);
    assert_eq!(root.pane_ids(), vec![bottom_right]);
    assert_eq!(root.remove_pane(bottom_right), RemoveResult::RemovedRoot);
}

#[test]
fn workspace_crud_filtering_and_persistence_roundtrip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let proj_a = tmp.path().join("alpha");
    let proj_b = tmp.path().join("beta");
    std::fs::create_dir_all(&proj_a).unwrap();
    std::fs::create_dir_all(proj_b.join(".git")).unwrap();
    std::fs::write(proj_b.join(".git/HEAD"), "ref: refs/heads/feat/ade\n").unwrap();

    let mut ws = WorkspaceModel::new_default(proj_a.clone());
    assert_eq!(ws.spaces.len(), 1);
    assert!(ws.spaces[0].git.is_none());

    let (space_b, tab_b, pane_b) = ws.create_space("Project: beta", proj_b.clone(), Some(0xa78bfa));
    assert_eq!(ws.active_space_id, space_b);
    assert_eq!(
        ws.space(space_b).unwrap().git.as_ref().and_then(|g| g.branch.as_deref()),
        Some("feat/ade")
    );

    let (tab_b2, _pane_b2) = ws.create_tab(space_b, None).unwrap();
    ws.rename_tab(tab_b, Some("agy-term".to_string()));
    assert_eq!(ws.space(space_b).unwrap().tabs.len(), 2);

    // Filter tabs by custom title & live OSC title
    let mut live_titles = HashMap::new();
    live_titles.insert(pane_b, "claude-code".to_string());

    let filtered = ws.filter_spaces("agy", &live_titles);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].space_id, space_b);
    assert_eq!(filtered[0].matching_tabs, vec![tab_b]);

    // Split active pane
    let split_pane = ws.split_active_pane(SplitAxis::Horizontal, None).unwrap();
    assert_eq!(ws.focused_pane_id(), Some(split_pane));

    // Close tab falls back cleanly
    let (removed, spawned) = ws.close_tab(space_b, tab_b2).unwrap();
    assert_eq!(removed.len(), 2);
    assert!(spawned.is_none());
    assert_eq!(ws.space(space_b).unwrap().active_tab_id, Some(tab_b));

    // Closing the final tab enters the clean no-pane state, and launching a pane recovers seamlessly
    let (removed_last, spawned_last) = ws.close_tab(space_b, tab_b).unwrap();
    assert_eq!(removed_last.len(), 1);
    assert!(spawned_last.is_none());
    assert!(ws.space(space_b).unwrap().tabs.is_empty());
    assert!(ws.active_tab().is_none());

    let reopened = ws.split_active_pane(SplitAxis::Horizontal, None).unwrap();
    assert_eq!(ws.focused_pane_id(), Some(reopened));
    assert_eq!(ws.space(space_b).unwrap().tabs.len(), 1);

    // Persistence round-trip
    let settings = AppSettings {
        font_size: 15.0,
        ui_density: UiDensity::Compact,
        ..AppSettings::default()
    };
    let session_path = tmp.path().join("session.json");
    save_session(&session_path, &PersistedSession::new(ws.clone(), settings.clone())).unwrap();

    let loaded = load_session(&session_path).unwrap().expect("session exists");
    assert_eq!(loaded.workspace.spaces.len(), 2);
    assert_eq!(loaded.workspace.active_space_id, space_b);
    assert_eq!(loaded.settings.font_size, 15.0);
    assert_eq!(loaded.settings.ui_density, UiDensity::Compact);
}

#[test]
fn osc_scanner_chunked_and_activity_state_machine() {
    let mut scanner = OscScanner::new();

    // Feed OSC 7 split across two byte chunks with percent-encoded spaces
    let ev1 = scanner.advance(b"hello\x1b]7;file://macbook/Users/justin/my%20");
    assert!(ev1.is_empty());
    let ev2 = scanner.advance(b"project\x07world");
    assert_eq!(
        ev2,
        vec![OscEvent::CwdChanged(PathBuf::from(
            "/Users/justin/my project"
        ))]
    );

    // OSC 9 notification (with ST terminator) + ignore progress 9;4;
    let ev3 = scanner.advance(b"\x1b]9;4;1;50\x07\x1b]9;Build finished!\x1b\\");
    assert_eq!(
        ev3,
        vec![OscEvent::Notification {
            title: None,
            body: "Build finished!".to_string()
        }]
    );

    // OSC 777 notification
    let ev4 = scanner.advance(b"\x1b]777;notify;Agent;Waiting for approval\x07");
    assert_eq!(
        ev4,
        vec![OscEvent::Notification {
            title: Some("Agent".to_string()),
            body: "Waiting for approval".to_string()
        }]
    );

    // Session classifier
    assert_eq!(classify_session("agy-term", None), SessionKind::Agent);
    assert_eq!(classify_session("claude", None), SessionKind::Agent);
    assert_eq!(classify_session("nvim src/main.rs", None), SessionKind::Editor);
    assert_eq!(classify_session("zsh", None), SessionKind::Shell);
    assert_eq!(classify_session("pnpm dev", None), SessionKind::Server);

    // Activity state machine
    let mut tracker = ActivityTracker::new();
    let p = PaneId::new();
    tracker.register_pane(p);
    assert_eq!(tracker.pane_state(p), ActivityState::Idle);

    assert!(tracker.mark_output(p, 1000));
    assert_eq!(tracker.pane_state(p), ActivityState::Working);

    // Quiet before timeout -> still Working
    assert!(tracker.check_idle_transitions(2000, 1500).is_empty());
    // Quiet past timeout -> Idle
    assert_eq!(tracker.check_idle_transitions(2600, 1500), vec![p]);
    assert_eq!(tracker.pane_state(p), ActivityState::Idle);

    // Unfocused notification -> NeedsAttention + unread count 1
    tracker.mark_attention(p, None, None, Some("Claude".into()), "Done".into(), 3000, false);
    assert!(matches!(
        tracker.pane_state(p),
        ActivityState::NeedsAttention { .. }
    ));
    assert_eq!(tracker.unread_count(), 1);

    // Focus clears NeedsAttention & marks notification read
    assert!(tracker.mark_focused(p));
    assert_eq!(tracker.pane_state(p), ActivityState::Idle);
    assert_eq!(tracker.unread_count(), 0);

    tracker.mark_exited(p, Some(0));
    assert_eq!(tracker.pane_state(p), ActivityState::Exited(Some(0)));
}

#[test]
fn selection_modes_coordinates_and_search() {
    let engine = TerminalEngine::new_headless(40, 10, 100);
    engine.advance_bytes(b"hello_world /Users/test/file.rs\r\n");
    engine.advance_bytes(b"second line with rust_gpui token\r\n");
    engine.advance_bytes(b"col1   col2   col3\r\n");

    // Simple character selection: "hello_world" on line 0 cols 0..10
    engine.start_selection(
        SelectionType::Simple,
        Point::new(Line(0), Column(0)),
        Side::Left,
    );
    engine.update_selection(Point::new(Line(0), Column(10)), Side::Right);
    assert_eq!(engine.selection_text().as_deref(), Some("hello_world"));

    // Semantic (double-click) selection on "/Users/test/file.rs"
    engine.start_selection(
        SelectionType::Semantic,
        Point::new(Line(0), Column(15)),
        Side::Left,
    );
    assert_eq!(
        engine.selection_text().as_deref(),
        Some("/Users/test/file.rs")
    );

    // Lines (triple-click) selection
    engine.start_selection(
        SelectionType::Lines,
        Point::new(Line(1), Column(3)),
        Side::Left,
    );
    let line_sel = engine.selection_text().unwrap();
    assert!(line_sel.starts_with("second line with rust_gpui token"));

    // Block selection across rows 0..1, cols 0..5
    engine.start_selection(
        SelectionType::Block,
        Point::new(Line(0), Column(0)),
        Side::Left,
    );
    engine.update_selection(Point::new(Line(1), Column(5)), Side::Right);
    assert_eq!(engine.selection_text().as_deref(), Some("hello_\nsecond"));

    // Coordinate mapping with display_offset = 5
    let (pt, side) = pixel_to_grid_point(24.0, 42.0, 10.0, 20.0, 10, 40, 5);
    assert_eq!(pt, Point::new(Line(-3), Column(2)));
    assert_eq!(side, Side::Left);
    let (pt2, side2) = pixel_to_grid_point(26.0, 42.0, 10.0, 20.0, 10, 40, 5);
    assert_eq!(pt2, Point::new(Line(-3), Column(2)));
    assert_eq!(side2, Side::Right);

    // Auto-scroll velocity outside pane edges
    assert!(auto_scroll_delta(-25.0, 0.0, 200.0, 20.0) > 0);
    assert!(auto_scroll_delta(225.0, 0.0, 200.0, 20.0) < 0);
    assert_eq!(auto_scroll_delta(50.0, 0.0, 200.0, 20.0), 0);

    // Search matches
    let matches = engine.find_matches("RUST_GPUI", false);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].line, 1);
    assert_eq!(engine.find_matches("RUST_GPUI", true).len(), 0);
}

#[test]
fn input_key_paste_and_mouse_encoding() {
    let normal = TermMode::default();
    let app = TermMode::default() | TermMode::APP_CURSOR;

    // Ctrl+C -> 0x03
    assert_eq!(
        encode_key(
            KeyInput::Char('c'),
            KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(vec![0x03])
    );

    // Option+b (Meta) -> ESC b, Option+Shift+f -> ESC F, Option+Shift+. -> ESC >
    assert_eq!(
        encode_key(
            KeyInput::Char('b'),
            KeyModifiers {
                alt: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(b"\x1bb".to_vec())
    );
    assert_eq!(
        encode_key(
            KeyInput::Char('f'),
            KeyModifiers {
                alt: true,
                shift: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(b"\x1bF".to_vec())
    );
    assert_eq!(
        encode_key(
            KeyInput::Char('.'),
            KeyModifiers {
                alt: true,
                shift: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(b"\x1b>".to_vec())
    );
    assert_eq!(
        encode_key(
            KeyInput::Backspace,
            KeyModifiers {
                alt: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(vec![0x1b, 0x7f])
    );
    assert_eq!(
        encode_key(
            KeyInput::Space,
            KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(vec![0x00])
    );

    // Arrows: normal vs APP_CURSOR vs Ctrl+Up
    assert_eq!(
        encode_key(KeyInput::Up, KeyModifiers::default(), normal, true),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        encode_key(KeyInput::Up, KeyModifiers::default(), app, true),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        encode_key(
            KeyInput::Up,
            KeyModifiers {
                ctrl: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(b"\x1b[1;5A".to_vec())
    );

    // Shift+Enter newline support
    assert_eq!(
        encode_key(
            KeyInput::Enter,
            KeyModifiers {
                shift: true,
                ..Default::default()
            },
            normal,
            true
        ),
        Some(b"\x1b\r".to_vec())
    );
    assert_eq!(
        encode_key(
            KeyInput::Enter,
            KeyModifiers {
                shift: true,
                ..Default::default()
            },
            normal | TermMode::DISAMBIGUATE_ESC_CODES,
            true
        ),
        Some(b"\x1b[13;2u".to_vec())
    );

    // Bracketed paste wraps and strips nested end marker
    let paste = encode_paste("ls\n\x1b[201~evil", normal | TermMode::BRACKETED_PASTE);
    assert_eq!(paste, b"\x1b[200~ls\revil\x1b[201~");

    // SGR 1006 mouse & Shift bypass
    let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
    assert_eq!(
        encode_mouse(
            MouseAction::Press,
            MouseButton::Left,
            4,
            9,
            KeyModifiers::default(),
            sgr
        ),
        Some(b"\x1b[<0;5;10M".to_vec())
    );
    assert_eq!(
        encode_mouse(
            MouseAction::Press,
            MouseButton::Left,
            4,
            9,
            KeyModifiers {
                shift: true,
                ..Default::default()
            },
            sgr
        ),
        None
    );

    // Alternate scroll wheel -> Up arrow
    let alt_scroll = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL | TermMode::APP_CURSOR;
    assert_eq!(
        encode_mouse(
            MouseAction::Press,
            MouseButton::WheelUp,
            0,
            0,
            KeyModifiers::default(),
            alt_scroll
        ),
        Some(b"\x1bOA".to_vec())
    );
}

#[test]
fn pty_integration_runs_command_and_captures_output_and_exit() {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let signal_clone = Arc::clone(&signal);
    let wakeup = Arc::new(move || {
        let (lock, cvar) = &*signal_clone;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    });

    let cfg = TerminalSpawnConfig {
        cwd: std::env::temp_dir(),
        shell: None,
        command: Some(vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "printf 'hello world\\n'".to_string(),
        ]),
        cols: 80,
        rows: 24,
        scrollback_lines: 100,
        runtime: None,
    };

    let engine = TerminalEngine::spawn(cfg, wakeup).expect("spawn pty");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !engine.is_exited() && Instant::now() < deadline {
        let (lock, cvar) = &*signal;
        let guard = lock.lock().unwrap();
        let _ = cvar.wait_timeout(guard, Duration::from_millis(50));
    }

    assert!(engine.is_exited(), "child process should have exited");
    let snap = engine.snapshot(None);
    let first_line: String = snap.rows_data[0].cells.iter().map(|c| c.c).collect();
    assert!(
        first_line.contains("hello world"),
        "expected 'hello world' in row 0, got: {:?}",
        first_line.trim()
    );

    let events = engine.drain_events();
    assert!(events
        .iter()
        .any(|e| matches!(e, TerminalNotification::Exited(Some(0)))));
}

#[test]
fn settings_backwards_compat_and_live_runtime_options() {
    // Deserialize a minimal legacy v1 AppSettings JSON (only original fields)
    let legacy_json = r#"{
        "font_family": "SF Mono",
        "font_size": 14.0,
        "window_opacity": 0.4,
        "pane_opacity": 0.75,
        "copy_on_select": true
    }"#;
    let mut parsed: AppSettings = serde_json::from_str(legacy_json).expect("legacy deserialize");
    parsed.clamp();
    assert_eq!(parsed.font_family, "SF Mono");
    assert_eq!(parsed.theme_id, "tokyo-night-glass");
    assert_eq!(parsed.accent_preset, AccentPreset::ThemeDefault);
    assert_eq!(parsed.cursor_shape, CursorStyleSetting::Block);
    assert_eq!(parsed.bell_behavior, BellBehavior::BadgeOnly);
    assert_eq!(parsed.close_on_exit, CloseOnExit::KeepOpen);
    assert!(parsed.bold_is_bright);
    assert!(parsed.trim_trailing_whitespace);
    assert!(parsed.copy_on_select);

    // Live TerminalEngine::apply_options updates cursor shape, blink, and word delimiters
    let engine = TerminalEngine::new_headless(40, 10, 500);
    engine.advance_bytes(b"foo/bar/baz   \r\n");

    let updated = AppSettings {
        cursor_shape: CursorStyleSetting::Beam,
        cursor_blink: true,
        // Add '/' as a delimiter so double-click stops on '/'
        semantic_escape_chars: " /\t".to_string(),
        ..AppSettings::default()
    };
    engine.apply_options(TerminalRuntimeOptions::from_settings(&updated));

    let snap = engine.snapshot(None);
    assert_eq!(snap.cursor.shape, alacritty_terminal::vte::ansi::CursorShape::Beam);
    assert!(snap.cursor.blinking);

    engine.start_selection(
        SelectionType::Semantic,
        Point::new(Line(0), Column(5)),
        Side::Left,
    );
    assert_eq!(engine.selection_text().as_deref(), Some("bar"));

    // Trimming trailing whitespace on selection
    engine.start_selection(
        SelectionType::Simple,
        Point::new(Line(0), Column(0)),
        Side::Left,
    );
    engine.update_selection(Point::new(Line(0), Column(13)), Side::Right);
    assert_eq!(
        engine.selection_text_formatted(true).as_deref(),
        Some("foo/bar/baz")
    );
}

#[test]
fn agent_jsonl_parsing_and_unified_diff_parser() {
    // 1. Parse stream-json assistant tool_use + thinking + text via Emu fallback parser
    let line = r#"{"type":"assistant","session_id":"conv-42","message":{"content":[{"type":"thinking","thinking":"Checking tests"},{"type":"tool_use","id":"t1","name":"run_command","input":{"command":"cargo test"}},{"type":"text","text":"All tests passed."}]}}"#;
    let events = parse_agent_jsonl_line(AgentBackend::Emu, line);
    assert!(events.iter().any(|e| matches!(
        e,
        AgentStreamEvent::SessionStarted { session_id, .. } if session_id == "conv-42"
    )));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentStreamEvent::ThinkingDelta(t) if t == "Checking tests")));
    assert!(events.iter().any(|e| matches!(
        e,
        AgentStreamEvent::ToolStart { name, summary, .. } if name == "run_command" && summary == "cargo test"
    )));
    assert!(events
        .iter()
        .any(|e| matches!(e, AgentStreamEvent::TextDelta(t) if t == "All tests passed.")));

    // 2. Parse Emu (omp / pi) tool_execution_start + tool_execution_end
    let emu_start = r#"{"type":"tool_execution_start","toolCallId":"i1","toolName":"bash","args":{"command":"git status"}}"#;
    let emu_done = r#"{"type":"tool_execution_end","toolCallId":"i1","toolName":"bash","isError":false,"result":{"content":[{"type":"text","text":"clean"}]}}"#;
    let start_evs = parse_agent_jsonl_line(AgentBackend::Emu, emu_start);
    let done_evs = parse_agent_jsonl_line(AgentBackend::Emu, emu_done);
    assert!(matches!(
        start_evs.first(),
        Some(AgentStreamEvent::ToolStart { name, .. }) if name == "bash"
    ));
    assert!(matches!(
        done_evs.first(),
        Some(AgentStreamEvent::ToolFinished { failed: false, output, .. }) if output == "clean"
    ));

    // 3. Parse unified git diff with line numbers and +/- stats
    let raw_diff = "\
diff --git a/src/main.rs b/src/main.rs
index 1234..5678 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -10,3 +10,4 @@ fn main() {
     let x = 1;
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"extra\");
 }
";
    let files = parse_unified_diff(raw_diff, &HashMap::new());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "src/main.rs");
    assert_eq!(files[0].additions, 2);
    assert_eq!(files[0].deletions, 1);
    assert_eq!(files[0].lines[0].kind, DiffLineKind::HunkHeader);
    assert_eq!(files[0].lines[2].old_line, Some(11));
    assert_eq!(files[0].lines[3].new_line, Some(11));
}

#[test]
fn agent_shell_command_interception_parsing() {
    use term_core::{
        AgentBackend, DetectedAgentCommand, parse_agent_shell_command, parse_raw_agent_command,
    };

    // Direct commands & common shell prompts (Emu / omp / pi only)
    assert_eq!(
        parse_agent_shell_command("justin@MacBook term-emu % omp"),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: None,
        })
    );
    assert_eq!(
        parse_agent_shell_command("justin@MacBook term-emu % emu"),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: None,
        })
    );
    assert_eq!(
        parse_agent_shell_command("~/term-emu $ pi"),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: None,
        })
    );

    // omp --mode json streaming event parsing
    let omp_think = r#"{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"Considering response structure"}}"#;
    let omp_tool = r#"{"type":"tool_execution_start","toolCallId":"t1","toolName":"read","args":{"path":"skill://ste80-humanizer"}}"#;
    let omp_end = r#"{"type":"turn_end","message":{"model":"gpt-6.1-sol","usage":{"input":1200,"output":340,"cost":{"total":0.08}}}}"#;
    let think_evs = parse_agent_jsonl_line(AgentBackend::Emu, omp_think);
    assert!(think_evs.iter().any(|e| matches!(e, AgentStreamEvent::ThinkingDelta(s) if s == "Considering response structure")));
    let tool_evs = parse_agent_jsonl_line(AgentBackend::Emu, omp_tool);
    assert!(tool_evs.iter().any(|e| matches!(e, AgentStreamEvent::ToolStart { name, summary, .. } if name == "read" && summary == "skill://ste80-humanizer")));
    let end_evs = parse_agent_jsonl_line(AgentBackend::Emu, omp_end);
    assert!(end_evs.iter().any(|e| matches!(e, AgentStreamEvent::Usage { cost_usd: Some(c), .. } if (*c - 0.08).abs() < 1e-6)));
    assert_eq!(
        parse_agent_shell_command("❯ emu \"fix the failing tests\""),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: Some("fix the failing tests".to_string()),
        })
    );
    assert_eq!(
        parse_agent_shell_command("➜  term-emu git:(main) ✗ omp summarize repo"),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: Some("summarize repo".to_string()),
        })
    );
    assert_eq!(
        parse_raw_agent_command("pi 'check $HOME usage'"),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: Some("check $HOME usage".to_string()),
        })
    );

    // Non-Emu CLIs are left untouched for the normal shell
    assert_eq!(parse_agent_shell_command("justin@MacBook term-emu % claude"), None);
    assert_eq!(parse_agent_shell_command("~/term-emu $ codex"), None);
    assert_eq!(parse_agent_shell_command("gemini"), None);
    assert_eq!(parse_agent_shell_command("agy summarize repo"), None);

    // Negative cases: flags, subcommands, pipelines, redirections, escape hatch
    assert_eq!(parse_agent_shell_command("user@mac % omp --version"), None);
    assert_eq!(parse_agent_shell_command("user@mac % omp -h"), None);
    assert_eq!(parse_agent_shell_command("user@mac % omp doctor"), None);
    assert_eq!(parse_agent_shell_command("user@mac % omp mcp list"), None);
    assert_eq!(parse_agent_shell_command("user@mac % \\omp"), None);
    assert_eq!(parse_agent_shell_command("user@mac % which omp"), None);
    assert_eq!(parse_agent_shell_command("user@mac % echo hi | omp"), None);
    assert_eq!(parse_agent_shell_command("user@mac % echo hi > omp"), None);
    assert_eq!(parse_agent_shell_command("user@mac % omp && ls"), None);

    // cursor_line_text reads current row cleanly
    let engine = TerminalEngine::new_headless(40, 6, 100);
    engine.advance_bytes(b"justin@mac % emu   ");
    assert_eq!(engine.cursor_line_text(), "justin@mac % emu");
    assert_eq!(
        parse_agent_shell_command(&engine.cursor_line_text()),
        Some(DetectedAgentCommand {
            backend: AgentBackend::Emu,
            initial_prompt: None,
        })
    );
}

#[test]
fn file_explorer_and_kanban_task_models() {
    use term_core::{
        AgentBackend, FilePreview, KanbanTask, TaskColumn, TaskPriority, list_directory,
        read_file_preview,
    };

    let tmp = std::env::temp_dir().join(format!("term_emu_files_{}", uuid::Uuid::new_v4()));
    let sub = tmp.join("alpha_dir");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(tmp.join(".hidden"), "secret").unwrap();
    std::fs::write(tmp.join("main.rs"), "fn main() {\n    println!(\"hi\");\n}\n").unwrap();
    std::fs::write(tmp.join("bin.dat"), [0u8, 1, 2, 3, 0, 255]).unwrap();

    // Hidden excluded by default, directories sorted first
    let entries = list_directory(&tmp, false).unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries[0].is_dir);
    assert_eq!(entries[0].name, "alpha_dir");

    let all_entries = list_directory(&tmp, true).unwrap();
    assert_eq!(all_entries.len(), 4);

    // Text vs Binary preview detection
    match read_file_preview(&tmp.join("main.rs"), 4096).unwrap() {
        FilePreview::Text {
            language,
            line_count,
            truncated,
            ..
        } => {
            assert_eq!(language, "rust");
            assert_eq!(line_count, 3);
            assert!(!truncated);
        }
        _ => panic!("expected text preview"),
    }
    assert!(matches!(
        read_file_preview(&tmp.join("bin.dat"), 4096).unwrap(),
        FilePreview::Binary { size_bytes: 6 }
    ));

    let _ = std::fs::remove_dir_all(&tmp);

    // Kanban task transitions and prompt formatting
    let mut task = KanbanTask::new("Add worktree pane", "Show branch, dirty count, and launch agent");
    assert_eq!(task.column, TaskColumn::Todo);
    assert_eq!(task.priority, TaskPriority::Medium);
    assert_eq!(
        task.agent_prompt(),
        "Add worktree pane\n\nShow branch, dirty count, and launch agent"
    );
    task.column = task.column.next().unwrap();
    assert_eq!(task.column, TaskColumn::InProgress);
    task.priority = task.priority.next();
    assert_eq!(task.priority, TaskPriority::Low);
    task.priority = task.priority.next();
    assert_eq!(task.priority, TaskPriority::None);
    task.priority = task.priority.next();
    assert_eq!(task.priority, TaskPriority::Urgent);
    task.priority = task.priority.next();
    assert_eq!(task.priority, TaskPriority::High);
    task.linked_backend = Some(AgentBackend::Emu);
    assert_eq!(task.linked_backend, Some(AgentBackend::Emu));
}

#[test]
fn extension_registry_and_tern_surface_protocol() {
    use term_core::{
        BuiltinExtension, ExtensionRegistry, SurfaceInboundMessage, SurfaceNode, SurfaceTone,
        parse_surface_jsonl_line,
    };

    let tmp = std::env::temp_dir().join(format!("term_emu_ext_{}", uuid::Uuid::new_v4()));
    let ext_dir = tmp.join(".term-emu/extensions/hello-surface");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::write(
        ext_dir.join("extension.json"),
        r#"{
            "id": "hello-surface",
            "name": "Hello Surface",
            "description": "Test TSP plugin",
            "command": "echo",
            "args": ["hi"]
        }"#,
    )
    .unwrap();

    let registry = ExtensionRegistry::discover(Some(&tmp));
    assert!(registry.all().len() > BuiltinExtension::ALL.len());
    assert!(registry.get("builtin.designs").is_some());
    assert!(registry.get("builtin.markdown").is_some());
    let ext = registry.get("hello-surface").expect("discover external plugin");
    assert!(!ext.is_builtin());
    assert_eq!(ext.name, "Hello Surface");

    let disabled = vec!["builtin.kanban".to_string()];
    let enabled = registry.enabled_manifests(&disabled);
    assert!(enabled.iter().all(|e| e.id != "builtin.kanban"));

    let render_line = r#"{"type":"render","title":"Pulse","status":"OK","status_tone":"success","body":[{"type":"stat_strip","items":[{"label":"Branch","value":"main","tone":"accent"}]},{"type":"button","label":"Ping","action_id":"ping","primary":true}]}"#;
    let parsed = parse_surface_jsonl_line(render_line).expect("parse TSP frame");
    match parsed {
        SurfaceInboundMessage::Render(frame) => {
            assert_eq!(frame.title, "Pulse");
            assert_eq!(frame.status_tone, SurfaceTone::Success);
            assert_eq!(frame.body.len(), 2);
            assert!(matches!(frame.body[0], SurfaceNode::StatStrip { .. }));
            assert!(matches!(frame.body[1], SurfaceNode::Button { primary: true, .. }));
        }
        other => panic!("expected render frame, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn design_studio_and_markdown_block_models() {
    use term_core::{
        BlockDocument, BlockKind, DesignViewport, add_artboard, create_design, create_note,
        delete_artboard, export_standalone_gallery, list_designs, list_notes, load_note,
        read_artboard_html,
    };

    let tmp = std::env::temp_dir().join(format!("term_emu_studio_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();

    // Design Studio CRUD + HTML gallery export
    let mut doc = create_design(&tmp, "Landing Redesign", DesignViewport::Desktop).unwrap();
    assert_eq!(doc.artboards.len(), 1);
    let second = add_artboard(&tmp, &mut doc, "Pricing").unwrap();
    assert_eq!(doc.artboards.len(), 2);
    let html = read_artboard_html(&tmp, &doc.id, &second.id).unwrap();
    assert!(html.contains("Pricing"));

    let gallery = export_standalone_gallery(&tmp, &doc).unwrap();
    let gallery_html = std::fs::read_to_string(&gallery).unwrap();
    assert!(gallery_html.contains("Landing Redesign"));
    assert!(gallery_html.contains("<iframe"));

    assert_eq!(list_designs(&tmp).len(), 1);
    assert!(delete_artboard(&tmp, &mut doc, &second.id).unwrap());
    assert_eq!(doc.artboards.len(), 1);

    // Block Markdown parse + serialize roundtrip + disk persistence
    let sample_md = "# Architecture\n\nIntro paragraph.\n\n- [ ] Ship extensions\n- [x] Theme M3\n\n> Keep it expressive\n\n```rust\nfn main() {}\n```\n\n---\n";
    let parsed = BlockDocument::parse_markdown("fallback", sample_md);
    assert_eq!(parsed.title, "Architecture");
    assert_eq!(parsed.blocks.len(), 7);
    assert!(matches!(parsed.blocks[0].kind, BlockKind::Heading { level: 1 }));
    assert!(matches!(parsed.blocks[2].kind, BlockKind::Task { checked: false }));
    assert!(matches!(parsed.blocks[3].kind, BlockKind::Task { checked: true }));
    assert!(matches!(parsed.blocks[5].kind, BlockKind::Code { ref lang } if lang == "rust"));
    assert!(matches!(parsed.blocks[6].kind, BlockKind::Divider));

    let roundtrip = parsed.to_markdown();
    let reparsed = BlockDocument::parse_markdown("fallback", &roundtrip);
    assert_eq!(reparsed.blocks.len(), parsed.blocks.len());

    let (note_path, _) = create_note(&tmp, "Sprint Plan").unwrap();
    assert_eq!(list_notes(&tmp).len(), 1);
    let loaded = load_note(&note_path).unwrap();
    assert_eq!(loaded.title, "Sprint Plan");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn kanban_linear_and_jira_sync_parsing_and_merge() {
    use term_core::{
        AgentBackend, IssueSyncProvider, KanbanTask, PaneId, TaskColumn, TaskPriority,
        merge_synced_tasks, parse_jira_issues_response, parse_linear_issues_response,
    };

    let linear_json = r#"{
        "data": {
            "issues": {
                "nodes": [
                    {
                        "id": "lin-uuid-1",
                        "identifier": "ENG-101",
                        "title": "Add GPUI split resize",
                        "description": "Support direct drag resizing",
                        "url": "https://linear.app/acme/issue/ENG-101",
                        "priority": 1,
                        "state": { "name": "In Review", "type": "started" },
                        "assignee": { "name": "Justin" },
                        "labels": { "nodes": [{ "name": "gpui" }] }
                    }
                ]
            }
        }
    }"#;

    let linear_tasks = parse_linear_issues_response(linear_json).expect("parse linear");
    assert_eq!(linear_tasks.len(), 1);
    assert_eq!(linear_tasks[0].column, TaskColumn::Review);
    assert_eq!(linear_tasks[0].priority, TaskPriority::Urgent);
    assert_eq!(
        linear_tasks[0].external.as_ref().unwrap().provider,
        IssueSyncProvider::Linear
    );
    assert!(linear_tasks[0].agent_prompt().contains("[Linear ENG-101]"));

    let jira_json = r#"{
        "issues": [
            {
                "id": "10042",
                "key": "CORE-42",
                "fields": {
                    "summary": "Migrate extension protocol",
                    "description": {
                        "type": "doc",
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "Use JSONL surface nodes." }] }
                        ]
                    },
                    "status": { "name": "In Progress", "statusCategory": { "key": "indeterminate" } },
                    "priority": { "name": "Low" },
                    "assignee": { "displayName": "Alex" },
                    "labels": ["platform"]
                }
            }
        ]
    }"#;

    let jira_tasks =
        parse_jira_issues_response("https://acme.atlassian.net", jira_json).expect("parse jira");
    assert_eq!(jira_tasks.len(), 1);
    assert_eq!(jira_tasks[0].column, TaskColumn::InProgress);
    assert_eq!(jira_tasks[0].priority, TaskPriority::Low);
    assert_eq!(jira_tasks[0].description, "Use JSONL surface nodes.");
    assert_eq!(
        jira_tasks[0].external.as_ref().unwrap().url,
        "https://acme.atlassian.net/browse/CORE-42"
    );

    // Merging preserves local tasks and live agent pane links on synced issues
    let mut local_linked = linear_tasks[0].clone();
    let linked_pane = PaneId::new();
    local_linked.linked_pane_id = Some(linked_pane);
    local_linked.linked_backend = Some(AgentBackend::Emu);
    let local_only = KanbanTask::new("Local scratch task", "");

    let mut updated_linear = linear_tasks[0].clone();
    updated_linear.title = "Add GPUI split resize (v2)".to_string();
    updated_linear.column = TaskColumn::Done;

    let mut incoming = vec![updated_linear];
    incoming.extend(jira_tasks);

    let (merged, stats) = merge_synced_tasks(&[local_linked, local_only], incoming);
    assert_eq!(stats.added, 1);
    assert_eq!(stats.updated, 1);
    assert_eq!(merged.len(), 3);
    let eng = merged
        .iter()
        .find(|t| t.external.as_ref().is_some_and(|e| e.key == "ENG-101"))
        .unwrap();
    assert_eq!(eng.title, "Add GPUI split resize (v2)");
    assert_eq!(eng.column, TaskColumn::Done);
    assert_eq!(eng.linked_pane_id, Some(linked_pane));
    assert_eq!(eng.linked_backend, Some(AgentBackend::Emu));
}

#[test]
fn browser_html_parser_agent_bridge_scm_and_secret_redaction() {
    use term_core::{
        BrowserBlock, GitScmStatus, ScmFileEntry, normalize_browser_url, parse_html_document,
        redact_secrets, resolve_href, suggest_commit_message,
    };

    // 1. Browser URL normalization + HTML DOM parser + numbered interactive refs
    assert_eq!(normalize_browser_url("localhost:3000"), "http://localhost:3000");
    assert_eq!(normalize_browser_url("op.tngl.io/meridian"), "https://op.tngl.io/meridian");
    assert_eq!(resolve_href("https://op.tngl.io/meridian/index.html", "/docs"), "https://op.tngl.io/docs");

    let html = r#"<html><head><title>Meridian</title></head><body>
        <h1>Hello Meridian</h1>
        <p>Fast GPUI browser with <a href="/docs">Documentation</a></p>
        <input name="q" placeholder="Search docs" />
        <button>Launch</button>
    </body></html>"#;
    let parsed = parse_html_document("https://op.tngl.io/meridian", html);
    assert_eq!(parsed.title, "Meridian");
    assert!(parsed.blocks.iter().any(|b| matches!(b, BrowserBlock::Heading { level: 1, text } if text == "Hello Meridian")));
    assert_eq!(parsed.interactive.len(), 3);
    assert_eq!(parsed.interactive[0].role, "link");
    assert_eq!(parsed.interactive[0].href.as_deref(), Some("https://op.tngl.io/docs"));
    assert_eq!(parsed.interactive[1].role, "input[text]");
    assert_eq!(parsed.interactive[2].role, "button");

    // 2. Secret redaction filter
    let raw = "key=sk-ant-1234567890abcdef token=supersecret123 lin_api_abcdef12345678";
    let safe = redact_secrets(raw);
    assert!(!safe.contains("1234567890abcdef"));
    assert!(!safe.contains("supersecret123"));
    assert!(!safe.contains("abcdef12345678"));
    assert!(safe.contains("[REDACTED]"));

    // 3. Conventional commit suggestion
    let scm = GitScmStatus {
        branch: "main".to_string(),
        total_additions: 42,
        total_deletions: 7,
        staged: vec![ScmFileEntry {
            path: "crates/term_core/src/browser.rs".to_string(),
            status_code: "A".to_string(),
            staged: true,
            untracked: false,
        }],
        ..GitScmStatus::default()
    };
    assert_eq!(
        suggest_commit_message(&scm),
        "feat(term_core): update browser.rs"
    );
}

#[test]
fn sprint2_code_search_fuzzy_index_and_syntax_tokenizer() {
    use term_core::{
        SearchOptions, SyntaxKind, fuzzy_score_path, index_project_files, search_project_files,
        tokenize_code_line,
    };

    let tmp = std::env::temp_dir().join(format!("term_emu_search_{}", uuid::Uuid::new_v4()));
    let src = tmp.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("engine.rs"),
        "pub fn launch_workbench() {\n    // comment line\n    println!(\"ready\");\n}\n",
    )
    .unwrap();
    std::fs::write(src.join("notes.md"), "workbench notes\n").unwrap();

    let indexed = index_project_files(&tmp, 100);
    assert_eq!(indexed.len(), 2);

    let high = fuzzy_score_path("src/engine.rs", "eng").unwrap();
    let low = fuzzy_score_path("src/notes.md", "eng");
    assert!(high > 500);
    assert!(low.is_none());

    let matches = search_project_files(
        &tmp,
        "launch_workbench",
        Some("*.rs"),
        SearchOptions::default(),
    );
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].line_number, 1);

    let spans = tokenize_code_line("pub fn run() { println!(\"ok\"); // hi", "rust");
    assert!(spans.iter().any(|s| s.kind == SyntaxKind::Keyword && s.text == "pub"));
    assert!(spans.iter().any(|s| s.kind == SyntaxKind::Function && s.text == "run"));
    assert!(spans.iter().any(|s| s.kind == SyntaxKind::Macro && s.text == "println!"));
    assert!(spans.iter().any(|s| s.kind == SyntaxKind::StringLit && s.text == "\"ok\""));
    assert!(spans.iter().any(|s| s.kind == SyntaxKind::Comment));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn sprint3_history_mcp_skills_automations_and_inbox() {
    use term_core::{
        AgentBackend, AutomationRun, AutomationSchedule, BuiltinExtension, ConfigScope,
        ExtensionRegistry, ExternalIssueRef, InboxSource, IssueSyncProvider, KanbanTask,
        McpTransport, PaneDescriptor, SessionBucket, SessionHistoryEntry, TaskColumn,
        ToolCallStatus, TranscriptItem, auto_title_from_items, classify_session_bucket,
        default_automation_templates, delete_session_history, discover_mcp_servers,
        discover_skills, fetch_github_inbox_prs, history_dir, inbox_items_from_kanban,
        list_session_history, load_automations, parse_gh_pr_list_json, save_automations,
        save_session_history, toggle_pin_session,
    };

    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Session History persistence, pinning, bucketing, auto-title, and deletion
    assert!(history_dir().ends_with("history"));

    let items = vec![
        TranscriptItem::SystemNotice {
            id: uuid::Uuid::new_v4(),
            text: "Connected".to_string(),
            is_error: false,
            is_info: false,
        },
        TranscriptItem::UserPrompt {
            id: uuid::Uuid::new_v4(),
            text: "Implement Sprint 3 multi-agent session history, MCP discovery, automations, and unified work inbox".to_string(),
            timestamp_ms: 1_000,
            attachments: Vec::new(),
        },
        TranscriptItem::ToolCall {
            id: uuid::Uuid::new_v4(),
            call_id: Some("call-1".to_string()),
            name: "run_command".to_string(),
            summary: "cargo test".to_string(),
            input: "{}".to_string(),
            output: Some("ok".to_string()),
            status: ToolCallStatus::Succeeded,
            collapsed: true,
            started_ms: 1_100,
            duration_ms: Some(400),
        },
    ];
    let title = auto_title_from_items(&items);
    assert!(title.chars().count() <= 52);
    assert!(title.ends_with('…'));
    assert_eq!(auto_title_from_items(&[]), "Untitled Session");

    let hist_dir = tmp.path().join("history");
    let now_ms = 1_750_000_000_000u64;
    let day_ms = 86_400_000u64;

    let older = SessionHistoryEntry {
        model: None,
        id: "sess-older".to_string(),
        title: "Older refactor".to_string(),
        backend: AgentBackend::Emu,
        cwd: tmp.path().to_path_buf(),
        turn_count: 2,
        total_cost_usd: Some(0.05),
        pinned: false,
        archived: false,
        updated_ms: now_ms - 3 * day_ms,
        preview: "Completed refactor".to_string(),
        items: Vec::new(),
        plan_steps: Vec::new(),
    };
    let yesterday = SessionHistoryEntry {
        model: None,
        id: "sess-yesterday".to_string(),
        title: "Yesterday debug".to_string(),
        backend: AgentBackend::Emu,
        cwd: tmp.path().to_path_buf(),
        turn_count: 1,
        total_cost_usd: None,
        pinned: false,
        archived: false,
        updated_ms: now_ms - day_ms - 1_000,
        preview: "Fixed bug".to_string(),
        items: Vec::new(),
        plan_steps: Vec::new(),
    };
    let today = SessionHistoryEntry {
        model: None,
        id: "sess-today".to_string(),
        title: title.clone(),
        backend: AgentBackend::Emu,
        cwd: tmp.path().to_path_buf(),
        turn_count: 3,
        total_cost_usd: Some(0.12),
        pinned: false,
        archived: false,
        updated_ms: now_ms - 60_000,
        preview: "All tests pass".to_string(),
        items: items.clone(),
        plan_steps: Vec::new(),
    };

    save_session_history(&hist_dir, &older).expect("save older");
    save_session_history(&hist_dir, &yesterday).expect("save yesterday");
    save_session_history(&hist_dir, &today).expect("save today");

    assert_eq!(classify_session_bucket(&today, now_ms), SessionBucket::Today);
    assert_eq!(
        classify_session_bucket(&yesterday, now_ms),
        SessionBucket::Yesterday
    );
    assert_eq!(classify_session_bucket(&older, now_ms), SessionBucket::Older);
    assert_eq!(SessionBucket::Pinned.label(), "Pinned");
    assert_eq!(SessionBucket::Today.label(), "Today");
    assert_eq!(SessionBucket::Yesterday.label(), "Yesterday");
    assert_eq!(SessionBucket::Older.label(), "Older");

    let listed = list_session_history(&hist_dir);
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].id, "sess-today");
    assert_eq!(listed[0].items.len(), 3);
    assert_eq!(listed[1].id, "sess-yesterday");
    assert_eq!(listed[2].id, "sess-older");

    // Pinning moves older session to the top and classifies it as Pinned
    assert!(toggle_pin_session(&hist_dir, "sess-older").expect("pin older"));
    // Upserting a newer snapshot for a pinned session must preserve pinned=true
    let mut refreshed_older = older.clone();
    refreshed_older.pinned = false;
    refreshed_older.turn_count = 9;
    term_core::upsert_session_history(&hist_dir, refreshed_older).expect("upsert pinned older");
    let listed_pinned = list_session_history(&hist_dir);
    assert_eq!(listed_pinned[0].id, "sess-older");
    assert!(listed_pinned[0].pinned);
    assert_eq!(listed_pinned[0].turn_count, 9);
    assert_eq!(
        classify_session_bucket(&listed_pinned[0], now_ms),
        SessionBucket::Pinned
    );

    delete_session_history(&hist_dir, "sess-yesterday").expect("delete yesterday");
    assert_eq!(list_session_history(&hist_dir).len(), 2);

    // 2. Unified MCP Server & SKILL.md discovery
    let proj_dir = tmp.path().join("project");
    std::fs::create_dir_all(&proj_dir).expect("create proj dir");
    std::fs::write(
        proj_dir.join(".mcp.json"),
        r#"{
            "mcpServers": {
                "local-fs": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
                },
                "remote-linear": {
                    "url": "https://mcp.linear.app/sse",
                    "enabled": false
                }
            }
        }"#,
    )
    .expect("write .mcp.json");

    let mcp_servers = discover_mcp_servers(Some(&proj_dir));
    let project_mcps: Vec<_> = mcp_servers
        .iter()
        .filter(|s| s.scope == ConfigScope::Project)
        .collect();
    assert_eq!(project_mcps.len(), 2);
    assert_eq!(ConfigScope::Project.label(), "Project");
    assert_eq!(ConfigScope::User.label(), "User");

    let fs_srv = project_mcps
        .iter()
        .find(|s| s.name == "local-fs")
        .expect("local-fs server");
    assert!(fs_srv.enabled);
    assert_eq!(
        fs_srv.transport,
        McpTransport::Stdio {
            command: "npx".to_string(),
            args: vec![
                "-y".to_string(),
                "@modelcontextprotocol/server-filesystem".to_string(),
                ".".to_string(),
            ],
        }
    );

    let linear_srv = project_mcps
        .iter()
        .find(|s| s.name == "remote-linear")
        .expect("remote-linear server");
    assert!(!linear_srv.enabled);
    assert_eq!(
        linear_srv.transport,
        McpTransport::Http {
            url: "https://mcp.linear.app/sse".to_string(),
        }
    );

    let skill_a_dir = proj_dir.join(".agents/skills/rust-perf");
    let skill_b_dir = proj_dir.join(".claude/skills/rust-perf-dup");
    std::fs::create_dir_all(&skill_a_dir).expect("create skill a");
    std::fs::create_dir_all(&skill_b_dir).expect("create skill b");
    let long_body = format!("# Performance Guide\n{}", "x".repeat(1500));
    std::fs::write(
        skill_a_dir.join("SKILL.md"),
        format!(
            "---\nname: sprint3-test-skill\ndescription: \"Profile Rust hot paths\"\n---\n{long_body}"
        ),
    )
    .expect("write skill a");
    // Same name in .claude/skills should be deduplicated by the earlier .agents/skills entry
    std::fs::write(
        skill_b_dir.join("SKILL.md"),
        "---\nname: sprint3-test-skill\ndescription: Duplicate lower priority\n---\nDuplicate body",
    )
    .expect("write skill b");

    let skills = discover_skills(Some(&proj_dir));
    let matching_skills: Vec<_> = skills
        .iter()
        .filter(|s| s.name == "sprint3-test-skill")
        .collect();
    assert_eq!(matching_skills.len(), 1);
    assert_eq!(matching_skills[0].scope, ConfigScope::Project);
    assert_eq!(matching_skills[0].description, "Profile Rust hot paths");
    assert_eq!(matching_skills[0].body_preview.chars().count(), 1200);

    // 3. Automations & Cron Engine
    assert_eq!(AutomationSchedule::Manual.label(), "Manual");
    assert_eq!(AutomationSchedule::Manual.next(), AutomationSchedule::Hourly);
    assert_eq!(AutomationSchedule::Hourly.next(), AutomationSchedule::Daily);
    assert_eq!(AutomationSchedule::Daily.next(), AutomationSchedule::Weekdays);
    assert_eq!(AutomationSchedule::Weekdays.next(), AutomationSchedule::Weekly);
    assert_eq!(AutomationSchedule::Weekly.next(), AutomationSchedule::Manual);

    let templates = default_automation_templates();
    assert_eq!(templates.len(), 5);
    assert!(templates.iter().any(|r| r.name == "Daily PR Triage"));
    assert!(templates.iter().any(|r| r.name == "Flaky Test Investigator"));
    assert!(templates.iter().any(|r| r.name == "Dependency & Security Audit"));
    assert!(templates.iter().any(|r| r.name == "Release Notes Drafter"));
    assert!(templates.iter().any(|r| r.name == "Clippy & Dead-Code Sweep"));

    // Fresh project loads default templates
    let mut rules = load_automations(&proj_dir);
    assert_eq!(rules.len(), 5);
    rules[0].enabled = true;
    rules[0].last_run_ms = Some(now_ms);
    rules[0].runs.push(AutomationRun {
        id: uuid::Uuid::new_v4(),
        started_ms: now_ms,
        status: "succeeded".to_string(),
        summary: "Triaged 4 PRs".to_string(),
    });
    save_automations(&proj_dir, &rules).expect("save automations");
    assert!(proj_dir.join(".term-emu/automations.json").is_file());

    let reloaded_rules = term_core::try_load_automations(&proj_dir).expect("try_load_automations");
    assert_eq!(reloaded_rules.len(), 5);
    assert!(reloaded_rules[0].enabled);
    assert_eq!(reloaded_rules[0].runs.len(), 1);
    assert_eq!(reloaded_rules[0].runs[0].summary, "Triaged 4 PRs");

    // Corrupt automations.json must surface an error rather than silently returning defaults
    let corrupt_dir = tmp.path().join("corrupt_auto");
    std::fs::create_dir_all(corrupt_dir.join(".term-emu")).expect("create corrupt dir");
    std::fs::write(corrupt_dir.join(".term-emu/automations.json"), "{not-valid-json")
        .expect("write corrupt json");
    assert!(term_core::try_load_automations(&corrupt_dir).is_err());

    // 4. Unified Work Inbox
    assert_eq!(InboxSource::GitHubPr.label(), "GitHub PR");
    assert_eq!(InboxSource::GitHubIssue.label(), "GitHub Issue");
    assert_eq!(InboxSource::Linear.label(), "Linear");
    assert_eq!(InboxSource::Jira.label(), "Jira");

    let mut linear_task = KanbanTask::new("Add inbox pane", "Aggregate PRs and issues");
    linear_task.column = TaskColumn::InProgress;
    linear_task.external = Some(ExternalIssueRef {
        provider: IssueSyncProvider::Linear,
        external_id: "lin-99".to_string(),
        key: "ENG-99".to_string(),
        url: "https://linear.app/acme/issue/ENG-99".to_string(),
        remote_status: "In Progress".to_string(),
        assignee: Some("Justin".to_string()),
        labels: vec!["inbox".to_string()],
        ..Default::default()
    });
    let mut jira_task = KanbanTask::new("Fix CI flake", "Stabilize test");
    jira_task.column = TaskColumn::Done;
    jira_task.external = Some(ExternalIssueRef {
        provider: IssueSyncProvider::Jira,
        external_id: "10099".to_string(),
        key: "CORE-99".to_string(),
        url: "https://acme.atlassian.net/browse/CORE-99".to_string(),
        remote_status: "Done".to_string(),
        assignee: Some("Alex".to_string()),
        labels: Vec::new(),
        ..Default::default()
    });
    let local_task = KanbanTask::new("Local note", "Not synced");

    let kanban_inbox = inbox_items_from_kanban(&[linear_task, jira_task, local_task]);
    assert_eq!(kanban_inbox.len(), 2);
    assert_eq!(kanban_inbox[0].source, InboxSource::Linear);
    assert_eq!(kanban_inbox[0].key, "ENG-99");
    assert!(kanban_inbox[0].unread);
    assert_eq!(kanban_inbox[1].source, InboxSource::Jira);
    assert_eq!(kanban_inbox[1].key, "CORE-99");
    assert!(!kanban_inbox[1].unread);

    let gh_raw = r#"[
        {
            "number": 77,
            "title": "Add multi-agent orchestrator",
            "url": "https://github.com/acme/term-emu/pull/77",
            "state": "OPEN",
            "author": { "login": "justin" },
            "body": "Implements Sprint 3 core services",
            "statusCheckRollup": [
                { "conclusion": "SUCCESS", "status": "COMPLETED" },
                { "conclusion": "FAILURE", "status": "COMPLETED" }
            ]
        }
    ]"#;
    let gh_items = parse_gh_pr_list_json(gh_raw).expect("parse gh pr json");
    assert_eq!(gh_items.len(), 1);
    assert_eq!(gh_items[0].source, InboxSource::GitHubPr);
    assert_eq!(gh_items[0].key, "#77");
    assert_eq!(gh_items[0].author.as_deref(), Some("justin"));
    assert_eq!(
        gh_items[0].checks_summary.as_deref(),
        Some("1 failed, 1/2 passed")
    );
    assert!(gh_items[0].unread);

    // Graceful fallback when repo_root is not a GitHub repo
    assert!(fetch_github_inbox_prs(&proj_dir).is_empty());

    // 5. Builtin extensions & PaneDescriptor wiring
    let registry = ExtensionRegistry::discover(Some(&proj_dir));
    let inbox_ext = registry.get("builtin.inbox").expect("inbox extension");
    assert_eq!(inbox_ext.name, "Work Inbox");
    assert_eq!(inbox_ext.shortcut.as_deref(), Some("⌘⇧I"));
    assert_eq!(inbox_ext.icon, "inbox");
    assert_eq!(inbox_ext.builtin(), Some(BuiltinExtension::Inbox));

    let auto_ext = registry
        .get("builtin.automations")
        .expect("automations extension");
    assert_eq!(auto_ext.name, "Automations");
    assert_eq!(auto_ext.shortcut.as_deref(), Some("⌘⇧R"));
    assert_eq!(auto_ext.icon, "zap");
    assert_eq!(auto_ext.builtin(), Some(BuiltinExtension::Automations));

    let mut inbox_pane = PaneDescriptor::inbox(proj_dir.clone());
    assert_eq!(inbox_pane.cwd(), proj_dir.as_path());
    inbox_pane.set_cwd(tmp.path().to_path_buf());
    assert_eq!(inbox_pane.cwd(), tmp.path());

    let mut auto_pane = PaneDescriptor::automations(proj_dir.clone());
    assert_eq!(auto_pane.cwd(), proj_dir.as_path());
    auto_pane.set_cwd(tmp.path().to_path_buf());
    assert_eq!(auto_pane.cwd(), tmp.path());
}

#[test]
fn sprint4_native_visuals_mermaid_diagnostics_ssh_and_links() {
    // 1. Visual chart spec parsing, defaults, truncation, and rejection
    let valid_chart = r#"{
        "title": "   ",
        "subtitle": "p95 latency",
        "kind": "area",
        "unit": "ms",
        "points": [
            { "label": "00:00", "value": 12.5 },
            { "label": "01:00", "value": 18.0 }
        ]
    }"#;
    let parsed_chart = parse_chart_spec(valid_chart).expect("valid chart");
    assert_eq!(parsed_chart.title, "Chart");
    assert_eq!(parsed_chart.subtitle.as_deref(), Some("p95 latency"));
    assert_eq!(parsed_chart.kind, ChartKind::Area);
    assert_eq!(parsed_chart.unit.as_deref(), Some("ms"));
    assert_eq!(parsed_chart.points.len(), 2);

    // Default ChartKind is Bar; cap at 128 points
    let many_points: Vec<ChartSeriesPoint> = (0..150)
        .map(|i| ChartSeriesPoint {
            label: format!("p{i}"),
            value: i as f64,
        })
        .collect();
    let big_spec_json = serde_json::json!({
        "title": "Throughput",
        "points": many_points,
    })
    .to_string();
    let capped = parse_chart_spec(&big_spec_json).expect("capped chart");
    assert_eq!(capped.title, "Throughput");
    assert_eq!(capped.kind, ChartKind::Bar);
    assert_eq!(capped.points.len(), 128);
    assert_eq!(capped.points[127].label, "p127");

    // Empty points or invalid JSON return None
    assert_eq!(parse_chart_spec(r#"{"title":"Empty","points":[]}"#), None);
    assert_eq!(parse_chart_spec("not json"), None);
    assert_eq!(parse_chart_spec(r#"{"points":[{"label":"bad","value":NaN}]}"#), None);

    // 2. Mermaid diagram parser (flowchart, sequenceDiagram, stateDiagram-v2)
    let flowchart_src = r#"
        %% Architecture overview
        flowchart LR
            A[Client] -->|HTTPS| B(API)
            B -- gRPC --> C((Database))
            C -.-> D["Audit Log"]
            D ==>|alert| E{Pager}
            B --> F
            F[Worker Pool]
    "#;
    let flow = parse_mermaid_diagram(flowchart_src).expect("flowchart");
    assert_eq!(flow.diagram_type, "flowchart");
    assert_eq!(flow.direction, "LR");
    let node_ids: Vec<&str> = flow.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(node_ids, vec!["A", "B", "C", "D", "E", "F"]);
    assert_eq!(flow.nodes[0].label, "Client");
    assert_eq!(flow.nodes[1].label, "API");
    assert_eq!(flow.nodes[2].label, "Database");
    assert_eq!(flow.nodes[3].label, "Audit Log");
    assert_eq!(flow.nodes[4].label, "Pager");
    // F was first referenced bare, then upgraded with descriptive label while preserving order
    assert_eq!(flow.nodes[5].label, "Worker Pool");

    assert_eq!(flow.edges.len(), 5);
    assert_eq!(
        flow.edges[0],
        MermaidEdge {
            from: "A".to_string(),
            to: "B".to_string(),
            label: Some("HTTPS".to_string()),
        }
    );
    assert_eq!(
        flow.edges[1],
        MermaidEdge {
            from: "B".to_string(),
            to: "C".to_string(),
            label: Some("gRPC".to_string()),
        }
    );
    assert_eq!(flow.edges[2].label, None);
    assert_eq!(flow.edges[3].label.as_deref(), Some("alert"));

    let seq_src = r#"
        %% Auth flow
        sequenceDiagram
            participant U as Browser Client
            U->>Auth: POST /token
            Auth-->>U: 200 JWT
            U->API: GET /me
    "#;
    let seq = parse_mermaid_diagram(seq_src).expect("sequenceDiagram");
    assert_eq!(seq.diagram_type, "sequenceDiagram");
    assert_eq!(seq.nodes.len(), 3);
    assert_eq!(
        seq.nodes[0],
        MermaidNode {
            id: "U".to_string(),
            label: "Browser Client".to_string(),
        }
    );
    assert_eq!(seq.edges.len(), 3);
    assert_eq!(seq.edges[0].label.as_deref(), Some("POST /token"));
    assert_eq!(seq.edges[1].label.as_deref(), Some("200 JWT"));
    assert_eq!(seq.edges[2].label.as_deref(), Some("GET /me"));

    let state_src = r#"
        stateDiagram-v2
            [*] --> Idle
            Idle --> Running : start
            Running --> [*]
    "#;
    let state = parse_mermaid_diagram(state_src).expect("stateDiagram-v2");
    assert_eq!(state.diagram_type, "stateDiagram-v2");
    assert_eq!(state.edges.len(), 3);
    assert_eq!(state.edges[1].from, "Idle");
    assert_eq!(state.edges[1].to, "Running");
    assert_eq!(state.edges[1].label.as_deref(), Some("start"));

    // Invalid header and empty diagram return None
    assert_eq!(parse_mermaid_diagram("pie title Pets\n  \"Dogs\" : 5"), None);
    assert_eq!(parse_mermaid_diagram("flowchart TD\n  %% only comments\n"), None);

    // 3. Terminal link extraction with Unicode-safe char indexing
    let url_line = "🚀 Docs: (https://example.com/docs/v1), and <http://localhost:8080/health>.";
    let https_col = url_line.chars().position(|c| c == 'h').expect("https col");
    assert_eq!(
        extract_terminal_link_at_col(url_line, https_col + 5),
        Some(TerminalLinkTarget::Url(
            "https://example.com/docs/v1".to_string()
        ))
    );
    let http_col = url_line
        .chars()
        .enumerate()
        .find_map(|(i, c)| (i > https_col + 25 && c == 'h').then_some(i))
        .expect("http col");
    assert_eq!(
        extract_terminal_link_at_col(url_line, http_col + 2),
        Some(TerminalLinkTarget::Url(
            "http://localhost:8080/health".to_string()
        ))
    );

    let file_line = "  --> crates/term_core/src/visuals.rs:42:7: error here (\"Cargo.toml:12\"),";
    let file_col = file_line.chars().position(|c| c == 'c').expect("file col");
    assert_eq!(
        extract_terminal_link_at_col(file_line, file_col + 10),
        Some(TerminalLinkTarget::FileLine {
            path: "crates/term_core/src/visuals.rs".to_string(),
            line: 42,
        })
    );
    let cargo_col = file_line.chars().position(|c| c == 'C').expect("cargo col");
    assert_eq!(
        extract_terminal_link_at_col(file_line, cargo_col + 3),
        Some(TerminalLinkTarget::FileLine {
            path: "Cargo.toml".to_string(),
            line: 12,
        })
    );

    // Negative link cases
    assert_eq!(extract_terminal_link_at_col(file_line, 0), None);
    assert_eq!(extract_terminal_link_at_col(file_line, 999), None);
    assert_eq!(extract_terminal_link_at_col("src/main.rs:0", 2), None);
    assert_eq!(extract_terminal_link_at_col("-o/foo.rs:10", 2), None);
    assert_eq!(extract_terminal_link_at_col("plainword:42", 2), None);
    assert_eq!(extract_terminal_link_at_col("ftp://example.com:21", 5), None);

    // 4. Process diagnostics parsing (BFS descendants, sorting, cycle guard) + live collection
    let ps_stdout = "\
      100     1  102400  4.5  /Applications/term-emu
      200   100   20480  1.2  /bin/zsh
      201   100   51200  8.0  /usr/local/bin/node worker
      300   200  153600 12.5  /usr/bin/cargo test
      400   300   10240  0.5  rustc
      999     1  999999 99.0  unrelated_process
      555   555    1024  0.0  self_loop
      bad line without numbers
    ";
    let diag = parse_ps_output(ps_stdout, 100);
    assert_eq!(diag.self_pid, 100);
    assert!((diag.self_rss_mb - 100.0).abs() < 1e-3);
    assert!((diag.self_cpu_pct - 4.5).abs() < 1e-3);
    assert_eq!(diag.child_processes.len(), 4);
    // Sorted by rss_mb descending: 300 (150MB), 201 (50MB), 200 (20MB), 400 (10MB)
    let child_pids: Vec<u32> = diag.child_processes.iter().map(|p| p.pid).collect();
    assert_eq!(child_pids, vec![300, 201, 200, 400]);
    assert_eq!(diag.child_processes[0].command, "/usr/bin/cargo test");
    assert_eq!(diag.child_processes[1].command, "/usr/local/bin/node worker");
    // total_rss_mb = 100 + 150 + 50 + 20 + 10 = 330 MB
    assert!((diag.total_rss_mb - 330.0).abs() < 1e-3);

    let live_diag = collect_workspace_diagnostics();
    assert_eq!(live_diag.self_pid, std::process::id());

    // 5. SSH remote command builder & injection protection
    assert_eq!(
        build_ssh_remote_command(" dev@box.internal ", "   ").expect("ssh host only"),
        vec!["ssh", "-tt", "--", "dev@box.internal"]
    );
    assert_eq!(
        build_ssh_remote_command("prod-1", "/srv/it's app").expect("ssh with dir"),
        vec![
            "ssh",
            "-tt",
            "--",
            "prod-1",
            "cd -- '/srv/it'\\''s app' && exec ${SHELL:-/bin/sh} -l"
        ]
    );
    assert!(build_ssh_remote_command("", "/tmp").is_err());
    assert!(build_ssh_remote_command("   ", "").is_err());
    assert!(build_ssh_remote_command("-oProxyCommand=id", "").is_err());
    assert!(build_ssh_remote_command("user@-oProxyCommand=id", "").is_err());
    assert!(build_ssh_remote_command("user@`id`", "").is_err());
    assert!(build_ssh_remote_command("user@$(id)", "").is_err());
    assert!(build_ssh_remote_command("user@host whoami", "").is_err());
    assert!(build_ssh_remote_command("user@host\nid", "").is_err());
    assert!(build_ssh_remote_command("prod-1", "/tmp\nwhoami").is_err());

    // 6. TerminalEngine::viewport_line_text (live + scrollback + out-of-bounds) & AppSettings::m3_seed_hex
    let engine = TerminalEngine::new_headless(60, 4, 50);
    engine.advance_bytes(b"line0 https://rust-lang.org\r\n");
    engine.advance_bytes(b"line1 crates/term_core/src/lib.rs:99\r\n");
    engine.advance_bytes(b"line2 alpha\r\n");
    engine.advance_bytes(b"line3 beta\r\n");
    engine.advance_bytes(b"line4 gamma\r\n");
    engine.advance_bytes(b"line5 delta");

    // Live bottom viewport shows lines 2, 3, 4, 5
    assert_eq!(engine.viewport_line_text(0).as_deref(), Some("line2 alpha"));
    assert_eq!(engine.viewport_line_text(3).as_deref(), Some("line5 delta"));
    assert_eq!(engine.viewport_line_text(4), None);

    // Scroll up 2 lines into scrollback -> top visible rows are line0 & line1
    engine.scroll_display(2);
    let top_line = engine.viewport_line_text(0).expect("scrolled row 0");
    let second_line = engine.viewport_line_text(1).expect("scrolled row 1");
    assert_eq!(top_line, "line0 https://rust-lang.org");
    assert_eq!(second_line, "line1 crates/term_core/src/lib.rs:99");
    assert_eq!(
        extract_terminal_link_at_col(&top_line, 8),
        Some(TerminalLinkTarget::Url("https://rust-lang.org".to_string()))
    );
    assert_eq!(
        extract_terminal_link_at_col(&second_line, 10),
        Some(TerminalLinkTarget::FileLine {
            path: "crates/term_core/src/lib.rs".to_string(),
            line: 99,
        })
    );

    // Wide-char column mapping: emoji/CJK occupy 2 grid columns before a URL
    let wide_engine = TerminalEngine::new_headless(60, 2, 10);
    wide_engine.advance_bytes("🚀🔥 https://example.org/wide".as_bytes());
    // Grid columns: 🚀 = 0..1, 🔥 = 2..3, ' ' = 4, 'h' = 5..
    let (wide_line, mapped_col) = wide_engine
        .viewport_line_and_char_col(0, 8)
        .expect("wide row 0");
    assert_eq!(
        extract_terminal_link_at_col(&wide_line, mapped_col),
        Some(TerminalLinkTarget::Url(
            "https://example.org/wide".to_string()
        ))
    );

    // AppSettings::m3_seed_hex default, backwards-compat deserialization, roundtrip, and clamp
    assert_eq!(AppSettings::default().m3_seed_hex, None);
    let legacy: AppSettings = serde_json::from_str(r#"{"m3_theme":"baseline"}"#).expect("legacy");
    assert_eq!(legacy.m3_seed_hex, None);

    let mut seeded: AppSettings =
        serde_json::from_str(r#"{"m3_seed_hex":" #6750A4 "}"#).expect("seeded");
    seeded.clamp();
    assert_eq!(seeded.m3_seed_hex.as_deref(), Some("#6750A4"));

    let mut blank_seed: AppSettings =
        serde_json::from_str(r#"{"m3_seed_hex":"   "}"#).expect("blank seed");
    blank_seed.clamp();
    assert_eq!(blank_seed.m3_seed_hex, None);
}

#[test]
fn phase1_split_auto_rebalance_equal_columns_and_replace() {
    let bounds = Rect::new(0.0, 0.0, 1200.0, 800.0);

    // 1. Splitting 1 -> 2 -> 3 -> 4 horizontal panes yields equal widths (50%, 33.3%, 25% within 1.0px)
    let p1 = PaneId::new();
    let p2 = PaneId::new();
    let p3 = PaneId::new();
    let p4 = PaneId::new();
    let mut tree = SplitNode::leaf(p1);
    assert_eq!(tree.count_axis_slots(SplitAxis::Horizontal), 1);
    assert_eq!(tree.count_axis_slots(SplitAxis::Vertical), 1);

    assert!(tree.split_pane(p1, SplitAxis::Horizontal, p2));
    assert_eq!(tree.count_axis_slots(SplitAxis::Horizontal), 2);
    assert_eq!(tree.count_axis_slots(SplitAxis::Vertical), 1);
    let rects2: HashMap<PaneId, Rect> = tree.compute_rects(bounds, 0.0).into_iter().collect();
    for pid in [p1, p2] {
        assert!(
            (rects2[&pid].width - 600.0).abs() < 1.0,
            "expected ~600px (50%), got {}",
            rects2[&pid].width
        );
    }

    assert!(tree.split_pane(p2, SplitAxis::Horizontal, p3));
    assert_eq!(tree.count_axis_slots(SplitAxis::Horizontal), 3);
    assert_eq!(tree.count_axis_slots(SplitAxis::Vertical), 1);
    let rects3: HashMap<PaneId, Rect> = tree.compute_rects(bounds, 0.0).into_iter().collect();
    for pid in [p1, p2, p3] {
        assert!(
            (rects3[&pid].width - 400.0).abs() < 1.0,
            "expected ~400px (33.3%), got {}",
            rects3[&pid].width
        );
    }

    assert!(tree.split_pane(p3, SplitAxis::Horizontal, p4));
    assert_eq!(tree.count_axis_slots(SplitAxis::Horizontal), 4);
    let rects4: HashMap<PaneId, Rect> = tree.compute_rects(bounds, 0.0).into_iter().collect();
    for pid in [p1, p2, p3, p4] {
        assert!(
            (rects4[&pid].width - 300.0).abs() < 1.0,
            "expected ~300px (25%), got {}",
            rects4[&pid].width
        );
    }

    // 2. Removing panes with rebalance restores equal shares: 4 -> 3 (33.3%) -> 2 (50%)
    assert_eq!(tree.remove_pane_and_rebalance(p4), RemoveResult::Removed);
    let after_3: HashMap<PaneId, Rect> = tree.compute_rects(bounds, 0.0).into_iter().collect();
    for pid in [p1, p2, p3] {
        assert!(
            (after_3[&pid].width - 400.0).abs() < 1.0,
            "expected ~400px after 4->3 close, got {}",
            after_3[&pid].width
        );
    }

    // 3. Skewing both dividers in a 3-column tree and calling reset_ratio on root restores 33.3%
    if let SplitNode::Split {
        id: root_id,
        second,
        ..
    } = &tree
    {
        let root_id = *root_id;
        let child_id = match second.as_ref() {
            SplitNode::Split { id, .. } => *id,
            SplitNode::Leaf { .. } => panic!("expected nested horizontal split"),
        };
        assert!(tree.set_ratio(root_id, 0.70));
        assert!(tree.set_ratio(child_id, 0.25));
        let skewed: HashMap<PaneId, Rect> = tree.compute_rects(bounds, 0.0).into_iter().collect();
        assert!((skewed[&p1].width - 840.0).abs() < 1.0);

        assert!(tree.reset_ratio(root_id));
        let reset_rects: HashMap<PaneId, Rect> =
            tree.compute_rects(bounds, 0.0).into_iter().collect();
        for pid in [p1, p2, p3] {
            assert!(
                (reset_rects[&pid].width - 400.0).abs() < 1.0,
                "expected ~400px after reset_ratio, got {}",
                reset_rects[&pid].width
            );
        }
    } else {
        panic!("expected root split node");
    }

    // Closing 1 of 3 horizontal panes via WorkspaceModel::close_pane rebalances back to 50% / 50%
    let root_dir = PathBuf::from("/tmp/phase1_test");
    let mut ws = WorkspaceModel::new_default(root_dir.clone());
    let wp1 = ws.focused_pane_id().expect("initial pane");
    let wp2 = ws
        .split_active_pane(SplitAxis::Horizontal, None)
        .expect("split 2");
    let wp3 = ws
        .split_active_pane(SplitAxis::Horizontal, None)
        .expect("split 3");

    let ws_rects3: HashMap<PaneId, Rect> = ws
        .active_tab()
        .expect("active tab")
        .root
        .compute_rects(bounds, 0.0)
        .into_iter()
        .collect();
    for pid in [wp1, wp2, wp3] {
        assert!((ws_rects3[&pid].width - 400.0).abs() < 1.0);
    }

    let (removed, _) = ws.close_pane(wp2).expect("close middle pane");
    assert_eq!(removed, vec![wp2]);
    let ws_rects2: HashMap<PaneId, Rect> = ws
        .active_tab()
        .expect("active tab")
        .root
        .compute_rects(bounds, 0.0)
        .into_iter()
        .collect();
    for pid in [wp1, wp3] {
        assert!(
            (ws_rects2[&pid].width - 600.0).abs() < 1.0,
            "expected ~600px (50%) after close_pane, got {}",
            ws_rects2[&pid].width
        );
    }

    // 4. split_root_right_with wraps the existing tree at main_ratio without disturbing left splits
    let wp_bottom = ws
        .split_active_pane(SplitAxis::Vertical, None)
        .expect("vertical split on right column");
    let inspector = ws
        .split_root_right_with(PaneDescriptor::file_explorer(root_dir.clone()), 0.70)
        .expect("split root right");
    assert_eq!(ws.focused_pane_id(), Some(inspector));
    assert!(matches!(
        ws.panes.get(&inspector),
        Some(PaneDescriptor::FileExplorer { .. })
    ));
    let with_inspector: HashMap<PaneId, Rect> = ws
        .active_tab()
        .expect("active tab")
        .root
        .compute_rects(bounds, 0.0)
        .into_iter()
        .collect();
    // Inspector occupies 30% of full height on right edge; left tree occupies 70% (840px)
    assert!((with_inspector[&inspector].width - 360.0).abs() < 1.0);
    assert!((with_inspector[&inspector].height - 800.0).abs() < 1.0);
    assert!((with_inspector[&wp1].width - 420.0).abs() < 1.0);
    assert!((with_inspector[&wp3].width - 420.0).abs() < 1.0);
    assert!((with_inspector[&wp3].height - 400.0).abs() < 1.0);
    assert!((with_inspector[&wp_bottom].height - 400.0).abs() < 1.0);

    // 5. replace_pane_descriptor swaps leaf in place, preserves exact rect, updates focus & panes map
    let old_inspector_rect = with_inspector[&inspector];
    let replacement = ws
        .replace_pane_descriptor(inspector, PaneDescriptor::diff_view(root_dir.clone()))
        .expect("replace focused pane");
    assert_ne!(replacement, inspector);
    assert_eq!(ws.focused_pane_id(), Some(replacement));
    assert!(!ws.panes.contains_key(&inspector));
    assert!(matches!(
        ws.panes.get(&replacement),
        Some(PaneDescriptor::DiffView { .. })
    ));
    let after_replace: HashMap<PaneId, Rect> = ws
        .active_tab()
        .expect("active tab")
        .root
        .compute_rects(bounds, 0.0)
        .into_iter()
        .collect();
    assert_eq!(after_replace[&replacement], old_inspector_rect);
    assert_eq!(after_replace[&wp1], with_inspector[&wp1]);
    assert_eq!(after_replace[&wp_bottom], with_inspector[&wp_bottom]);

    // Replacing an unfocused pane leaves focused_pane_id untouched
    let old_wp1_rect = after_replace[&wp1];
    let replaced_wp1 = ws
        .replace_pane_descriptor(
            wp1,
            PaneDescriptor::agent(root_dir.clone(), AgentBackend::Emu),
        )
        .expect("replace unfocused pane");
    assert_eq!(ws.focused_pane_id(), Some(replacement));
    assert!(!ws.panes.contains_key(&wp1));
    assert!(matches!(
        ws.panes.get(&replaced_wp1),
        Some(PaneDescriptor::Agent {
            backend: AgentBackend::Emu,
            ..
        })
    ));
    let after_unfocused_replace: HashMap<PaneId, Rect> = ws
        .active_tab()
        .expect("active tab")
        .root
        .compute_rects(bounds, 0.0)
        .into_iter()
        .collect();
    assert_eq!(after_unfocused_replace[&replaced_wp1], old_wp1_rect);

    // split_root_right_with on an empty space (no tabs) falls back to create_tab_with_pane
    let active_space = ws.active_space_id;
    let active_tab_id = ws.active_tab().expect("tab").id;
    ws.close_tab(active_space, active_tab_id);
    assert!(ws.active_tab().is_none());
    let fresh = ws
        .split_root_right_with(PaneDescriptor::kanban(root_dir), 0.70)
        .expect("create tab fallback");
    assert_eq!(ws.focused_pane_id(), Some(fresh));
    assert!(matches!(
        ws.panes.get(&fresh),
        Some(PaneDescriptor::Kanban { .. })
    ));
}
