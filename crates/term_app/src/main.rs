#[cfg(target_os = "macos")]
mod abkit;
mod actions;
mod agent_view;
mod api_client_view;
mod assets;
mod automations_view;
mod browser_view;
mod checkout_view;
mod code_editor_view;
mod components;
mod db_client_view;
mod design_capture;
mod design_view;
mod diff_view;
mod file_explorer_view;
mod inbox_view;
mod kanban_view;
mod macos_webview;
mod markdown_editor_view;
mod scm_view;
mod search_view;
mod surface_view;
mod terminal_element;
mod terminal_session;
mod terminal_view;
mod theme;
#[cfg(target_os = "macos")]
mod update_install;
#[cfg(target_os = "macos")]
mod updater;
mod views;
mod whiteboard_view;
mod workspace_view;
mod worktree_view;

use actions::Quit;
use gpui::{
    App, AppContext, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, actions,
    point, px, size,
};

actions!(
    term_emu,
    [
        /// Toggle the Excalidraw-style Whiteboard surface.
        ToggleWhiteboard,
    ]
);
use std::path::PathBuf;
use std::sync::Arc;
use term_core::{AppSettings, TermEmuAppBridge, WorkspaceModel, default_session_path, load_session};
use theme::AppThemeState;
use workspace_view::WorkspaceView;

pub struct AppBridgeGlobal(pub Arc<TermEmuAppBridge>);
impl gpui::Global for AppBridgeGlobal {}

fn main() {
    let cli_args: Vec<String> = std::env::args().collect();
    if cli_args.get(1).map(String::as_str) == Some("--render-prompt") {
        let out = term_core::run_render_prompt_cli(&cli_args[2..]);
        use std::io::Write;
        let _ = std::io::stdout().write_all(out.as_bytes());
        return;
    }
    if cli_args.get(1).map(String::as_str) == Some("ctl") {
        match term_core::run_app_bridge_ctl_cli(&cli_args[2..]) {
            Ok(out) => {
                use std::io::Write;
                let _ = std::io::stdout().write_all(out.as_bytes());
                if !out.ends_with('\n') {
                    let _ = std::io::stdout().write_all(b"\n");
                }
                return;
            }
            Err(err) => {
                eprintln!("term-emu ctl error: {err}");
                std::process::exit(1);
            }
        }
    }

    // Start the app-wide agent control bridge BEFORE spawning threads or GPUI executors so
    // `TERMEMU_BRIDGE_URL`, `TERMEMU_BRIDGE_TOKEN`, and `TERMEMU_CLI_PATH` are exported safely
    // into the process environment for all spawned terminals and agents.
    let app_bridge = TermEmuAppBridge::start_and_export_process_env()
        .ok()
        .map(Arc::new);

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("warn,term_core=info,term_app=info")
            }),
        )
        .init();

    let app = gpui_platform::application().with_assets(assets::EmbeddedAssets);

    app.on_reopen(|cx: &mut App| {
        if cx.windows().is_empty() {
            let (model, settings) = load_or_seed_session();
            let _ = term_core::write_native_prompt_config(&settings.prompt);
            let _ = term_core::write_native_prompt_env(&settings.prompt);
            theme::sync_bezel_theme(&settings, cx);
            cx.set_global(AppThemeState::new(settings));
            open_workspace_window(model, cx);
        }
        cx.activate(true);
    });

    app.run(move |cx: &mut App| {
        if let Some(bridge) = app_bridge.clone() {
            cx.set_global(AppBridgeGlobal(bridge));
        }
        let (workspace_model, settings) = load_or_seed_session();
        let _ = term_core::write_native_prompt_config(&settings.prompt);
        let _ = term_core::write_native_prompt_env(&settings.prompt);
        init_bezel(&settings, cx);
        cx.set_global(AppThemeState::new(settings));
        actions::register_keybindings(cx);
        cx.bind_keys([KeyBinding::new(
            "cmd-shift-x",
            ToggleWhiteboard,
            Some("Workspace"),
        )]);
        actions::register_menus(cx);
        macos_webview::install_webview_key_monitor();
        cx.intercept_keystrokes(|event, window, cx| {
            if macos_webview::handle_webview_keystroke(window, &event.keystroke) {
                cx.stop_propagation();
            }
        })
        .detach();
        cx.on_action::<Quit>(|_, cx| cx.quit());

        open_workspace_window(workspace_model, cx);
        #[cfg(target_os = "macos")]
        updater::init(cx);
        cx.activate(true);
    });
}

fn init_bezel(settings: &AppSettings, cx: &mut App) {
    let appearance_mode = theme::bezel_appearance_mode(settings.appearance_mode);
    match bezel::ui::init(appearance_mode, cx) {
        Ok(()) => theme::set_bezel_fonts_registered(true),
        Err(err) => {
            theme::set_bezel_fonts_registered(false);
            tracing::warn!(
                ?err,
                "Failed to register bundled Bezel fonts; using system fallback fonts"
            );
        }
    }
    theme::sync_bezel_theme(settings, cx);
    bezel_editor::init(cx);
    bezel_syntax::grammars::install();
    bezel_markdown::AppExt::set_highlighter(
        cx,
        |language, code| bezel_syntax::highlight(code, language),
        bezel_syntax::registry::ready(),
    );
    bezel_markdown::AppExt::set_block_renderer(cx, |fence, window, cx| {
        bezel_blocks::render(fence.language, fence.code, fence.height, window, cx)
    });
}

fn open_workspace_window(model: WorkspaceModel, cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("TermEmu".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(13.0))),
        }),
        window_min_size: Some(size(px(640.0), px(420.0))),
        app_id: Some("term-emu".to_string()),
        ..bezel::theme::Theme::of(cx).window_options()
    };

    if let Err(err) = cx.open_window(options, move |window, cx| {
        bezel::theme::appearance::observe_window(window, cx).detach();
        cx.new(|cx| WorkspaceView::new(model, window, cx))
    }) {
        tracing::error!("Failed to open window: {}", err);
    }
}

fn load_or_seed_session() -> (WorkspaceModel, AppSettings) {
    let (workspace, mut settings) = if let Some(path) = default_session_path() {
        match load_session(&path) {
            Ok(Some(session)) => {
                tracing::info!("Restored workspace session from {}", path.display());
                (session.workspace, session.settings)
            }
            Ok(None) => default_workspace_and_settings(),
            Err(err) => {
                tracing::warn!("Could not load session from {}: {}", path.display(), err);
                default_workspace_and_settings()
            }
        }
    } else {
        default_workspace_and_settings()
    };

    hydrate_runtime_agent_settings(&mut settings);
    (workspace, settings)
}

fn default_workspace_and_settings() -> (WorkspaceModel, AppSettings) {
    // Finder / LaunchServices starts macOS `.app` bundles with cwd `/`; fall back to $HOME.
    let initial_dir = std::env::current_dir()
        .ok()
        .filter(|path| path.is_dir() && path.as_path() != std::path::Path::new("/"))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    (WorkspaceModel::new_default(initial_dir), AppSettings::default())
}

fn hydrate_runtime_agent_settings(settings: &mut AppSettings) {
    let preserve_sync = settings.agent_config.pi.sync_to_pi_json;
    let is_omp = term_core::resolve_agent_binary_with_config(
        term_core::AgentBackend::Emu,
        &settings.agent_config,
    )
    .is_some_and(|p| term_core::is_omp_binary(&p));

    let mut hydrated = if preserve_sync {
        term_core::load_runtime_settings_from_disk_with_config(
            &settings.agent_config.pi,
            &settings.agent_config,
        )
    } else {
        settings.agent_config.pi.clone()
    };
    hydrated.sync_to_pi_json = preserve_sync;

    if !is_omp {
        // Strip omp-only extension paths left over from earlier sessions so stock `pi` never crashes.
        hydrated
            .extensions
            .retain(|ext| !term_core::is_omp_only_extension_path(ext));

        // If an earlier `omp` session persisted a provider/model that isn't authenticated in
        // stock `pi` (e.g. `openai/gpt-6.2-sol`), clear it so stock `pi` automatically uses its
        // authenticated default model instead of failing with "No API key found".
        let stale_provider = if !hydrated.default_provider.trim().is_empty() {
            hydrated.default_provider.trim().to_string()
        } else if let Some((prov, _)) = hydrated.default_model.trim().split_once('/') {
            prov.trim().to_string()
        } else {
            String::new()
        };
        if !stale_provider.is_empty()
            && !term_core::is_pi_provider_authenticated_with_settings(
                &stale_provider,
                &hydrated.providers,
            )
        {
            hydrated.default_model.clear();
            hydrated.default_provider.clear();
            settings.agent_config.default_model.clear();
        }
        // Keep top-level `default_model` aligned with stock `pi` settings so stale `omp` model
        // names from `session.json` are never forwarded via `--model`.
        settings.agent_config.default_model = hydrated.default_model.clone();
    }

    if !hydrated.default_model.is_empty() {
        settings.agent_config.default_model = hydrated.default_model.clone();
    }
    settings.agent_config.default_effort = match hydrated.default_thinking_level {
        term_core::PiThinkingLevel::Off
        | term_core::PiThinkingLevel::Minimal
        | term_core::PiThinkingLevel::Low => term_core::AgentEffort::Low,
        term_core::PiThinkingLevel::Medium => term_core::AgentEffort::Medium,
        term_core::PiThinkingLevel::High => term_core::AgentEffort::High,
        term_core::PiThinkingLevel::XHigh | term_core::PiThinkingLevel::Max => {
            term_core::AgentEffort::XHigh
        }
    };
    hydrated.sanitize();
    settings.agent_config.pi = hydrated;
    if preserve_sync {
        settings
            .agent_surface
            .apply_from_pi_appearance(&settings.agent_config.pi.appearance);
    }
    if settings.agent_config.pi.hide_thinking_block {
        settings.agent_surface.thinking_style = term_core::AgentThinkingStyle::Hidden;
        settings.agent_config.thinking_visibility = term_core::ThinkingVisibility::Hidden;
    } else if settings.agent_config.pi.model.expand_thinking_blocks {
        settings.agent_surface.thinking_style = term_core::AgentThinkingStyle::Expanded;
        settings.agent_config.thinking_visibility = term_core::ThinkingVisibility::Expanded;
    }
    settings.agent_surface.omit_thinking_summaries =
        settings.agent_config.pi.model.omit_thinking_summaries;
    let _ = term_core::write_emu_settings_overlay(&settings.agent_config.pi);
    if preserve_sync && !is_omp {
        let _ = term_core::sync_runtime_settings_to_disk_with_config(
            &settings.agent_config.pi,
            &settings.agent_config,
        );
    }
}
