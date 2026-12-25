mod actions;
mod command_palette;
mod file_preview_pane;
mod files_panel;
mod motion;
mod settings_view;
mod shell;
mod terminal_element;
mod terminal_pane;
mod theme;

use actions::Quit;
use gpui_kit::{
    App, AppContext, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};
use term_core::{AppSettings, default_settings_path, load_settings};
use shell::ShellView;
use std::path::PathBuf;
use theme::AppThemeState;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("warn,term_core=info,term_app=info")
            }),
        )
        .init();

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);

    app.on_reopen(|cx: &mut App| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        }
        cx.activate(true);
    });

    app.run(|cx: &mut App| {
        gpui_kit::init(cx);
        let settings = load_initial_settings();
        theme::sync_kit_theme(&settings, cx);
        cx.set_global(AppThemeState::new(settings, cx));
        actions::register_keybindings(cx);
        actions::register_menus(cx);
        cx.on_action::<Quit>(|_, cx| cx.quit());
        open_main_window(cx);
        cx.activate(true);
    });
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

fn open_main_window(cx: &mut App) {
    let cwd = std::env::current_dir()
        .ok()
        .filter(|p| p.is_dir() && p.as_path() != std::path::Path::new("/"))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"));

    let material = cx.global::<AppThemeState>().settings.window_material;
    let bounds = Bounds::centered(None, size(px(1240.0), px(780.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("TermEmu".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(13.0))),
        }),
        window_background: theme::window_background_for_material(material),
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(620.0), px(400.0))),
        app_id: Some("term-emu".to_string()),
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| ShellView::new(cwd, window, cx))
    })
    .detach_and_log_err(cx);
}
