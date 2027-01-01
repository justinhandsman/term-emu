mod actions;
mod agent_canvas;
mod agent_pane;
mod agent_rich_blocks;
mod automations;
mod browser_pane;
mod command_palette;
mod companion_panel;
mod diff_review_pane;
mod file_preview_pane;
mod files_panel;
mod frame_pace;
mod git_panel;
mod macos_menubar;
mod macos_notifications;
mod mcp_marketplace;
mod memory_pane;
mod motion;
mod notifications_view;
mod pane_context_menu;
mod provider_assets;
mod secrets_pane;
mod settings;
mod shell;
mod skills_marketplace;
mod startup;
mod terminal_element;
mod terminal_pane;
mod terminal_sprites;
mod theme;
mod usage_insights_view;

#[global_allocator]
static GLOBAL_ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

// Tag mimalloc arenas with VM_MEMORY_APPLICATION_SPECIFIC_1 (240) before main()
// so macOS vmmap / Activity Monitor / Instruments do not misattribute the Rust heap
// as GPU memory (mimalloc's default tag 100 collides with VM_MEMORY_IOACCELERATOR).
#[cfg(target_os = "macos")]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static TAG_MIMALLOC_MEMORY: extern "C" fn() = {
    extern "C" fn init() {
        // SAFETY: Runs once as a Mach-O static initializer before main() and before
        // Rust allocates any heap memory; mi_option_set is thread-safe during init.
        unsafe {
            libmimalloc_sys::mi_option_set(libmimalloc_sys::mi_option_os_tag, 240);
        }
    }
    init
};

use actions::Quit;
use gpui_kit::{
    App, AppContext, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};
use shell::ShellView;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use term_core::{
    AppSettings, BrowserCommand, BrowserPlacement, CURRENT_VERSION, CreateTabSpec, EventSource,
    ExtendedAppCommand, IncomingHookPayload, NotificationKind, OscUrgency, ShellCommand,
    WorkspaceCommand, classify_notification_kind, default_automations_path,
    default_browser_socket_path, default_daemon_socket_path, default_notify_socket_path,
    default_settings_path, default_workspace_socket_path, load_automations_store, load_settings,
    normalize_agent_label, parse_agent_hook_payload, post_event_to_local_webhook,
    run_browser_mcp_stdio_with_caller, run_memory_mcp_stdio, run_render_prompt_cli,
    run_session_daemon, run_workspace_mcp_stdio, sample_webhook_payload, send_browser_command,
    send_extended_workspace_command, send_hook_notification, send_shell_command,
    send_workspace_command, truncate_chars,
};
use theme::AppThemeState;

fn install_crash_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let bt = std::backtrace::Backtrace::force_capture();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = format!(
            "=== TermEmu v{CURRENT_VERSION} panic (unix={ts}, thread={thread_name}) ===\nlocation: {location}\nmessage: {payload}\nbacktrace:\n{bt}\n\n"
        );
        eprintln!("{entry}");
        if let Some(dir) = dirs::data_dir().map(|b| b.join("term-emu")) {
            let _ = std::fs::create_dir_all(&dir);
            let log_path = dir.join("crash.log");
            if let Ok(meta) = std::fs::metadata(&log_path)
                && meta.len() > 512 * 1024
            {
                let _ = std::fs::rename(&log_path, dir.join("crash.log.prev"));
            }
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
            {
                let _ = std::io::Write::write_all(&mut file, entry.as_bytes());
            }
        }
        default_hook(info);
    }));
}

fn main() {
    install_crash_panic_hook();
    startup::launch_mark("main");
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("-h" | "--help" | "help") => {
            print_cli_help();
            return;
        }
        Some("-V" | "--version") => {
            println!("TermEmu {CURRENT_VERSION}");
            return;
        }
        Some("daemon") => {
            let mut sock = default_daemon_socket_path()
                .unwrap_or_else(|| PathBuf::from("/tmp/termemu-daemon.sock"));
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--socket"
                    && let Some(p) = args.get(i + 1)
                {
                    sock = PathBuf::from(p);
                    i += 1;
                }
                i += 1;
            }
            if let Err(err) = run_session_daemon(sock) {
                eprintln!("TermEmu session daemon exited with error: {err:#}");
                std::process::exit(1);
            }
            return;
        }
        Some("ctl") => {
            run_workspace_ctl_cli(&args[2..]);
            return;
        }
        Some("workspace-mcp") => {
            let sock = default_workspace_socket_path()
                .unwrap_or_else(|| PathBuf::from("/tmp/termemu-workspace.sock"));
            run_workspace_mcp_stdio(sock);
            return;
        }
        _ => {}
    }
    if args.get(1).map(String::as_str) == Some("notify") {
        run_notify_cli(&args[2..]);
        return;
    }
    if args.get(1).map(String::as_str) == Some("trigger") {
        run_trigger_cli(&args[2..]);
        return;
    }
    if args.get(1).map(String::as_str) == Some("--render-prompt") {
        print!("{}", run_render_prompt_cli(&args[2..]));
        return;
    }
    if args.get(1).map(String::as_str) == Some("browser-mcp") {
        let sock = default_browser_socket_path()
            .unwrap_or_else(|| PathBuf::from("/tmp/termemu-browser.sock"));
        let mut caller_pane_id: Option<String> = None;
        let mut caller_tab_id: Option<String> = None;
        let mut i = 2usize;
        while i < args.len() {
            let a = &args[i];
            if a == "--caller-pane-id" {
                if let Some(val) = args.get(i + 1) {
                    caller_pane_id = Some(val.clone());
                    i += 2;
                    continue;
                }
            } else if let Some(val) = a.strip_prefix("--caller-pane-id=") {
                caller_pane_id = Some(val.to_string());
                i += 1;
                continue;
            } else if a == "--caller-tab-id" {
                if let Some(val) = args.get(i + 1) {
                    caller_tab_id = Some(val.clone());
                    i += 2;
                    continue;
                }
            } else if let Some(val) = a.strip_prefix("--caller-tab-id=") {
                caller_tab_id = Some(val.to_string());
                i += 1;
                continue;
            }
            i += 1;
        }
        run_browser_mcp_stdio_with_caller(sock, caller_pane_id, caller_tab_id);
        return;
    }
    if args.get(1).map(String::as_str) == Some("memory-mcp") {
        let mut cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut i = 2;
        while i < args.len() {
            if args[i] == "--cwd"
                && let Some(dir) = args.get(i + 1)
            {
                cwd = PathBuf::from(dir);
                i += 1;
            }
            i += 1;
        }
        run_memory_mcp_stdio(cwd);
        return;
    }
    if args.get(1).map(String::as_str) == Some("browser") {
        run_browser_cli(&args[2..]);
        return;
    }
    let initial_command = match args.get(1).map(String::as_str) {
        Some("skills" | "marketplace") => match handle_skills_cli(&args[2..]) {
            MarketplaceCliOutcome::Exit => return,
            MarketplaceCliOutcome::LaunchGui(cmd) => Some(cmd),
        },
        Some("mcp" | "mcps") => match handle_mcp_cli(&args[2..]) {
            MarketplaceCliOutcome::Exit => return,
            MarketplaceCliOutcome::LaunchGui(cmd) => Some(cmd),
        },
        _ => None,
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("warn,term_core=info,term_app=info")
            }),
        )
        .init();

    // Overlap CoreText family/glyph warmup and login-shell PATH probe with GPUI app boot.
    startup::spawn_background_warmups();

    let app = gpui_kit::application().with_assets(provider_assets::TermEmuAssets);

    app.on_reopen(|cx: &mut App| {
        if cx.windows().is_empty() {
            open_main_window(None, cx);
        }
        cx.activate(true);
    });

    app.run(move |cx: &mut App| {
        startup::launch_mark("app_run");
        gpui_kit::init(cx);
        theme::init_system_font_cache(cx);
        actions::snapshot_base_keybindings(cx);
        let settings = load_initial_settings();
        startup::launch_mark("settings");
        theme::sync_kit_theme(&settings, cx);
        let overrides = settings.keybinding_overrides.clone();
        cx.set_global(AppThemeState::new(settings, cx));
        actions::register_keybindings_with_overrides(&overrides, cx);
        actions::register_menus(cx);
        cx.on_action::<Quit>(|_, cx| cx.quit());
        open_main_window(initial_command, cx);
        startup::launch_mark("window_opened");
        cx.activate(true);
    });
}

fn print_cli_help() {
    println!(
        "TermEmu {CURRENT_VERSION} — GPU-accelerated terminal & AI agent workspace\n\
\n\
Usage:\n\
  term-emu                              Launch TermEmu GUI\n\
  term-emu daemon [--socket PATH]       Run detached per-user session daemon (PTY persistence & hibernation)\n\
  term-emu ctl <subcommand> [options]   Live-control tabs, agent threads, and groups in running TermEmu\n\
  term-emu browser <subcommand>         Control TermEmu built-in browser panes\n\
  term-emu skills [query]               Open Skills Marketplace\n\
  term-emu mcp [query]                  Open MCP Marketplace\n\
  term-emu notify ...                   Send a hook notification to TermEmu\n\
  term-emu trigger ...                  Send an automation webhook trigger\n\
  term-emu workspace-mcp                Run built-in stdio MCP server for live workspace control\n\
  term-emu browser-mcp                  Run built-in stdio MCP server for built-in browser\n\
  term-emu memory-mcp [--cwd DIR]       Run built-in stdio MCP server for shared memory\n\
  term-emu --help | --version           Print help or version without opening a window\n\
\n\
Workspace control (`term-emu ctl`):\n\
  term-emu ctl list\n\
  term-emu ctl new-tab [--kind agent|terminal] [--agent omp|claude|codex|antigravity|pi] [--title NAME] [--group NAME] [--cwd DIR] [--prompt TEXT] [--focus]\n\
  term-emu ctl new-group <NAME> [--cwd DIR] [--agent NAME] [--tab TITLE]... [--focus-first]\n\
  term-emu ctl rename-tab <TAB_ID> <TITLE>\n\
  term-emu ctl set-group <TAB_ID> [GROUP]\n\
  term-emu ctl rename-group <OLD_NAME> <NEW_NAME>\n\
  term-emu ctl focus <TAB_ID>\n\
  term-emu ctl close <TAB_ID>\n\
  term-emu ctl send-prompt <TAB_ID> <PROMPT> [--focus]"
    );
}

fn run_workspace_ctl_cli(args: &[String]) {
    let sub = args.first().map(String::as_str).unwrap_or("--help");
    if matches!(sub, "-h" | "--help" | "help") {
        print_cli_help();
        return;
    }
    let sock = match default_workspace_socket_path() {
        Some(p) => p,
        None => {
            eprintln!("Unable to resolve TermEmu workspace socket path");
            std::process::exit(1);
        }
    };
    let rest = &args[1..];
    let cmd = match sub {
        "list" | "ls" => WorkspaceCommand::List,
        "new-tab" | "create-tab" | "tab" => {
            let mut spec = CreateTabSpec::default();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--kind" => {
                        spec.kind = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--agent" => {
                        spec.agent = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--title" | "-t" => {
                        spec.title = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--group" | "-g" => {
                        spec.group = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--cwd" | "-C" => {
                        spec.cwd = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--prompt" | "-p" => {
                        spec.prompt = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--color" => {
                        spec.color_tag = rest.get(i + 1).and_then(|v| v.parse::<u8>().ok());
                        i += 1;
                    }
                    "--focus" => spec.focus = Some(true),
                    _ => {}
                }
                i += 1;
            }
            WorkspaceCommand::CreateTab(spec)
        }
        "new-group" | "create-group" | "group" => {
            let Some(name) = rest.first().cloned() else {
                eprintln!("Usage: term-emu ctl new-group <NAME> [--cwd DIR] [--agent NAME] [--tab TITLE]...");
                std::process::exit(2);
            };
            let mut cwd = None;
            let mut agent = None;
            let mut focus_first = None;
            let mut tabs = Vec::new();
            let mut tab_ids = Vec::new();
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--cwd" | "-C" => {
                        cwd = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--agent" => {
                        agent = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--tab" | "--title" => {
                        if let Some(t) = rest.get(i + 1) {
                            tabs.push(CreateTabSpec {
                                title: Some(t.clone()),
                                ..Default::default()
                            });
                            i += 1;
                        }
                    }
                    "--tab-id" => {
                        if let Some(tid) = rest.get(i + 1) {
                            tab_ids.push(tid.clone());
                            i += 1;
                        }
                    }
                    "--focus-first" => focus_first = Some(true),
                    _ => {}
                }
                i += 1;
            }
            WorkspaceCommand::CreateGroup {
                name,
                tabs,
                tab_ids,
                cwd,
                agent,
                focus_first,
            }
        }
        "rename-tab" => {
            if rest.len() < 2 {
                eprintln!("Usage: term-emu ctl rename-tab <TAB_ID> <TITLE>");
                std::process::exit(2);
            }
            WorkspaceCommand::RenameTab {
                tab_id: rest[0].clone(),
                title: rest[1..].join(" "),
            }
        }
        "set-group" => {
            let Some(tab_id) = rest.first().cloned() else {
                eprintln!("Usage: term-emu ctl set-group <TAB_ID> [GROUP]");
                std::process::exit(2);
            };
            let group = rest.get(1).cloned().filter(|s| !s.trim().is_empty());
            WorkspaceCommand::SetTabGroup { tab_id, group }
        }
        "rename-group" => {
            if rest.len() < 2 {
                eprintln!("Usage: term-emu ctl rename-group <OLD_NAME> <NEW_NAME>");
                std::process::exit(2);
            }
            WorkspaceCommand::RenameGroup {
                old_name: rest[0].clone(),
                new_name: rest[1].clone(),
            }
        }
        "focus" | "focus-tab" => {
            let Some(tab_id) = rest.first().cloned() else {
                eprintln!("Usage: term-emu ctl focus <TAB_ID>");
                std::process::exit(2);
            };
            WorkspaceCommand::FocusTab { tab_id }
        }
        "close" | "close-tab" => {
            let Some(tab_id) = rest.first().cloned() else {
                eprintln!("Usage: term-emu ctl close <TAB_ID>");
                std::process::exit(2);
            };
            WorkspaceCommand::CloseTab { tab_id }
        }
        "send-prompt" | "prompt" => {
            if rest.len() < 2 {
                eprintln!("Usage: term-emu ctl send-prompt <TAB_ID> <PROMPT> [--focus]");
                std::process::exit(2);
            }
            let focus = rest.iter().any(|a| a == "--focus");
            let prompt_parts: Vec<&str> = rest[1..]
                .iter()
                .filter(|a| a.as_str() != "--focus")
                .map(String::as_str)
                .collect();
            WorkspaceCommand::SendPrompt {
                tab_id: rest[0].clone(),
                prompt: prompt_parts.join(" "),
                focus: if focus { Some(true) } else { None },
            }
        }
        "split-pane" | "split" => {
            let mut tab_id = None;
            let mut axis = None;
            let mut kind = None;
            let mut agent = None;
            let mut cwd = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--tab-id" => {
                        tab_id = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--axis" => {
                        axis = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--kind" => {
                        kind = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--agent" => {
                        agent = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    "--cwd" => {
                        cwd = rest.get(i + 1).cloned();
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            WorkspaceCommand::SplitPane {
                tab_id,
                axis,
                kind,
                agent,
                cwd,
            }
        }
        "open-pane" | "editor" | "terminal" | "diff" | "vault-status" => {
            let ext = match sub {
                "open-pane" => ExtendedAppCommand::OpenPane {
                    kind: rest.first().cloned().unwrap_or_else(|| "terminal".into()),
                    tab_id: None,
                    path: rest.get(1).cloned(),
                    url: rest.get(1).cloned(),
                    cwd: None,
                    split: rest.iter().any(|a| a == "--split"),
                },
                "editor" => match rest.first().map(String::as_str) {
                    Some("open") => ExtendedAppCommand::EditorOpen {
                        path: rest.get(1).cloned().unwrap_or_default(),
                        line: rest.get(2).and_then(|s| s.parse().ok()),
                        col: None,
                        split: false,
                    },
                    Some("save") => ExtendedAppCommand::EditorSave {
                        path: rest.get(1).cloned().unwrap_or_default(),
                    },
                    Some("buffer") => ExtendedAppCommand::EditorGetBuffer {
                        path: rest.get(1).cloned().unwrap_or_default(),
                    },
                    _ => ExtendedAppCommand::EditorList,
                },
                "terminal" => match rest.first().map(String::as_str) {
                    Some("read") => ExtendedAppCommand::TerminalRead {
                        pane_id: rest.get(1).cloned(),
                        lines: Some(100),
                        include_scrollback: false,
                    },
                    Some("run") => ExtendedAppCommand::TerminalRun {
                        command: rest[1..].join(" "),
                        pane_id: None,
                        new_tab: false,
                        cwd: None,
                    },
                    _ => ExtendedAppCommand::TerminalList,
                },
                "diff" => ExtendedAppCommand::DiffOpen {
                    mode: rest.first().cloned(),
                    path: rest.get(1).cloned(),
                    agent_pane_id: None,
                },
                _ => ExtendedAppCommand::VaultStatus,
            };
            match send_extended_workspace_command(&sock, &ext) {
                Ok(resp) => {
                    if let Ok(json) = serde_json::to_string_pretty(&resp) {
                        println!("{json}");
                    }
                    if !resp.ok {
                        std::process::exit(1);
                    }
                }
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
            return;
        }
        other => {
            eprintln!("Unknown `term-emu ctl` subcommand: {other}");
            print_cli_help();
            std::process::exit(2);
        }
    };

    match send_workspace_command(&sock, &cmd) {
        Ok(resp) => {
            if let Ok(json) = serde_json::to_string_pretty(&resp) {
                println!("{json}");
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    }
}

fn parse_browser_cli_command(args: &[String]) -> BrowserCommand {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    let mut pane_id: Option<String> = None;
    let mut pip_flag = false;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 1usize;
    while i < args.len() {
        let a = &args[i];
        if a == "--pip" {
            pip_flag = true;
            i += 1;
        } else if a == "--pane-id" {
            if let Some(val) = args.get(i + 1) {
                pane_id = Some(val.clone());
                i += 2;
            } else {
                i += 1;
            }
        } else if let Some(val) = a.strip_prefix("--pane-id=") {
            pane_id = Some(val.to_string());
            i += 1;
        } else {
            positional.push(a.clone());
            i += 1;
        }
    }
    match sub {
        "open" => BrowserCommand::Open {
            url: positional.first().cloned().unwrap_or_default(),
            mode: if pip_flag {
                BrowserPlacement::Pip
            } else {
                BrowserPlacement::Pane
            },
            pane_id,
        },
        "pip" => BrowserCommand::Open {
            url: positional.first().cloned().unwrap_or_default(),
            mode: BrowserPlacement::Pip,
            pane_id,
        },
        "navigate" | "goto" => BrowserCommand::Navigate {
            url: positional.first().cloned().unwrap_or_default(),
            pane_id,
        },
        "snapshot" => BrowserCommand::Snapshot {
            pane_id,
            max_chars: None,
        },
        "eval" => BrowserCommand::Eval {
            script: positional.join(" "),
            pane_id,
        },
        "click" => BrowserCommand::Click {
            selector: positional.first().cloned(),
            text: None,
            pane_id,
        },
        "type" => BrowserCommand::Type {
            selector: positional.first().cloned().unwrap_or_default(),
            text: positional.get(1).cloned().unwrap_or_default(),
            clear: Some(true),
            submit: Some(false),
            pane_id,
        },
        "press" => BrowserCommand::Press {
            key: positional.first().cloned().unwrap_or_else(|| "Enter".into()),
            modifiers: Vec::new(),
            selector: positional.get(1).cloned(),
            pane_id,
        },
        "select" => BrowserCommand::SelectOption {
            selector: positional.first().cloned().unwrap_or_default(),
            value: positional.get(1).cloned(),
            label: None,
            index: None,
            pane_id,
        },
        "wait" => BrowserCommand::WaitForSelector {
            selector: positional.first().cloned().unwrap_or_default(),
            state: positional.get(1).cloned(),
            timeout_ms: positional.get(2).and_then(|s| s.parse().ok()),
            pane_id,
        },
        "screenshot" => BrowserCommand::Screenshot {
            pane_id,
            full_page: Some(false),
        },
        "console" => BrowserCommand::Console {
            pane_id,
            clear: Some(false),
            level: positional.first().cloned(),
        },
        "scroll" => BrowserCommand::Scroll {
            dx: Some(0.0),
            dy: positional.first().and_then(|s| s.parse().ok()).or(Some(400.0)),
            selector: positional.get(1).cloned(),
            pane_id,
        },
        "back" => BrowserCommand::Back { pane_id },
        "forward" => BrowserCommand::Forward { pane_id },
        "reload" => BrowserCommand::Reload { pane_id },
        "mode" => BrowserCommand::SetMode {
            mode: positional.first().cloned().unwrap_or_else(|| "pane".into()),
            pane_id,
        },
        "close" => BrowserCommand::Close { pane_id },
        _ => BrowserCommand::List,
    }
}

fn run_browser_cli(args: &[String]) {
    let sock = match default_browser_socket_path() {
        Some(p) => p,
        None => {
            eprintln!("Unable to resolve TermEmu browser socket path");
            std::process::exit(1);
        }
    };
    let cmd = parse_browser_cli_command(args);
    match send_browser_command(&sock, &cmd) {
        Ok(resp) => {
            if let Ok(json) = serde_json::to_string_pretty(&resp) {
                println!("{json}");
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    }
}

enum MarketplaceCliOutcome {
    Exit,
    LaunchGui(ShellCommand),
}

/// CLI entrypoint (`term-emu skills [QUERY...] [--query Q] [--source OWNER/REPO] [--cwd DIR]`).
/// When a TermEmu window is already running, sends an IPC command over the local Unix socket to
/// focus the app and open the Skills Marketplace immediately. Otherwise launches TermEmu directly
/// into the Skills Marketplace (unless `--no-launch` is passed).
fn handle_skills_cli(args: &[String]) -> MarketplaceCliOutcome {
    let mut query_arg: Option<String> = None;
    let mut source_arg: Option<String> = None;
    let mut cwd_arg: Option<String> = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let mut socket_arg: Option<PathBuf> = std::env::var("TERMEMU_NOTIFY_SOCK")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut no_launch = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-q" | "--query" => {
                if let Some(v) = args.get(i + 1) {
                    query_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-s" | "--source" | "--repo" => {
                if let Some(v) = args.get(i + 1) {
                    source_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--cwd" => {
                if let Some(v) = args.get(i + 1) {
                    cwd_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--socket" => {
                if let Some(v) = args.get(i + 1) {
                    socket_arg = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--no-launch" => {
                no_launch = true;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: term-emu skills [QUERY...] [--query TEXT] [--source OWNER/REPO] [--cwd DIR] [--no-launch]\n\nOpens the skills.sh Marketplace in TermEmu to search and install skills into OMP."
                );
                return MarketplaceCliOutcome::Exit;
            }
            other if !other.starts_with('-') => positional.push(other.to_string()),
            _ => {}
        }
        i += 1;
    }

    let query = query_arg.or_else(|| {
        if positional.is_empty() {
            None
        } else {
            Some(positional.join(" "))
        }
    });
    dispatch_marketplace_cli_command(
        ShellCommand::OpenSkillsMarketplace {
            query,
            source: source_arg,
            cwd: cwd_arg,
        },
        socket_arg,
        no_launch,
    )
}

/// CLI entrypoint (`term-emu mcp [QUERY...] [--query Q] [--category CAT] [--cwd DIR]`).
/// Opens the MCP Marketplace in a running TermEmu window via IPC or launches TermEmu directly.
fn handle_mcp_cli(args: &[String]) -> MarketplaceCliOutcome {
    let mut query_arg: Option<String> = None;
    let mut category_arg: Option<String> = None;
    let mut cwd_arg: Option<String> = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let mut socket_arg: Option<PathBuf> = std::env::var("TERMEMU_NOTIFY_SOCK")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut no_launch = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-q" | "--query" => {
                if let Some(v) = args.get(i + 1) {
                    query_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-c" | "--category" => {
                if let Some(v) = args.get(i + 1) {
                    category_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--cwd" => {
                if let Some(v) = args.get(i + 1) {
                    cwd_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--socket" => {
                if let Some(v) = args.get(i + 1) {
                    socket_arg = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--no-launch" => {
                no_launch = true;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: term-emu mcp [QUERY...] [--query TEXT] [--category featured|registry|installed|remote|local|code|issues|cloud|browser|design|tools] [--cwd DIR] [--no-launch]\n\nOpens the MCP Marketplace in TermEmu to search and install MCP servers into OMP."
                );
                return MarketplaceCliOutcome::Exit;
            }
            other if !other.starts_with('-') => positional.push(other.to_string()),
            _ => {}
        }
        i += 1;
    }

    let query = query_arg.or_else(|| {
        if positional.is_empty() {
            None
        } else {
            Some(positional.join(" "))
        }
    });
    dispatch_marketplace_cli_command(
        ShellCommand::OpenMcpMarketplace {
            query,
            category: category_arg,
            cwd: cwd_arg,
        },
        socket_arg,
        no_launch,
    )
}

fn dispatch_marketplace_cli_command(
    cmd: ShellCommand,
    socket_arg: Option<PathBuf>,
    no_launch: bool,
) -> MarketplaceCliOutcome {
    let target_sock = socket_arg.or_else(default_notify_socket_path);
    if let Some(sock) = target_sock {
        if send_shell_command(&sock, &cmd).is_ok() {
            return MarketplaceCliOutcome::Exit;
        }
        if let Some(fallback) = default_notify_socket_path()
            && fallback != sock
            && send_shell_command(&fallback, &cmd).is_ok()
        {
            return MarketplaceCliOutcome::Exit;
        }
    }

    if no_launch {
        eprintln!("term-emu is not running (omit --no-launch to start it automatically).");
        std::process::exit(1);
    }

    MarketplaceCliOutcome::LaunchGui(cmd)
}

/// Fast-path CLI (`term-emu notify ...`) invoked by coding agent lifecycle hooks
/// (Antigravity, Claude Code, Codex, Gemini CLI) or user scripts. Always exits 0
/// so a closed TermEmu window never blocks or errors an agent turn.
fn run_notify_cli(args: &[String]) {
    let mut title_arg: Option<String> = None;
    let mut body_arg: Option<String> = None;
    let mut kind_arg: Option<NotificationKind> = None;
    let mut agent_arg: Option<String> = None;
    let mut pane_arg: Option<String> = std::env::var("TERMEMU_PANE_ID").ok();
    let mut tab_arg: Option<String> = std::env::var("TERMEMU_TAB_ID").ok();
    let mut cwd_arg: Option<String> = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let mut socket_arg: Option<PathBuf> = std::env::var("TERMEMU_NOTIFY_SOCK")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut reply_empty_json = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-t" | "--title" => {
                if let Some(v) = args.get(i + 1) {
                    title_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-b" | "--body" | "-m" | "--message" => {
                if let Some(v) = args.get(i + 1) {
                    body_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-k" | "--kind" => {
                if let Some(v) = args.get(i + 1) {
                    kind_arg = NotificationKind::parse_loose(v);
                    i += 1;
                }
            }
            "-a" | "--agent" => {
                if let Some(v) = args.get(i + 1) {
                    agent_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--pane" => {
                if let Some(v) = args.get(i + 1) {
                    pane_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--tab" => {
                if let Some(v) = args.get(i + 1) {
                    tab_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--cwd" => {
                if let Some(v) = args.get(i + 1) {
                    cwd_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--socket" => {
                if let Some(v) = args.get(i + 1) {
                    socket_arg = Some(PathBuf::from(v));
                    i += 1;
                }
            }
            "--reply-empty-json" => {
                reply_empty_json = true;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: term-emu notify [--title TEXT] [--body TEXT] [--kind needs-input|completed|error|info] [--agent NAME] [--pane UUID] [--tab UUID] [--reply-empty-json] [JSON_OR_MESSAGE]"
                );
                return;
            }
            other if !other.starts_with('-') => positional.push(other.to_string()),
            _ => {}
        }
        i += 1;
    }

    // Read stdin payload when piped (Antigravity, Claude Code, Gemini CLI hooks pass JSON via stdin).
    let stdin_raw = if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    } else {
        None
    };

    // Codex passes its JSON notification as the final positional argument.
    let raw_input = stdin_raw.or_else(|| {
        if title_arg.is_none() && body_arg.is_none() && !positional.is_empty() {
            Some(positional.join(" "))
        } else {
            None
        }
    });

    let payload: Option<IncomingHookPayload> = if let Some(raw) = raw_input {
        let mut parsed = parse_agent_hook_payload(
            &raw,
            agent_arg.as_deref(),
            pane_arg.clone(),
            tab_arg.clone(),
            cwd_arg.clone(),
        );
        if let Some(p) = &mut parsed {
            if let Some(t) = title_arg {
                p.title = truncate_chars(&t, 120);
            }
            if let Some(b) = body_arg {
                p.body = truncate_chars(&b, 240);
            }
            if let Some(k) = kind_arg {
                p.kind = Some(k);
            }
        }
        parsed
    } else {
        let agent = normalize_agent_label(agent_arg.as_deref());
        let title = title_arg.unwrap_or_else(|| {
            agent
                .as_deref()
                .map(|a| format!("{a} notification"))
                .unwrap_or_else(|| "Agent notification".to_string())
        });
        let body = body_arg.unwrap_or_else(|| positional.join(" "));
        let kind = kind_arg
            .unwrap_or_else(|| classify_notification_kind(&title, &body, None, OscUrgency::Normal));
        Some(IncomingHookPayload {
            pane_id: pane_arg,
            tab_id: tab_arg,
            agent,
            kind: Some(kind),
            title: truncate_chars(&title, 120),
            body: truncate_chars(&body, 240),
            cwd: cwd_arg,
            event: None,
        })
    };

    if let Some(payload) = payload {
        let target_sock = socket_arg.or_else(default_notify_socket_path);
        if let Some(sock) = target_sock {
            if send_hook_notification(&sock, &payload).is_err()
                && let Some(fallback) = default_notify_socket_path()
                && fallback != sock
            {
                let _ = send_hook_notification(&fallback, &payload);
            }
        }
    }

    // Antigravity hooks expect strict valid JSON (`{}`) on stdout so Stop/PreToolUse succeed cleanly.
    if reply_empty_json {
        println!("{{}}");
    }
}

fn load_initial_settings() -> AppSettings {
    if let Some(path) = default_settings_path() {
        match load_settings(&path) {
            Ok(s) => return s,
            Err(err) => tracing::warn!("Could not load settings from {}: {err}", path.display()),
        }
    }
    AppSettings::default()
}

fn open_main_window(initial_command: Option<ShellCommand>, cx: &mut App) {
    let startup_pref = cx
        .global::<AppThemeState>()
        .settings
        .startup_directory
        .trim()
        .to_string();
    let custom_dir = if startup_pref.is_empty() {
        None
    } else {
        let expanded = if let Some(rest) = startup_pref.strip_prefix("~/") {
            dirs::home_dir().map(|h| h.join(rest))
        } else if startup_pref == "~" {
            dirs::home_dir()
        } else {
            Some(PathBuf::from(&startup_pref))
        };
        expanded.filter(|p| p.is_dir())
    };
    let cwd = custom_dir
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .filter(|p| p.is_dir() && p.as_path() != std::path::Path::new("/"))
        })
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    let settings_ref = &cx.global::<AppThemeState>().settings;
    let window_background = startup::effective_window_background(settings_ref);
    let bounds = Bounds::centered(None, size(px(1240.0), px(780.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("TermEmu".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(13.0))),
        }),
        window_background,
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(620.0), px(400.0))),
        app_id: Some("term-emu".to_string()),
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| ShellView::new_with_command(cwd, initial_command, window, cx))
    })
    .detach_and_log_err(cx);
}

/// Fast-path CLI (`term-emu trigger --source github|slack|linear|sentry ...`) that delivers
/// an event payload (from stdin, flags, or built-in sample) to the running TermEmu webhook
/// server, triggering matching live or simulated OMP workflows.
fn run_trigger_cli(args: &[String]) {
    let mut source_arg: Option<EventSource> = None;
    let mut event_arg: Option<String> = None;
    let mut title_arg: Option<String> = None;
    let mut body_arg: Option<String> = None;
    let mut repo_arg: Option<String> = None;
    let mut branch_arg: Option<String> = None;
    let mut port_arg: Option<u16> = None;
    let mut simulate = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-s" | "--source" => {
                if let Some(v) = args.get(i + 1) {
                    source_arg = EventSource::parse_loose(v);
                    i += 1;
                }
            }
            "-e" | "--event" => {
                if let Some(v) = args.get(i + 1) {
                    event_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-t" | "--title" => {
                if let Some(v) = args.get(i + 1) {
                    title_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-b" | "--body" => {
                if let Some(v) = args.get(i + 1) {
                    body_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--repo" | "--project" => {
                if let Some(v) = args.get(i + 1) {
                    repo_arg = Some(v.clone());
                    i += 1;
                }
            }
            "--branch" | "--channel" => {
                if let Some(v) = args.get(i + 1) {
                    branch_arg = Some(v.clone());
                    i += 1;
                }
            }
            "-p" | "--port" => {
                if let Some(v) = args.get(i + 1) {
                    port_arg = v.parse::<u16>().ok();
                    i += 1;
                }
            }
            "--simulate" | "--dry-run" => {
                simulate = true;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: term-emu trigger --source github|slack|linear|sentry [--event TYPE] [--title TEXT] [--body TEXT] [--repo NAME] [--branch NAME] [--port PORT] [--simulate] [JSON_OR_STDIN]"
                );
                return;
            }
            other if !other.starts_with('-') => positional.push(other.to_string()),
            _ => {}
        }
        i += 1;
    }

    let source = source_arg.unwrap_or(EventSource::GitHub);
    let port = port_arg.unwrap_or_else(|| {
        default_automations_path()
            .map(|p| load_automations_store(&p).webhook.port)
            .unwrap_or(18765)
    });

    let stdin_raw = if !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() { None } else { Some(trimmed) }
    } else {
        None
    };

    let payload_json = if let Some(raw) = stdin_raw {
        raw
    } else if !positional.is_empty() && positional[0].trim_start().starts_with('{') {
        positional.join(" ")
    } else if title_arg.is_some() || body_arg.is_some() || repo_arg.is_some() {
        serde_json::json!({
            "event": event_arg.clone().unwrap_or_else(|| source.default_event_types()[0].to_string()),
            "title": title_arg.unwrap_or_else(|| format!("CLI {} trigger", source.label())),
            "body": body_arg.unwrap_or_default(),
            "repo": repo_arg.unwrap_or_default(),
            "branch": branch_arg.unwrap_or_default(),
        })
        .to_string()
    } else {
        sample_webhook_payload(source).1
    };

    match post_event_to_local_webhook(
        port,
        source,
        event_arg.as_deref(),
        &payload_json,
        simulate,
    ) {
        Ok(resp) => println!("{resp}"),
        Err(err) => {
            eprintln!("term-emu trigger error: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod browser_cli_tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn parses_eval_with_separate_and_equals_pane_id() {
        let cmd = parse_browser_cli_command(&s(&[
            "eval",
            "--pane-id",
            "11111111-1111-1111-1111-111111111111",
            "document.body.innerText.slice(-450)",
        ]));
        assert_eq!(
            cmd,
            BrowserCommand::Eval {
                script: "document.body.innerText.slice(-450)".to_string(),
                pane_id: Some("11111111-1111-1111-1111-111111111111".to_string()),
            }
        );

        let cmd_eq = parse_browser_cli_command(&s(&[
            "eval",
            "--pane-id=22222222-2222-2222-2222-222222222222",
            "document.title",
        ]));
        assert_eq!(
            cmd_eq,
            BrowserCommand::Eval {
                script: "document.title".to_string(),
                pane_id: Some("22222222-2222-2222-2222-222222222222".to_string()),
            }
        );
    }

    #[test]
    fn parses_open_with_pip_and_pane_id() {
        let cmd = parse_browser_cli_command(&s(&[
            "open",
            "--pip",
            "--pane-id",
            "abc",
            "https://example.com",
        ]));
        assert_eq!(
            cmd,
            BrowserCommand::Open {
                url: "https://example.com".to_string(),
                mode: BrowserPlacement::Pip,
                pane_id: Some("abc".to_string()),
            }
        );
    }
}
