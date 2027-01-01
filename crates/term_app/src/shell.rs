use crate::actions::{
    ChangeFolder, CheckForUpdates, ClearTerminal, ClosePane, CloseTab, CycleLayout, FocusPaneDown,
    FocusPaneLeft, FocusPaneRight, FocusPaneUp, JumpToLatestNotification, MovePaneDown,
    MovePaneLeft, MovePaneRight, MovePaneUp, NewTab, NextTab, OpenAgent, OpenAgentHistory,
    OpenBrowser, OpenThemePicker,
    PopOutPaneToPip, PrevTab, RebalancePanes, RenameTab, ResetZoom, SHORTCUT_DEFS, SaveFile,
    SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5, SelectTab6, SelectTab7,
    SelectTab8, SelectTab9, SplitDown, SplitRight, ToggleAgentInterface, ToggleAutomations,
    ToggleCommandPalette, ToggleDoNotDisturb, ToggleFilesPanel, ToggleFind, ToggleFoldWork,
    ToggleGitPanel, ToggleMaximizePane, ToggleMcpMarketplace, ToggleMemory, ToggleNotifications,
    ToggleRail, ToggleSecretsVault, ToggleSettings, ToggleSkillsMarketplace, ToggleUsageInsights,
    ZoomIn, ZoomOut, format_keystroke_display, keystroke_to_binding_spec,
    register_keybindings_with_overrides,
};
use crate::agent_canvas::render_vanta_shimmer_text;
use crate::agent_pane::{AgentPaneActivity, AgentPaneEvent, AgentPaneView};
use crate::automations::{AutomationRuntime, AutomationsPaneEvent, AutomationsPaneView};
use crate::browser_pane::{BrowserPaneEvent, BrowserPaneView};
use crate::companion_panel::{
    CompanionChangesAction, CompanionPanelTab, render_agent_changes_body, render_companion_tab_bar,
};
use crate::diff_review_pane::{DiffReviewEvent, DiffReviewMode, DiffReviewPaneView};
use crate::git_panel::{GitPanelEvent, GitPanelView};
use crate::memory_pane::{MemoryPaneEvent, MemoryPaneView};
use crate::secrets_pane::{SecretsVaultEvent, SecretsVaultView};
use crate::command_palette::{
    CommandPaletteState, PaletteAction, PaletteFilter, build_palette_items, highlighted_theme_id,
    render_command_palette, visual_index_for_selection,
};
use crate::file_preview_pane::{FilePreviewEvent, FilePreviewPaneView, language_icon_and_color};
use crate::files_panel::{
    FilesAndViewerState, SidePanelResizeTarget, render_file_explorer_panel,
};
use crate::motion::{
    nav_spring, panel_spring, popover_transition, sample_enter, sample_presence, spring_f32,
    tray_spring,
};
use crate::notifications_view::{
    kind_color, render_notification_center, render_notification_toasts,
};
use crate::pane_context_menu::{
    PaneContextMenu, RenameTabState, TabContextMenu, TabModalMode, render_pane_context_menu,
    render_rename_tab_modal, render_tab_context_menu, tab_color_hsla,
};
use crate::provider_assets::render_provider_svg;
use crate::settings::{
    SettingsCategory, SettingsControls, SettingsUiState, ThemeFilter, render_settings_pane,
};
use crate::mcp_marketplace::{McpMarketplaceState, render_mcp_marketplace};
use crate::skills_marketplace::{SkillsMarketplaceState, render_skills_marketplace};
use crate::terminal_element::set_defer_pty_resize;
use crate::terminal_pane::{TerminalPaneEvent, TerminalPaneView};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, DynamicThemePack, ThemeTokens, all_available_themes, app_zoom,
    decode_wallpaper_render_image, floating_shadows, import_theme_file_to_disk, px,
    reload_disk_themes, rgb_hex, sync_kit_theme_with_override, theme_pack_by_id,
};
use crate::usage_insights_view::{UsageInsightsEvent, UsageInsightsView};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, DragMoveEvent, Entity,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseMoveEvent, ObjectFit, ParentElement, PathPromptOptions, Pixels, Render,
    RenderImage, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage as _,
    Subscription, Task, Window, WindowAppearance, WindowBackgroundAppearance, WindowControlArea,
    canvas, div, img, relative,
};
use term_core::{
    AGENT_API_KEY_ENV_VARS, AgentApiKeyStatus, AgentHookKind, AgentHookStatus, AgentInterfaceMode,
    AgentKind, AgentOpenPlacement, AppSettings, AppearanceMode, BackgroundFit, BellBehavior,
    BrowserCommand, BrowserIpcGuard, BrowserIpcRequest, BrowserPaneSummary, BrowserPlacement,
    BrowserResponse, CURRENT_VERSION, CloseOnExit, CreateTabSpec, DEFAULT_TOAST_DURATION_MS,
    Direction, ExtendedAppCommand, GitChangeGroup, GitDiffScope, IncomingHookPayload,
    IncomingSocketMessage, IsolationInfraStatus, LayoutMode, MAX_RAIL_WIDTH, MAX_SPLIT_RATIO,
    MIN_RAIL_WIDTH, MIN_SPLIT_RATIO, NotificationCenter, NotificationFilter, NotificationId,
    NotificationKind, NotificationOrigin, NotifySocketGuard, OmpLiveConfig, OmpProviderCategory,
    OmpProviderSnapshot, OmpValueType, OscUrgency, PaneDropZone, PaneId, PaneInfo, PaneKind,
    RailSide, ReleaseInfo, RunMode, RunTriggerKind, ShellCommand, SplitAxis, SplitId, SplitNode,
    TabId, TerminalTab, WorkspaceCommand, WorkspaceIpcGuard, WorkspaceIpcRequest,
    WorkspaceResponse, WorkspaceState, WorkspaceWireCommand, agent_api_key_status,
    build_agent_cli_command_with_mcp, check_for_update, classify_notification_kind,
    default_automations_path, default_browser_socket_path, default_notify_socket_path,
    default_session_path, default_settings_path, default_workspace_socket_path, detect_agent_name,
    detect_all_agent_hooks, detect_isolation_infra, detect_provider_snapshot,
    discover_mcp_servers_with_enabled, download_and_install_update, git_list_worktrees,
    git_repo_root, git_status_snapshot, install_agent_hook, is_generic_agent_title,
    load_omp_live_config, load_session, lookup_agent_session_title, normalize_browser_url,
    now_unix_ms, play_notification_sound, probe_omp_enum_options, reset_omp_config_value,
    resolve_agent_binary, resolve_notify_binary_path, resolve_omp_binary, save_session,
    save_settings, schedule_relaunch, set_omp_config_value, start_browser_ipc_server,
    start_ipc_listener, start_workspace_ipc_server, truncate_chars, uninstall_agent_hook,
    write_native_prompt_config, write_native_prompt_env,
    write_zero_fork_zsh_prompt_script_with_theme,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

trait FlexGrowExt: Styled {
    fn style_flex_grow(mut self, grow: f32) -> Self {
        self.style().flex_grow = Some(grow);
        self.style().flex_shrink = Some(1.0);
        self.style().flex_basis = Some(gpui_kit::Length::Definite(
            gpui_kit::DefiniteLength::Absolute(gpui_kit::AbsoluteLength::Pixels(gpui_kit::px(0.0))),
        ));
        self
    }
}

impl FlexGrowExt for Div {}
impl FlexGrowExt for Stateful<Div> {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveOverlay {
    None,
    CommandPalette,
    Notifications,
    SkillsMarketplace,
    McpMarketplace,
}

#[derive(Debug, Clone, Copy)]
struct ActiveSplitResize {
    split_id: SplitId,
    axis: SplitAxis,
}

#[derive(Debug, Clone, Copy)]
struct ActiveSidePanelResize {
    target: SidePanelResizeTarget,
    start_x: f32,
    start_width: f32,
}

#[derive(Debug, Clone, Copy)]
struct ActiveRailResize {
    start_x: f32,
    start_width: f32,
    is_right: bool,
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    if trimmed == "~"
        && let Some(home) = dirs::home_dir()
    {
        return home;
    }
    PathBuf::from(trimmed)
}

#[derive(Clone, Copy)]
struct DraggedPane {
    pane_id: PaneId,
}

struct DraggedPaneGhost {
    label: SharedString,
}

impl Render for DraggedPaneGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = &cx.global::<AppThemeState>().tokens;
        div()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(tokens.surface_dialog)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(floating_shadows(tokens.is_dark))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(Icon::new(IconName::Move).size(px(12.0)).text_color(tokens.text_muted))
            .child(
                div()
                    .font_family(tokens.ui_sans.clone())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child(self.label.clone()),
            )
    }
}

#[derive(Clone, Copy)]
struct DraggedTab {
    tab_id: TabId,
}

struct DraggedTabGhost {
    label: SharedString,
}

impl Render for DraggedTabGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = &cx.global::<AppThemeState>().tokens;
        div()
            .px(px(10.0))
            .py(px(4.5))
            .rounded_full()
            .bg(tokens.surface_dialog)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(floating_shadows(tokens.is_dark))
            .font_family(tokens.ui_sans.clone())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(tokens.text)
            .child(self.label.clone())
    }
}

fn compute_drop_zone(pos_x: f32, pos_y: f32, bounds: Bounds<Pixels>) -> PaneDropZone {
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(1.0);
    let bh = f32::from(bounds.size.height).max(1.0);

    let rx = ((pos_x - bx) / bw).clamp(0.0, 1.0);
    let ry = ((pos_y - by) / bh).clamp(0.0, 1.0);

    const EDGE: f32 = 0.29;
    let d_left = rx;
    let d_right = 1.0 - rx;
    let d_top = ry;
    let d_bottom = 1.0 - ry;

    let min_edge = d_left.min(d_right).min(d_top).min(d_bottom);
    if min_edge >= EDGE {
        PaneDropZone::Center
    } else if min_edge == d_left {
        PaneDropZone::Left
    } else if min_edge == d_right {
        PaneDropZone::Right
    } else if min_edge == d_top {
        PaneDropZone::Top
    } else {
        PaneDropZone::Bottom
    }
}

#[derive(Clone, Debug)]
pub struct RecentlyClosedItem {
    pub title: String,
    pub path: PathBuf,
    pub is_file: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PipCorner {
    #[default]
    BottomRight,
    BottomLeft,
    TopLeft,
    TopRight,
}

impl PipCorner {
    fn next(self) -> Self {
        match self {
            Self::BottomRight => Self::BottomLeft,
            Self::BottomLeft => Self::TopLeft,
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::BottomRight,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::BottomRight => "Bottom-Right",
            Self::BottomLeft => "Bottom-Left",
            Self::TopLeft => "Top-Left",
            Self::TopRight => "Top-Right",
        }
    }
}

#[derive(Debug, Clone)]
struct PipPaneState {
    pane_id: PaneId,
    info: PaneInfo,
    corner: PipCorner,
    width: f32,
    height: f32,
    minimized: bool,
}

#[derive(Debug, Clone, Copy)]
struct ActivePipResize {
    start_x: f32,
    start_y: f32,
    start_w: f32,
    start_h: f32,
    corner: PipCorner,
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Installing(String),
    ReadyToRelaunch { version: String, app_path: PathBuf },
    Failed(String),
}

pub struct ShellView {
    pub workspace: WorkspaceState,
    panes: HashMap<PaneId, Entity<TerminalPaneView>>,
    pane_subs: HashMap<PaneId, Subscription>,
    preview_panes: HashMap<PaneId, Entity<FilePreviewPaneView>>,
    preview_subs: HashMap<PaneId, Subscription>,
    agent_panes: HashMap<PaneId, Entity<AgentPaneView>>,
    agent_subs: HashMap<PaneId, Subscription>,
    usage_panes: HashMap<PaneId, Entity<UsageInsightsView>>,
    usage_subs: HashMap<PaneId, Subscription>,
    automations_panes: HashMap<PaneId, Entity<AutomationsPaneView>>,
    automations_subs: HashMap<PaneId, Subscription>,
    browser_panes: HashMap<PaneId, Entity<BrowserPaneView>>,
    browser_subs: HashMap<PaneId, Subscription>,
    secrets_panes: HashMap<PaneId, Entity<SecretsVaultView>>,
    secrets_subs: HashMap<PaneId, Subscription>,
    memory_panes: HashMap<PaneId, Entity<MemoryPaneView>>,
    memory_subs: HashMap<PaneId, Subscription>,
    diff_review_panes: HashMap<PaneId, Entity<DiffReviewPaneView>>,
    diff_review_subs: HashMap<PaneId, Subscription>,
    pip_pane: Option<PipPaneState>,
    resizing_pip: Option<ActivePipResize>,
    _browser_ipc: Option<BrowserIpcGuard>,
    _browser_ipc_task: Option<Task<()>>,
    _workspace_ipc: Option<WorkspaceIpcGuard>,
    _workspace_ipc_task: Option<Task<()>>,
    pub automation_runtime: Arc<AutomationRuntime>,
    _automations_bg_task: Task<()>,
    pub files: FilesAndViewerState,
    pub files_open: bool,
    window_active: bool,
    live_files_width: Option<f32>,
    git_panel: Entity<GitPanelView>,
    _git_panel_sub: Subscription,
    pub companion_open: bool,
    pub companion_tab: CompanionPanelTab,
    live_companion_width: Option<f32>,

    horizontal_tab_scroll: gpui_kit::ScrollHandle,
    _macos_notif_click_task: Task<()>,
    _macos_menubar_task: Task<()>,
    resizing_side_panel: Option<ActiveSidePanelResize>,
    live_rail_width: Option<f32>,
    resizing_rail: Option<ActiveRailResize>,
    resizing_split: Option<ActiveSplitResize>,
    split_bounds: Rc<RefCell<HashMap<SplitId, Bounds<Pixels>>>>,
    dragging_pane: Option<PaneId>,
    pane_drop_target: Option<(PaneId, PaneDropZone)>,
    window_drag_armed: Rc<Cell<bool>>,
    collapsed_pane_groups: HashSet<TabId>,
    collapsed_tab_groups: HashSet<String>,
    hovered_dock_tab: Option<TabId>,
    last_rendered_tab_id: Option<TabId>,
    /// Dock `+` long-hover launcher tray state (quick click = new tab, long hover = more views/settings).
    dock_plus_menu_open: bool,
    dock_plus_hovering_btn: bool,
    dock_plus_hovering_tray: bool,
    _dock_plus_task: Option<Task<()>>,
    layout_toast: Option<(String, Instant)>,
    overlay: ActiveOverlay,
    pub command_palette: CommandPaletteState,
    pub skills_marketplace: SkillsMarketplaceState,
    pub mcp_marketplace: McpMarketplaceState,
    pub pane_menu: Option<PaneContextMenu>,
    pub tab_menu: Option<TabContextMenu>,
    pub rename_tab: RenameTabState,
    pub recently_closed: Vec<RecentlyClosedItem>,
    pub settings_category: SettingsCategory,
    pub settings_ui: SettingsUiState,
    pub(crate) settings_peeking: bool,
    pub(crate) theme_import_status: Option<String>,
    preview_theme_id: Option<String>,
    pub settings_theme_filter: ThemeFilter,
    pub settings_search_query: String,
    pub settings_controls: SettingsControls,
    pub omp_live_config: OmpLiveConfig,
    pub omp_config_loading: bool,
    pub omp_config_status: Option<(String, bool)>,
    omp_config_write_seq: u64,
    // Dynamic "All OMP" 727-setting browser state
    pub omp_all_search_query: String,
    pub omp_all_only_modified: bool,
    pub omp_all_type_filter: Option<OmpValueType>,
    pub omp_all_expanded_groups: HashSet<String>,
    pub omp_all_editing_key: Option<String>,
    pub omp_all_edit_error: Option<String>,
    pub omp_enum_options_cache: HashMap<String, Vec<String>>,
    pub omp_enum_loading_keys: HashSet<String>,
    // Provider onboarding state
    pub omp_provider_snapshot: OmpProviderSnapshot,
    pub omp_providers_loading: bool,
    pub omp_provider_category: Option<OmpProviderCategory>,
    pub omp_provider_only_connected: bool,
    pub omp_provider_expanded_id: Option<&'static str>,
    pub omp_provider_search_query: String,
    pub settings_thinking_slider_bounds: Rc<Cell<(f32, f32)>>,
    pub settings_thinking_drag_ratio: Option<f32>,
    pub isolation_infra: IsolationInfraStatus,
    pub recording_shortcut_id: Option<&'static str>,
    pub shortcut_search_query: String,
    close_confirm_pane: Option<(PaneId, Instant)>,
    _session_save_task: Option<Task<()>>,
    pub notifications: NotificationCenter,
    pub notification_filter: NotificationFilter,
    pub agent_hook_statuses: Vec<AgentHookStatus>,
    notify_socket_path: Option<PathBuf>,
    _notify_socket: Option<NotifySocketGuard>,
    _notify_listener_task: Option<Task<()>>,
    _notif_expiry_task: Option<Task<()>>,
    pub update_state: UpdateState,
    _update_task: Option<Task<()>>,
    focus_handle: FocusHandle,
    pending_focus_active_pane: bool,
    _window_activation_sub: Subscription,
    _window_appearance_sub: Subscription,
    last_window_background: WindowBackgroundAppearance,
    wallpaper_image: Option<Arc<RenderImage>>,
    wallpaper_loaded_path: String,
    wallpaper_loading_gen: u64,
    pending_drop_wallpapers: Vec<Arc<RenderImage>>,
    _toast_task: Option<Task<()>>,
    _title_hydrate_task: Option<Task<()>>,
    _settings_save_task: Option<Task<()>>,
    sidebar_anim_phase: f32,
    _sidebar_activity_task: Option<Task<()>>,
}

impl Focusable for ShellView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ShellView {
    #[allow(dead_code)]
    pub fn new(initial_cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_command(initial_cwd, None, window, cx)
    }

    pub fn new_with_command(
        initial_cwd: PathBuf,
        initial_command: Option<ShellCommand>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let is_driver = std::env::var_os("GPUI_KIT_DRIVER").is_some();
        let workspace = if settings.restore_session_on_launch && !is_driver {
            default_session_path()
                .and_then(|p| load_session(&p, &initial_cwd).ok().flatten())
                .unwrap_or_else(|| WorkspaceState::new(initial_cwd.clone()))
        } else {
            WorkspaceState::new(initial_cwd.clone())
        };
        let files_root = workspace.focused_cwd();
        let files = FilesAndViewerState::new(files_root, settings.show_hidden_files);
        let settings_controls = SettingsControls::new(&settings, window, cx);
        let command_palette = CommandPaletteState::new(window, cx);
        let skills_marketplace = SkillsMarketplaceState::new(window, cx);
        let mcp_marketplace = McpMarketplaceState::new(window, cx);
        let rename_tab = RenameTabState::new(window, cx);

        let focus_handle = cx.focus_handle();
        let window_activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.window_active = active;
            this.git_panel
                .update(cx, |g, cx| g.set_window_active(active, cx));
            for tp in this.panes.values() {
                tp.update(cx, |t, cx| t.set_window_active(active, cx));
            }
            this.notify_active_tab_agents(cx);
            this.sync_sidebar_activity_clock(cx);
            if !active {
                if this.settings_peeking {
                    this.settings_peeking = false;
                    cx.notify();
                }
                return;
            }
            let focused_is_browser = this
                .workspace
                .focused_pane_id()
                .is_some_and(|pid| matches!(this.pane_kind(pid), PaneKind::Browser { .. }));
            let occluded = this.overlay != ActiveOverlay::None
                || this.pane_menu.is_some()
                || this.tab_menu.is_some()
                || this.rename_tab.tab_id.is_some();
            crate::browser_pane::ensure_gpui_first_responder(
                window,
                !focused_is_browser || occluded,
            );
            if !occluded && window.focused(cx).is_none() {
                this.focus_active_pane(window, cx);
            }
        });
        let window_appearance_sub = cx.observe_window_appearance(window, |this, _window, cx| {
            this.on_system_appearance_changed(cx);
        });
        let agent_hook_statuses = detect_all_agent_hooks();

        let (ipc_tx, ipc_rx) = smol::channel::unbounded::<IncomingSocketMessage>();
        let notify_socket = default_notify_socket_path().and_then(|sock_path| {
            let tx = ipc_tx.clone();
            match start_ipc_listener(sock_path, move |msg| {
                let _ = tx.try_send(msg);
            }) {
                Ok(guard) => Some(guard),
                Err(err) => {
                    tracing::warn!("Could not start agent notify/IPC socket: {err}");
                    None
                }
            }
        });
        let notify_socket_path = notify_socket.as_ref().map(|g| g.path().to_path_buf());
        let notify_listener_task = if notify_socket.is_some() {
            Some(cx.spawn_in(window, async move |this, cx| {
                while let Ok(msg) = ipc_rx.recv().await {
                    let res = this.update_in(cx, |view, window, cx| match msg {
                        IncomingSocketMessage::Notification(payload) => {
                            view.handle_incoming_hook_payload(payload, window, cx);
                        }
                        IncomingSocketMessage::Command(cmd) => {
                            view.handle_incoming_shell_command(cmd, window, cx);
                        }
                    });
                    if res.is_err() {
                        break;
                    }
                }
            }))
        } else {
            None
        };

        let (macos_notif_tx, macos_notif_rx) = smol::channel::unbounded::<()>();
        crate::macos_notifications::set_click_wake_callback(move || {
            let _ = macos_notif_tx.try_send(());
        });
        let macos_notif_click_task = cx.spawn_in(window, async move |this, cx| {
            while macos_notif_rx.recv().await.is_ok() {
                let clicks = crate::macos_notifications::drain_clicked_notifications();
                if clicks.is_empty() {
                    continue;
                }
                let res = this.update_in(cx, |view, window, cx| {
                    window.activate_window();
                    for (tab_id, pane_id) in clicks {
                        let resolved_tab = tab_id.or_else(|| {
                            pane_id.and_then(|pid| {
                                view.workspace
                                    .tabs
                                    .iter()
                                    .find(|t| t.root.pane_ids().contains(&pid))
                                    .map(|t| t.id)
                            })
                        });
                        if let Some(tid) = resolved_tab {
                            view.select_tab(tid, window, cx);
                        }
                        if let Some(pid) = pane_id {
                            view.workspace.focus_pane(pid);
                            view.notifications.mark_pane_read(pid);
                            view.focus_active_pane(window, cx);
                        }
                    }
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        });
        let (macos_menubar_tx, macos_menubar_rx) = smol::channel::unbounded::<()>();
        if !is_driver {
            crate::macos_menubar::set_visible(settings.show_menubar_icon);
            crate::macos_menubar::set_wake_callback(move || {
                let _ = macos_menubar_tx.try_send(());
            });
        }
        let auto_start_daemon_at_launch = !is_driver && settings.auto_start_daemon;
        let macos_menubar_task = cx.spawn_in(window, async move |this, cx| {
            // Kick off startup daemon auto-start or status probe off the main thread.
            if !is_driver {
                let _ = this.update(cx, |view, cx| {
                    view.sync_menubar_status(cx);
                    if auto_start_daemon_at_launch {
                        view.ensure_daemon_on_launch_async(cx);
                    } else {
                        view.probe_session_daemon_async(cx);
                    }
                });
            }
            while macos_menubar_rx.recv().await.is_ok() {
                let actions = crate::macos_menubar::drain_actions();
                if actions.is_empty() {
                    continue;
                }
                let res = this.update_in(cx, |view, window, cx| {
                    for action in actions {
                        match action {
                            crate::macos_menubar::MenuBarAction::ShowWindow => {
                                window.activate_window();
                            }
                            crate::macos_menubar::MenuBarAction::NewTab => {
                                window.activate_window();
                                view.new_tab(window, cx);
                            }
                            crate::macos_menubar::MenuBarAction::OpenSettings => {
                                window.activate_window();
                                view.select_settings_category(
                                    SettingsCategory::SessionsAndPerf,
                                    window,
                                    cx,
                                );
                                view.open_settings_pane(window, cx);
                            }
                            crate::macos_menubar::MenuBarAction::StartDaemon => {
                                view.start_session_daemon_async(cx);
                            }
                            crate::macos_menubar::MenuBarAction::StopDaemon => {
                                view.stop_session_daemon_async(cx);
                            }
                            crate::macos_menubar::MenuBarAction::InstallLaunchAgent => {
                                view.install_daemon_launch_agent(cx);
                            }
                            crate::macos_menubar::MenuBarAction::RemoveLaunchAgent => {
                                view.uninstall_daemon_launch_agent(cx);
                            }
                            crate::macos_menubar::MenuBarAction::RefreshStatus => {
                                view.probe_session_daemon_async(cx);
                            }
                        }
                    }
                    cx.notify();
                });
                if res.is_err() {
                    break;
                }
            }
        });
        let automation_runtime = AutomationRuntime::new(
            if is_driver {
                None
            } else {
                default_automations_path()
            },
            workspace.focused_cwd(),
            settings.agent_omp_binary.clone(),
            !is_driver,
        );
        let rt_bg = Arc::clone(&automation_runtime);
        let automations_bg_task = cx.spawn_in(window, async move |this, cx| {
            let mut ticks: u64 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(2000))
                    .await;
                ticks = ticks.wrapping_add(1);
                let notes = rt_bg.drain_pending_notifications();
                let should_tick_sched = !is_driver && ticks.is_multiple_of(8);
                if should_tick_sched {
                    let rt_sched = Arc::clone(&rt_bg);
                    cx.background_executor()
                        .spawn(async move {
                            let _ = rt_sched.tick_scheduler();
                        })
                        .detach();
                }
                if !notes.is_empty() || should_tick_sched {
                    let res = this.update_in(cx, |view, window, cx| {
                        let cwd = view.workspace.focused_cwd();
                        let omp_bin = cx
                            .global::<AppThemeState>()
                            .settings
                            .agent_omp_binary
                            .clone();
                        view.automation_runtime.set_environment(cwd, omp_bin);
                        for note in notes {
                            view.ingest_notification(
                                None,
                                Some(view.workspace.active_tab_id),
                                Some(format!("Workflow · {}", note.workflow_name)),
                                note.kind,
                                NotificationOrigin::AgentHook,
                                note.title,
                                note.body,
                                Some(note.cwd),
                                false,
                                window,
                                cx,
                            );
                        }
                    });
                    if res.is_err() {
                        break;
                    }
                }
            }
        });

        let (browser_ipc_guard, browser_ipc_task) = if is_driver {
            (None, None)
        } else if let Some(sock_path) = default_browser_socket_path() {
            let (tx, rx) = smol::channel::unbounded::<BrowserIpcRequest>();
            match start_browser_ipc_server(sock_path, move |req| {
                let _ = tx.send_blocking(req);
            }) {
                Ok(guard) => {
                    let task = cx.spawn_in(window, async move |this, cx| {
                        while let Ok(req) = rx.recv().await {
                            let res = this.update_in(cx, |view, window, cx| {
                                view.handle_browser_ipc_request(req, window, cx);
                            });
                            if res.is_err() {
                                break;
                            }
                        }
                    });
                    (Some(guard), Some(task))
                }
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };

        let (workspace_ipc_guard, workspace_ipc_task) = if is_driver {
            (None, None)
        } else if let Some(sock_path) = default_workspace_socket_path() {
            let (tx, rx) = smol::channel::unbounded::<WorkspaceIpcRequest>();
            match start_workspace_ipc_server(sock_path, move |req| {
                let _ = tx.send_blocking(req);
            }) {
                Ok(guard) => {
                    let task = cx.spawn_in(window, async move |this, cx| {
                        while let Ok(req) = rx.recv().await {
                            let res = this.update_in(cx, |view, window, cx| {
                                view.handle_workspace_ipc_request(req, window, cx);
                            });
                            if res.is_err() {
                                break;
                            }
                        }
                    });
                    (Some(guard), Some(task))
                }
                Err(_) => (None, None),
            }
        } else {
            (None, None)
        };

        let initial_cwd = workspace.focused_cwd();
        let git_panel = cx.new(|cx| {
            GitPanelView::new(initial_cwd, settings.clone(), window, cx)
        });
        let git_panel_sub = cx.subscribe_in(&git_panel, window, |this, _panel, ev, window, cx| {
            match ev {
                GitPanelEvent::OpenFileDiff {
                    repo_root,
                    path,
                    staged,
                } => {
                    let scope = GitDiffScope::File {
                        path: path.clone(),
                        staged: *staged,
                    };
                    this.open_diff_review_pane(
                        repo_root.clone(),
                        Some(path.clone()),
                        DiffReviewMode::Git(scope),
                        None,
                        window,
                        cx,
                    );
                }
                GitPanelEvent::OpenWorkingDiff { repo_root, scope } => {
                    this.open_diff_review_pane(
                        repo_root.clone(),
                        None,
                        DiffReviewMode::Git(scope.clone()),
                        None,
                        window,
                        cx,
                    );
                }
                GitPanelEvent::OpenCommitDiff { repo_root, sha } => {
                    this.open_diff_review_pane(
                        repo_root.clone(),
                        None,
                        DiffReviewMode::Git(GitDiffScope::Commit(sha.clone())),
                        None,
                        window,
                        cx,
                    );
                }
                GitPanelEvent::OpenFile { path } => {
                    this.open_file_in_viewer(path.clone(), window, cx);
                }
                GitPanelEvent::OpenAgentInWorktree {
                    worktree_path,
                    branch,
                } => {
                    let agent = cx.global::<AppThemeState>().settings.agent_default_kind;
                    let title = branch
                        .clone()
                        .or_else(|| {
                            worktree_path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                        })
                        .unwrap_or_else(|| agent.display_name().to_string());
                    this.open_agent_in_new_tab(
                        agent,
                        worktree_path.clone(),
                        title,
                        None,
                        window,
                        cx,
                    );
                }
                GitPanelEvent::OpenTerminalInWorktree { worktree_path } => {
                    let (_tid, pid) = this.workspace.create_tab(worktree_path.clone());
                    this.ensure_pane_spawned(pid, window, cx);
                    this.sync_files_root_to_active_pane(cx);
                    this.focus_active_pane(window, cx);
                    this.schedule_session_save(cx);
                    cx.notify();
                }
                GitPanelEvent::RepoMutated { repo_root } => {
                    this.refresh_files_panel(cx);
                    this.refresh_diff_review_panes_for_repo(Some(repo_root.as_path()), cx);
                }
            }
        });

        let mut view = Self {
            workspace,
            panes: HashMap::new(),
            pane_subs: HashMap::new(),
            preview_panes: HashMap::new(),
            preview_subs: HashMap::new(),
            agent_panes: HashMap::new(),
            agent_subs: HashMap::new(),
            usage_panes: HashMap::new(),
            usage_subs: HashMap::new(),
            automations_panes: HashMap::new(),
            automations_subs: HashMap::new(),
            browser_panes: HashMap::new(),
            browser_subs: HashMap::new(),
            secrets_panes: HashMap::new(),
            secrets_subs: HashMap::new(),
            memory_panes: HashMap::new(),
            memory_subs: HashMap::new(),
            diff_review_panes: HashMap::new(),
            diff_review_subs: HashMap::new(),
            pip_pane: None,
            resizing_pip: None,
            _browser_ipc: browser_ipc_guard,
            _browser_ipc_task: browser_ipc_task,
            _workspace_ipc: workspace_ipc_guard,
            _workspace_ipc_task: workspace_ipc_task,
            automation_runtime,
            _automations_bg_task: automations_bg_task,
            files,
            files_open: false,
            window_active: true,
            live_files_width: None,
            git_panel,
            _git_panel_sub: git_panel_sub,
            companion_open: false,
            companion_tab: CompanionPanelTab::Git,
            live_companion_width: None,

            horizontal_tab_scroll: gpui_kit::ScrollHandle::new(),
            _macos_notif_click_task: macos_notif_click_task,
            _macos_menubar_task: macos_menubar_task,
            resizing_side_panel: None,
            live_rail_width: None,
            resizing_rail: None,
            resizing_split: None,
            split_bounds: Rc::new(RefCell::new(HashMap::new())),
            dragging_pane: None,
            pane_drop_target: None,
            window_drag_armed: Rc::new(Cell::new(false)),
            collapsed_pane_groups: HashSet::new(),
            collapsed_tab_groups: HashSet::new(),
            hovered_dock_tab: None,
            last_rendered_tab_id: None,
            dock_plus_menu_open: false,
            dock_plus_hovering_btn: false,
            dock_plus_hovering_tray: false,
            _dock_plus_task: None,
            layout_toast: None,
            overlay: ActiveOverlay::None,
            command_palette,
            skills_marketplace,
            mcp_marketplace,
            pane_menu: None,
            tab_menu: None,
            rename_tab,
            recently_closed: Vec::new(),
            settings_category: SettingsCategory::Appearance,
            settings_ui: SettingsUiState::default(),
            settings_peeking: false,
            theme_import_status: None,
            preview_theme_id: None,
            settings_theme_filter: ThemeFilter::All,
            settings_search_query: String::new(),
            settings_controls,
            omp_live_config: OmpLiveConfig::default(),
            omp_config_loading: false,
            omp_config_status: None,
            omp_config_write_seq: 0,
            omp_all_search_query: String::new(),
            omp_all_only_modified: false,
            omp_all_type_filter: None,
            omp_all_expanded_groups: HashSet::new(),
            omp_all_editing_key: None,
            omp_all_edit_error: None,
            omp_enum_options_cache: HashMap::new(),
            omp_enum_loading_keys: HashSet::new(),
            omp_provider_snapshot: OmpProviderSnapshot::default(),
            omp_providers_loading: false,
            omp_provider_category: None,
            omp_provider_only_connected: false,
            omp_provider_expanded_id: None,
            omp_provider_search_query: String::new(),
            settings_thinking_slider_bounds: Rc::new(Cell::new((0.0, 1.0))),
            settings_thinking_drag_ratio: None,
            isolation_infra: IsolationInfraStatus::default(),
            recording_shortcut_id: None,
            shortcut_search_query: String::new(),
            close_confirm_pane: None,
            _session_save_task: None,
            notifications: NotificationCenter::new(),
            notification_filter: NotificationFilter::All,
            agent_hook_statuses,
            notify_socket_path,
            _notify_socket: notify_socket,
            _notify_listener_task: notify_listener_task,
            _notif_expiry_task: None,
            update_state: UpdateState::Idle,
            _update_task: None,
            focus_handle,
            pending_focus_active_pane: false,
            _window_activation_sub: window_activation_sub,
            _window_appearance_sub: window_appearance_sub,
            last_window_background: crate::startup::effective_window_background(&settings),
            wallpaper_image: None,
            wallpaper_loaded_path: String::new(),
            wallpaper_loading_gen: 0,
            pending_drop_wallpapers: Vec::new(),
            _toast_task: None,
            _title_hydrate_task: None,
            _settings_save_task: None,
            sidebar_anim_phase: 0.0,
            _sidebar_activity_task: None,
        };

        if let Some(active_tab) = view.workspace.active_tab().cloned() {
            for pid in active_tab.root.pane_ids() {
                match view.pane_kind(pid) {
                    PaneKind::Terminal => {
                        view.ensure_pane_spawned(pid, window, cx);
                    }
                    PaneKind::FilePreview { path } => {
                        view.ensure_preview_spawned(pid, path, window, cx);
                    }
                    PaneKind::Agent { agent, session_id } => {
                        let cwd = view.pane_cwd(pid);
                        view.ensure_agent_spawned(
                            pid,
                            agent,
                            cwd,
                            session_id,
                            false,
                            None,
                            window,
                            cx,
                        );
                    }
                    PaneKind::UsageInsights => {
                        view.ensure_usage_spawned(pid, window, cx);
                    }
                    PaneKind::Automations => {
                        let cwd = view.pane_cwd(pid);
                        view.ensure_automations_spawned(pid, cwd, window, cx);
                    }
                    PaneKind::Browser { url } => {
                        view.ensure_browser_spawned(pid, url, false, window, cx);
                    }
                    PaneKind::SecretsVault => {
                        view.ensure_secrets_spawned(pid, window, cx);
                    }
                    PaneKind::Memory => {
                        let cwd = view.pane_cwd(pid);
                        view.ensure_memory_spawned(pid, cwd, window, cx);
                    }
                    PaneKind::DiffReview {
                        repo_root,
                        focus_path,
                        agent_pane_id,
                    } => {
                        let mode = if let Some(aid) = agent_pane_id {
                            DiffReviewMode::AgentReview { agent_pane_id: aid }
                        } else {
                            DiffReviewMode::Git(GitDiffScope::WorkingTree)
                        };
                        view.ensure_diff_review_spawned(
                            pid,
                            repo_root,
                            mode,
                            focus_path,
                            agent_pane_id,
                            window,
                            cx,
                        );
                    }
                    PaneKind::Settings => {}
                }
            }
            view.focus_active_pane(window, cx);
        }
        if !settings.background_image.path.trim().is_empty() {
            view.sync_wallpaper_from_path(settings.background_image.path.clone(), cx);
        }
        // Defer non-critical background hydration & update checks past Frame 1 so the
        // initial window paints and becomes interactive with minimal startup latency.
        if !is_driver {
            let auto_check_updates = settings.auto_check_updates;
            let init_prompt = settings.prompt.clone();
            let init_accents = cx.global::<AppThemeState>().tokens.prompt_theme_accents();
            let weak_view = cx.weak_entity();
            window.on_next_frame(move |_window, cx| {
                crate::startup::launch_mark("first_frame");
                cx.background_executor()
                    .spawn(async move {
                        let _ = write_zero_fork_zsh_prompt_script_with_theme(
                            &init_prompt,
                            Some(init_accents),
                        );
                    })
                    .detach();
                let _ = weak_view.update(cx, |view, cx| {
                    view.hydrate_restored_agent_titles(cx);
                    if auto_check_updates {
                        view.schedule_startup_update_check(cx);
                    }
                });
            });
        }
        if let Some(cmd) = initial_command {
            view.handle_incoming_shell_command(cmd, window, cx);
        }
        view
    }

    /// Hydrates sidebar titles for restored inactive Agent tabs that still carry a generic
    /// placeholder like `"OMP Agent"` by looking up their persisted session summary on disk
    /// without spawning their agent subprocesses.
    fn hydrate_restored_agent_titles(&mut self, cx: &mut Context<Self>) {
        let candidates: Vec<(PaneId, AgentKind, String)> = self
            .workspace
            .tabs
            .iter()
            .filter_map(|tab| {
                // Respect any non-generic user-defined custom tab name.
                if let Some(custom) = tab.custom_title.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    && !is_generic_agent_title(custom)
                {
                    return None;
                }
                let info = tab.panes.get(&tab.focused_pane)?;
                if let PaneKind::Agent {
                    agent,
                    session_id: Some(sid),
                } = &info.kind
                {
                    let needs_title = info
                        .title
                        .as_deref()
                        .is_none_or(|t| t.trim().is_empty() || is_generic_agent_title(t));
                    if needs_title && !sid.trim().is_empty() {
                        return Some((info.id, *agent, sid.clone()));
                    }
                }
                None
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        self._title_hydrate_task = Some(cx.spawn(async move |this, cx| {
            let resolved: Vec<(PaneId, String)> = cx
                .background_executor()
                .spawn(async move {
                    candidates
                        .into_iter()
                        .filter_map(|(pid, agent, sid)| {
                            lookup_agent_session_title(agent, &sid).map(|title| (pid, title))
                        })
                        .collect()
                })
                .await;
            if resolved.is_empty() {
                return;
            }
            let _ = this.update(cx, |shell, cx| {
                let mut any = false;
                for (pid, title) in resolved {
                    if shell.workspace.update_agent_session_title(pid, Some(title)) {
                        any = true;
                    }
                }
                if any {
                    shell.schedule_session_save(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub fn schedule_session_save(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("GPUI_KIT_DRIVER").is_some()
            || !cx.global::<AppThemeState>().settings.restore_session_on_launch
        {
            return;
        }
        self._session_save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let _ = this.update(cx, |v, cx| {
                if !cx.global::<AppThemeState>().settings.restore_session_on_launch {
                    return;
                }
                if let Some(path) = default_session_path() {
                    let _ = save_session(&path, &v.workspace);
                }
            });
        }));
    }

    fn schedule_startup_update_check(&mut self, cx: &mut Context<Self>) {
        self._update_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |v, cx| {
                v.check_for_updates(false, cx);
            });
        }));
    }

    pub fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Installing(_)
        ) {
            return;
        }
        if manual {
            self.update_state = UpdateState::Checking;
            cx.notify();
        }
        self._update_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { check_for_update(CURRENT_VERSION) })
                .await;
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(Some(info)) => {
                        let ver = info.version.clone();
                        v.update_state = UpdateState::Available(info);
                        v.show_toast(format!("Update v{ver} available"), cx);
                    }
                    Ok(None) => {
                        v.update_state = UpdateState::UpToDate;
                        if manual {
                            v.show_toast(format!("TermEmu v{CURRENT_VERSION} is up to date"), cx);
                        }
                    }
                    Err(err) => {
                        if manual {
                            let msg = err.to_string();
                            v.update_state = UpdateState::Failed(msg.clone());
                            v.show_toast("Update check failed".into(), cx);
                        } else {
                            v.update_state = UpdateState::Idle;
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn install_available_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(release) = self.update_state.clone() else {
            return;
        };
        let version = release.version.clone();
        self.update_state = UpdateState::Installing(version.clone());
        cx.notify();
        self._update_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { download_and_install_update(&release) })
                .await;
            let _ = this.update(cx, |v, cx| {
                match result {
                    Ok(app_path) => {
                        v.update_state = UpdateState::ReadyToRelaunch {
                            version: version.clone(),
                            app_path,
                        };
                        v.show_toast(format!("Installed v{version} · Relaunch to apply"), cx);
                    }
                    Err(err) => {
                        v.update_state = UpdateState::Failed(err.to_string());
                        v.show_toast("Update install failed".into(), cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn relaunch_installed_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::ReadyToRelaunch { app_path, .. } = self.update_state.clone() else {
            return;
        };
        match schedule_relaunch(&app_path) {
            Ok(()) => cx.quit(),
            Err(err) => {
                self.update_state = UpdateState::Failed(err.to_string());
                self.show_toast("Could not relaunch automatically".into(), cx);
                cx.notify();
            }
        }
    }

    fn pane_title(&self, pane_id: PaneId) -> String {
        self.workspace
            .tabs
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .map(|p| p.display_name())
            .unwrap_or_else(|| "Shell".into())
    }

    fn pane_cwd(&self, pane_id: PaneId) -> PathBuf {
        self.workspace
            .tabs
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .map(|p| p.cwd.clone())
            .unwrap_or_else(|| self.files.root_dir.clone())
    }

    pub fn pane_kind(&self, pane_id: PaneId) -> PaneKind {
        self.workspace
            .tabs
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .map(|p| p.kind.clone())
            .unwrap_or(PaneKind::Terminal)
    }

    fn pane_activity(&self, pane_id: PaneId, cx: &App) -> AgentPaneActivity {
        self.agent_panes
            .get(&pane_id)
            .map(|ap| ap.read(cx).activity_state())
            .unwrap_or(AgentPaneActivity::Idle)
    }

    fn tab_activity(&self, pane_ids: &[PaneId], cx: &App) -> (AgentPaneActivity, usize) {
        aggregate_tab_activity(pane_ids.iter().map(|&pid| self.pane_activity(pid, cx)))
    }

    fn has_any_working_pane(&self, cx: &App) -> bool {
        self.agent_panes
            .values()
            .any(|ap| ap.read(cx).activity_state() == AgentPaneActivity::Working)
    }

    /// Drives a lightweight 20 Hz VantaUI-style 2.4s linear shimmer clock ONLY while the window
    /// is active and at least one agent pane is actively working (and `reduce_motion` is off).
    /// Automatically stops at 0 FPS as soon as all agents settle or the window loses focus.
    fn sync_sidebar_activity_clock(&mut self, cx: &mut Context<Self>) {
        if !self.window_active || cx.reduce_motion() || !self.has_any_working_pane(cx) {
            self._sidebar_activity_task = None;
            return;
        }
        if self._sidebar_activity_task.is_some() {
            return;
        }
        self._sidebar_activity_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let keep_going = this
                    .update(cx, |shell, cx| {
                        if !shell.window_active
                            || cx.reduce_motion()
                            || !shell.has_any_working_pane(cx)
                        {
                            shell._sidebar_activity_task = None;
                            return false;
                        }
                        // Exact 2.4s linear infinite sweep matching VantaUI `agent-web-search-shimmer`.
                        shell.sidebar_anim_phase =
                            (shell.sidebar_anim_phase + (0.05 / 2.4)) % 1.0;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn ensure_preview_spawned(
        &mut self,
        pane_id: PaneId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FilePreviewPaneView> {
        if let Some(existing) = self.preview_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity = cx.new(|cx| FilePreviewPaneView::new(pane_id, path, window, cx));
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &FilePreviewEvent, window, cx| match ev {
            FilePreviewEvent::Focused(pid) => {
                if this.workspace.focus_pane(*pid) {
                    cx.notify();
                }
            }
            FilePreviewEvent::Saved { filename, .. } => {
                this.refresh_files_panel(cx);
                this.show_toast(format!("Saved {filename}"), cx);
            }
            FilePreviewEvent::SaveError { message } => {
                this.show_toast(message.clone(), cx);
            }
            FilePreviewEvent::CloseRequested(pid) => {
                this.close_pane_by_id(*pid, window, cx);
            }
            FilePreviewEvent::CycleKeymap => {
                let next = cx.global::<AppThemeState>().settings.editor_keymap.next();
                this.mutate_settings(|s| s.editor_keymap = next, cx);
                this.show_toast(format!("Editor bindings: {}", next.label()), cx);
            }
            FilePreviewEvent::OpenPath(path) => {
                if path.is_file() || path.is_dir() {
                    this.open_file_in_viewer(path.clone(), window, cx);
                }
            }
            FilePreviewEvent::PathChanged { pane_id, path } => {
                this.workspace.update_file_preview_path(*pane_id, path.clone());
                this.schedule_session_save(cx);
                cx.notify();
            }
        });
        self.preview_subs.insert(pane_id, sub);
        self.preview_panes.insert(pane_id, entity.clone());
        entity
    }

    fn ensure_usage_spawned(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<UsageInsightsView> {
        if let Some(existing) = self.usage_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity = cx.new(UsageInsightsView::new);
        let sub = cx.subscribe_in(
            &entity,
            window,
            move |this, _, ev: &UsageInsightsEvent, window, cx| match ev {
                UsageInsightsEvent::Close => {
                    this.close_pane_by_id(pane_id, window, cx);
                }
                UsageInsightsEvent::OpenOmpAgent => {
                    this.open_omp_agent(window, cx);
                }
            },
        );
        self.usage_subs.insert(pane_id, sub);
        self.usage_panes.insert(pane_id, entity.clone());
        entity
    }

    fn ensure_automations_spawned(
        &mut self,
        pane_id: PaneId,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<AutomationsPaneView> {
        if let Some(existing) = self.automations_panes.get(&pane_id) {
            return existing.clone();
        }
        let runtime = Arc::clone(&self.automation_runtime);
        let entity = cx.new(|cx| AutomationsPaneView::new(pane_id, cwd, runtime, window, cx));
        let sub = cx.subscribe_in(
            &entity,
            window,
            move |this, _, ev: &AutomationsPaneEvent, window, cx| match ev {
                AutomationsPaneEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        cx.notify();
                    }
                }
                AutomationsPaneEvent::Close => {
                    this.close_pane_by_id(pane_id, window, cx);
                }
                AutomationsPaneEvent::OpenOmpSession { session_id, cwd } => {
                    this.open_agent_acp_pane_in_dir(Some(session_id.clone()), cwd.clone(), window, cx);
                }
                AutomationsPaneEvent::Toast(msg) => {
                    this.show_toast(msg.clone(), cx);
                }
            },
        );
        self.automations_subs.insert(pane_id, sub);
        self.automations_panes.insert(pane_id, entity.clone());
        entity
    }

    fn open_agent_acp_pane_in_dir(
        &mut self,
        session_id: Option<String>,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_cwd = if cwd.is_dir() {
            cwd
        } else {
            self.workspace.focused_cwd()
        };
        let preferred_agent = if session_id.is_some()
            && resolve_agent_binary(
                AgentKind::Emu,
                cx.global::<AppThemeState>()
                    .settings
                    .agent_emu_binary
                    .as_deref(),
            )
            .is_some()
        {
            AgentKind::Emu
        } else {
            cx.global::<AppThemeState>().settings.agent_default_kind
        };
        let (_tid, new_id) = self.workspace.create_tab(target_cwd.clone());
        if let Some((converted, agent_cwd)) = self
            .workspace
            .convert_pane_to_agent(new_id, preferred_agent, session_id.clone())
        {
            self.ensure_agent_spawned(
                converted,
                preferred_agent,
                agent_cwd,
                session_id,
                false,
                None,
                window,
                cx,
            );
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_agent_spawned(
        &mut self,
        pane_id: PaneId,
        agent: AgentKind,
        cwd: PathBuf,
        session_id: Option<String>,
        continue_latest: bool,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<AgentPaneView> {
        if let Some(existing) = self.agent_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity = cx.new(|cx| {
            AgentPaneView::new(
                pane_id,
                agent,
                cwd,
                session_id,
                continue_latest,
                initial_prompt,
                window,
                cx,
            )
        });
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &AgentPaneEvent, window, cx| {
            match ev {
                AgentPaneEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        this.notifications.mark_pane_read(*pid);
                        cx.notify();
                    }
                }
                AgentPaneEvent::ContextMenu { pane_id, position } => {
                    this.open_pane_context_menu(*pane_id, *position, cx);
                }
                AgentPaneEvent::OpenHistoryInSplit {
                    agent,
                    cwd,
                    session_id,
                } => {
                    this.open_agent_in_split(
                        *agent,
                        cwd.clone(),
                        Some(session_id.clone()),
                        SplitAxis::Horizontal,
                        window,
                        cx,
                    );
                }
                AgentPaneEvent::ReturnToTerminal { pane_id } => {
                    this.return_agent_pane_to_terminal(*pane_id, window, cx);
                }
                AgentPaneEvent::SwitchToCli {
                    pane_id,
                    agent,
                    session_id,
                } => {
                    this.switch_agent_pane_to_cli(*pane_id, *agent, session_id.clone(), window, cx);
                }
                AgentPaneEvent::AgentChanged { pane_id, agent } => {
                    this.workspace.update_agent_kind(*pane_id, *agent);
                    this.schedule_session_save(cx);
                    this.show_toast(
                        format!("Switched pane to {}", agent.display_name()),
                        cx,
                    );
                    cx.notify();
                }
                AgentPaneEvent::SetAgentInterface(mode) => {
                    let m = *mode;
                    this.mutate_settings(|s| s.agent_interface_mode = m, cx);
                    this.show_toast(format!("Agent interface: {}", m.label()), cx);
                }
                AgentPaneEvent::SessionIdChanged {
                    pane_id,
                    session_id,
                } => {
                    this.workspace
                        .update_agent_session_id(*pane_id, session_id.clone());
                    this.schedule_session_save(cx);
                }
                AgentPaneEvent::TitleChanged { pane_id, title } => {
                    if this
                        .workspace
                        .update_agent_session_title(*pane_id, title.clone())
                    {
                        this.schedule_session_save(cx);
                        cx.notify();
                    }
                }
                AgentPaneEvent::ActivityChanged => {
                    this.sync_sidebar_activity_clock(cx);
                    this.sync_menubar_status(cx);
                    cx.notify();
                }
                AgentPaneEvent::OpenFile { path } => {
                    if path.is_file() || path.is_dir() {
                        this.open_file_in_viewer(path.clone(), window, cx);
                    }
                }
                AgentPaneEvent::OpenFileAtLine { path, line } => {
                    if path.is_file() {
                        this.open_file_at_line_in_viewer(path.clone(), *line, window, cx);
                    } else if path.is_dir() {
                        this.open_file_in_viewer(path.clone(), window, cx);
                    }
                }
                AgentPaneEvent::OpenAgentSettings => {
                    this.open_agent_settings(window, cx);
                }
                AgentPaneEvent::RunInTerminal { command } => {
                    this.run_command_in_terminal(command.clone(), window, cx);
                }
                AgentPaneEvent::Alert {
                    pane_id,
                    agent,
                    alert,
                } => {
                    let kind = if alert.needs_input {
                        NotificationKind::NeedsInput
                    } else {
                        NotificationKind::Completed
                    };
                    let cwd = Some(this.pane_cwd(*pane_id).to_string_lossy().into_owned());
                    this.ingest_notification(
                        Some(*pane_id),
                        None,
                        Some(agent.display_name().to_string()),
                        kind,
                        NotificationOrigin::AgentHook,
                        alert.title.clone(),
                        alert.body.clone(),
                        cwd,
                        false,
                        window,
                        cx,
                    );
                }
                AgentPaneEvent::ToggleMcpServer { name, enabled } => {
                    let key = name.trim().to_ascii_lowercase();
                    let enabled_v = *enabled;
                    let raw_name = name.clone();
                    this.mutate_settings(
                        move |s| {
                            for custom in &mut s.agent_custom_mcp_servers {
                                if custom.name.eq_ignore_ascii_case(&raw_name) {
                                    custom.enabled = enabled_v;
                                }
                            }
                            s.agent_disabled_mcp_servers
                                .retain(|d| d.trim().to_ascii_lowercase() != key);
                            s.agent_enabled_mcp_servers
                                .retain(|e| e.trim().to_ascii_lowercase() != key);
                            if enabled_v {
                                s.agent_enabled_mcp_servers.push(key);
                            } else {
                                s.agent_disabled_mcp_servers.push(key);
                            }
                        },
                        cx,
                    );
                    let live: Vec<Entity<AgentPaneView>> =
                        this.agent_panes.values().cloned().collect();
                    for ap in live {
                        ap.update(cx, |v, cx| v.sync_mcp_servers_from_settings(false, cx));
                    }
                }
                AgentPaneEvent::AddCustomMcpServer(entry) => {
                    let entry_clone = entry.clone();
                    this.mutate_settings(
                        move |s| {
                            s.agent_custom_mcp_servers
                                .retain(|e| !e.name.eq_ignore_ascii_case(&entry_clone.name));
                            s.agent_disabled_mcp_servers
                                .retain(|d| !d.eq_ignore_ascii_case(&entry_clone.name));
                            s.agent_custom_mcp_servers.push(entry_clone);
                        },
                        cx,
                    );
                    let live: Vec<Entity<AgentPaneView>> =
                        this.agent_panes.values().cloned().collect();
                    for ap in live {
                        ap.update(cx, |v, cx| v.sync_mcp_servers_from_settings(true, cx));
                    }
                    this.show_toast(format!("Added MCP server {}", entry.name), cx);
                }
                AgentPaneEvent::RemoveCustomMcpServer { name } => {
                    let target = name.clone();
                    this.mutate_settings(
                        move |s| {
                            s.agent_custom_mcp_servers
                                .retain(|e| !e.name.eq_ignore_ascii_case(&target));
                            s.agent_disabled_mcp_servers
                                .retain(|d| !d.eq_ignore_ascii_case(&target));
                        },
                        cx,
                    );
                    let live: Vec<Entity<AgentPaneView>> =
                        this.agent_panes.values().cloned().collect();
                    for ap in live {
                        ap.update(cx, |v, cx| v.sync_mcp_servers_from_settings(true, cx));
                    }
                    this.show_toast(format!("Removed MCP server {name}"), cx);
                }
                AgentPaneEvent::UpdateSandboxPolicy {
                    permission_mode,
                    sandbox_mode,
                    network_access,
                } => {
                    let perm = *permission_mode;
                    let sb = *sandbox_mode;
                    let net = *network_access;
                    this.mutate_settings(
                        move |s| {
                            s.agent_permission_mode = perm;
                            s.agent_sandbox_mode = sb;
                            s.agent_sandbox_network_access = net;
                        },
                        cx,
                    );
                }
                AgentPaneEvent::OpenBrowser { url, pip } => {
                    let target = url.clone().unwrap_or_default();
                    let placement = if *pip {
                        BrowserPlacement::Pip
                    } else {
                        BrowserPlacement::Pane
                    };
                    this.open_browser_pane(target, placement, window, cx);
                }
                AgentPaneEvent::OpenSecretsVault => {
                    this.open_secrets_vault_pane(window, cx);
                }
                AgentPaneEvent::OpenMemory => {
                    this.open_memory_pane(window, cx);
                }
                AgentPaneEvent::SpawnBtwThread {
                    agent,
                    cwd,
                    title,
                    forked_context,
                    forked_turns,
                    initial_prompt,
                } => {
                    this.spawn_btw_pip_thread(
                        *agent,
                        cwd.clone(),
                        title.clone(),
                        forked_context.clone(),
                        *forked_turns,
                        initial_prompt.clone(),
                        window,
                        cx,
                    );
                }
                AgentPaneEvent::OpenDiffReview {
                    repo_root,
                    focus_path,
                    agent_review,
                    agent_pane_id,
                } => {
                    let mode = if *agent_review {
                        DiffReviewMode::AgentReview {
                            agent_pane_id: *agent_pane_id,
                        }
                    } else {
                        DiffReviewMode::Git(GitDiffScope::WorkingTree)
                    };
                    this.open_diff_review_pane(
                        repo_root.clone(),
                        focus_path.clone(),
                        mode,
                        Some(*agent_pane_id),
                        window,
                        cx,
                    );
                }
                AgentPaneEvent::SpawnHandoffThread {
                    target_agent,
                    cwd,
                    title,
                    draft_prompt,
                } => {
                    this.open_agent_in_new_tab(
                        *target_agent,
                        cwd.clone(),
                        title.clone(),
                        Some(draft_prompt.clone()),
                        window,
                        cx,
                    );
                }
                AgentPaneEvent::CheckpointsChanged { pane_id } => {
                    let repo_hint = this.pane_cwd(*pane_id);
                    this.refresh_diff_review_panes_for_repo(Some(repo_hint.as_path()), cx);
                    this.git_panel.update(cx, |g, cx| g.refresh(cx));
                    cx.notify();
                }
                AgentPaneEvent::ApplySettings(next) => {
                    let next = (**next).clone();
                    this.mutate_settings(|s| *s = next, cx);
                    let synced = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls
                        .sync_from_settings(&synced, window, cx);
                }
            }
        });
        self.agent_subs.insert(pane_id, sub);
        self.agent_panes.insert(pane_id, entity.clone());
        entity
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_diff_review_spawned(
        &mut self,
        pane_id: PaneId,
        repo_root: PathBuf,
        mode: DiffReviewMode,
        focus_path: Option<String>,
        agent_pane_id: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffReviewPaneView> {
        if let Some(existing) = self.diff_review_panes.get(&pane_id) {
            return existing.clone();
        }
        let agent_session = agent_pane_id
            .or_else(|| self.active_agent_pane_id())
            .and_then(|aid| self.agent_panes.get(&aid))
            .and_then(|ap| ap.read(cx).checkpoint_handle());
        let settings = cx.global::<AppThemeState>().settings.clone();
        let entity = cx.new(|cx| {
            DiffReviewPaneView::new(
                pane_id,
                repo_root,
                mode,
                focus_path,
                agent_session,
                settings,
                window,
                cx,
            )
        });
        let sub = cx.subscribe_in(&entity, window, |this, _pane, ev, window, cx| match ev {
            DiffReviewEvent::Focused(pid) => {
                this.workspace.focus_pane(*pid);
                this.sync_files_root_to_active_pane(cx);
                cx.notify();
            }
            DiffReviewEvent::OpenFile { path } => {
                this.open_file_in_viewer(path.clone(), window, cx);
            }
            DiffReviewEvent::SendReviewComments {
                agent_pane_id,
                prompt,
            } => {
                let target = agent_pane_id.or_else(|| this.active_agent_pane_id());
                if let Some(aid) = target
                    && let Some(ap) = this.agent_panes.get(&aid).cloned()
                {
                    this.workspace.focus_pane(aid);
                    ap.update(cx, |v, cx| v.set_composer_draft(prompt.clone(), window, cx));
                    this.focus_active_pane(window, cx);
                    this.show_toast(
                        "Loaded diff review comments into Agent composer".to_string(),
                        cx,
                    );
                    cx.notify();
                } else {
                    let agent = cx.global::<AppThemeState>().settings.agent_default_kind;
                    let cwd = this.workspace.focused_cwd();
                    this.open_agent_in_new_tab(
                        agent,
                        cwd,
                        "Diff Review".to_string(),
                        Some(prompt.clone()),
                        window,
                        cx,
                    );
                }
            }
            DiffReviewEvent::GitChanged { repo_root } => {
                let _ = repo_root;
                this.git_panel.update(cx, |g, cx| g.refresh(cx));
                this.refresh_files_panel(cx);
                cx.notify();
            }
            DiffReviewEvent::AgentCheckpointsChanged { agent_pane_id } => {
                let _ = agent_pane_id;
                this.git_panel.update(cx, |g, cx| g.refresh(cx));
                this.refresh_files_panel(cx);
                cx.notify();
            }
        });
        self.diff_review_subs.insert(pane_id, sub);
        self.diff_review_panes.insert(pane_id, entity.clone());
        entity
    }

    fn refresh_all_diff_review_panes(&mut self, cx: &mut Context<Self>) {
        self.refresh_diff_review_panes_for_repo(None, cx);
    }

    fn refresh_diff_review_panes_for_repo(
        &mut self,
        repo_hint: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        let resolved_hint = repo_hint.map(|p| git_repo_root(p).unwrap_or_else(|| p.to_path_buf()));
        for pane in self.diff_review_panes.values() {
            let matches = match &resolved_hint {
                Some(hint) => pane.read(cx).repo_root == *hint,
                None => true,
            };
            if matches {
                pane.update(cx, |v, cx| v.refresh(cx));
            }
        }
    }

    fn active_agent_pane_id(&self) -> Option<PaneId> {
        let tab = self.workspace.active_tab()?;
        if let Some(info) = tab.panes.get(&tab.focused_pane) {
            match info.kind {
                PaneKind::Agent { .. } => return Some(tab.focused_pane),
                PaneKind::DiffReview {
                    agent_pane_id: Some(aid),
                    ..
                } if tab.panes.contains_key(&aid) => return Some(aid),
                _ => {}
            }
        }
        tab.root.pane_ids().into_iter().find(|pid| {
            tab.panes
                .get(pid)
                .is_some_and(|i| matches!(i.kind, PaneKind::Agent { .. }))
        })
    }

    fn open_diff_review_pane(
        &mut self,
        repo_root: PathBuf,
        focus_path: Option<String>,
        mode: DiffReviewMode,
        agent_pane_id: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;

        let resolved_root = git_repo_root(&repo_root).unwrap_or(repo_root);
        let linked_agent = agent_pane_id.or_else(|| self.active_agent_pane_id());
        let agent_session = linked_agent
            .and_then(|aid| self.agent_panes.get(&aid))
            .and_then(|ap| ap.read(cx).checkpoint_handle());

        if let Some(pid) = self.workspace.open_diff_review_pane(
            SplitAxis::Horizontal,
            resolved_root.clone(),
            focus_path.clone(),
            linked_agent,
        ) {
            if let Some(existing) = self.diff_review_panes.get(&pid).cloned() {
                existing.update(cx, |v, cx| {
                    v.set_mode_and_focus(
                        resolved_root,
                        mode,
                        focus_path,
                        agent_session,
                        window,
                        cx,
                    );
                });
            } else {
                self.ensure_diff_review_spawned(
                    pid,
                    resolved_root,
                    mode,
                    focus_path,
                    linked_agent,
                    window,
                    cx,
                );
            }
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    fn open_agent_in_new_tab(
        &mut self,
        agent: AgentKind,
        cwd: PathBuf,
        title: String,
        draft_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dock_plus_menu(cx);
        let (tid, pid) = self.workspace.create_tab(cwd.clone());
        if let Some(tab) = self.workspace.tabs.iter_mut().find(|t| t.id == tid) {
            tab.custom_title = Some(title);
            if let Some(info) = tab.panes.get_mut(&pid) {
                info.kind = PaneKind::Agent {
                    agent,
                    session_id: None,
                };
                info.cwd = cwd.clone();
                info.title = Some(agent.display_name().to_string());
            }
        }
        let ent = self.ensure_agent_spawned(pid, agent, cwd, None, false, None, window, cx);
        if let Some(draft) = draft_prompt {
            ent.update(cx, |v, cx| v.set_composer_draft(draft, window, cx));
        }
        self.notify_active_tab_agents(cx);
        self.sync_files_root_to_active_pane(cx);
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    // ── Built-in Browser, Secrets Vault, Shared Memory & Floating PiP Windows ──

    fn ensure_browser_spawned(
        &mut self,
        pane_id: PaneId,
        url: String,
        is_pip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPaneView> {
        if let Some(existing) = self.browser_panes.get(&pane_id) {
            existing.update(cx, |v, cx| v.set_pip_mode(is_pip, cx));
            return existing.clone();
        }
        let entity = cx.new(|cx| BrowserPaneView::new(pane_id, url, is_pip, window, cx));
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &BrowserPaneEvent, window, cx| {
            match ev {
                BrowserPaneEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        cx.notify();
                    }
                }
                BrowserPaneEvent::MetaChanged {
                    pane_id,
                    url,
                    title,
                } => {
                    this.workspace.update_browser_pane_meta(
                        *pane_id,
                        Some(url.clone()),
                        Some(title.clone()),
                    );
                    if let Some(pip) = &mut this.pip_pane
                        && pip.pane_id == *pane_id
                    {
                        pip.info.title = Some(title.clone());
                        pip.info.kind = PaneKind::Browser { url: url.clone() };
                    }
                    cx.notify();
                }
                BrowserPaneEvent::TogglePip(pid) => {
                    if this.pip_pane.as_ref().is_some_and(|p| p.pane_id == *pid) {
                        this.dock_pip_to_split(window, cx);
                    } else {
                        this.pop_out_pane_to_pip(*pid, window, cx);
                    }
                }
            }
        });
        self.browser_subs.insert(pane_id, sub);
        self.browser_panes.insert(pane_id, entity.clone());
        // Immediately enforce native WKWebView visibility so spawning a browser pane
        // inside a background/inactive tab never bleeds onto the currently viewed tab.
        self.sync_browser_webview_visibility(cx);
        entity
    }

    fn ensure_secrets_spawned(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SecretsVaultView> {
        if let Some(existing) = self.secrets_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity = cx.new(|cx| SecretsVaultView::new(pane_id, window, cx));
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &SecretsVaultEvent, window, cx| {
            match ev {
                SecretsVaultEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        cx.notify();
                    }
                }
                SecretsVaultEvent::Toast(msg) => {
                    for ap in this.agent_panes.values() {
                        ap.read(cx).hot_reload_auth_if_supported();
                    }
                    this.show_toast(msg.clone(), cx);
                }
                SecretsVaultEvent::OpenAndFillInBrowser {
                    url,
                    username,
                    password,
                } => {
                    let bid = this.open_browser_pane(url.clone(), BrowserPlacement::Pip, window, cx);
                    if let Some(b_ent) = this.browser_panes.get(&bid).cloned() {
                        let u = username.clone();
                        let p = password.clone();
                        cx.spawn(async move |_, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(1200))
                                .await;
                            let _ = b_ent.update(cx, |v, cx| v.autofill_credentials(&u, &p, cx));
                        })
                        .detach();
                    }
                    this.show_toast("Opened in PiP Browser & autofilled".into(), cx);
                }
            }
        });
        self.secrets_subs.insert(pane_id, sub);
        self.secrets_panes.insert(pane_id, entity.clone());
        entity
    }

    fn ensure_memory_spawned(
        &mut self,
        pane_id: PaneId,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MemoryPaneView> {
        if let Some(existing) = self.memory_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity = cx.new(|cx| MemoryPaneView::new(pane_id, cwd, window, cx));
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &MemoryPaneEvent, _, cx| {
            match ev {
                MemoryPaneEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        cx.notify();
                    }
                }
                MemoryPaneEvent::Toast(msg) => this.show_toast(msg.clone(), cx),
            }
        });
        self.memory_subs.insert(pane_id, sub);
        self.memory_panes.insert(pane_id, entity.clone());
        entity
    }

    pub fn open_browser_pane(
        &mut self,
        raw_url: String,
        placement: BrowserPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        self.open_browser_pane_for_caller(raw_url, placement, None, None, window, cx)
    }

    fn open_browser_pane_for_caller(
        &mut self,
        raw_url: String,
        placement: BrowserPlacement,
        caller_tab_id: Option<TabId>,
        caller_pane_id: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let is_background_tab = caller_tab_id
            .is_some_and(|tid| tid != self.workspace.active_tab_id)
            || caller_pane_id.is_some_and(|pid| {
                self.workspace
                    .find_tab_for_pane(pid)
                    .is_some_and(|tid| tid != self.workspace.active_tab_id)
            });
        if !is_background_tab {
            self.dock_plus_menu_open = false;
            self.pane_menu = None;
            self.tab_menu = None;
            self.overlay = ActiveOverlay::None;
        }

        let url = normalize_browser_url(&raw_url);
        if placement == BrowserPlacement::Pip {
            // Reuse existing PiP browser if already floating
            if let Some(pip) = &mut self.pip_pane
                && matches!(pip.info.kind, PaneKind::Browser { .. })
            {
                let pid = pip.pane_id;
                pip.minimized = false;
                pip.info.kind = PaneKind::Browser { url: url.clone() };
                if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                    ent.update(cx, |v, cx| v.navigate(&url, window, cx));
                }
                cx.notify();
                return pid;
            }
            if self.pip_pane.is_some() {
                self.dock_pip_to_split(window, cx);
            }
            let pid = PaneId::new();
            let cwd = self.workspace.focused_cwd();
            self.ensure_browser_spawned(pid, url.clone(), true, window, cx);
            self.pip_pane = Some(PipPaneState {
                pane_id: pid,
                info: PaneInfo {
                    id: pid,
                    cwd,
                    title: None,
                    kind: PaneKind::Browser { url },
                },
                corner: PipCorner::BottomRight,
                width: 480.0,
                height: 330.0,
                minimized: false,
            });
            self.sync_browser_webview_visibility(cx);
            cx.notify();
            return pid;
        }

        if let Some((opened_tab, pid)) = self.workspace.open_browser_pane_in_tab(
            caller_tab_id,
            caller_pane_id,
            url.clone(),
            SplitAxis::Horizontal,
        ) {
            self.ensure_browser_spawned(pid, url, false, window, cx);
            if opened_tab == self.workspace.active_tab_id {
                self.focus_active_pane(window, cx);
            }
            self.sync_browser_webview_visibility(cx);
            self.schedule_session_save(cx);
            cx.notify();
            pid
        } else {
            PaneId::new()
        }
    }

    pub fn open_secrets_vault_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;

        for tab in &self.workspace.tabs {
            if let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::SecretsVault))
            {
                let tid = tab.id;
                self.workspace.select_tab(tid);
                self.workspace.focus_pane(pid);
                self.ensure_secrets_spawned(pid, window, cx);
                self.focus_active_pane(window, cx);
                cx.notify();
                return;
            }
        }
        if let Some(tab) = self.workspace.active_tab_mut() {
            let cwd = tab.focused_cwd();
            let pid = PaneId::new();
            if tab.root.split_pane(tab.focused_pane, SplitAxis::Horizontal, pid) {
                tab.panes.insert(
                    pid,
                    PaneInfo {
                        id: pid,
                        cwd,
                        title: Some("Secrets Vault".to_string()),
                        kind: PaneKind::SecretsVault,
                    },
                );
                tab.focused_pane = pid;
                tab.maximized_pane = None;
                self.ensure_secrets_spawned(pid, window, cx);
                self.focus_active_pane(window, cx);
                self.schedule_session_save(cx);
                cx.notify();
            }
        }
    }

    pub fn toggle_secrets_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.active_tab().and_then(|t| {
            t.panes
                .iter()
                .find(|(_, i)| matches!(i.kind, PaneKind::SecretsVault))
                .map(|(&id, _)| id)
        }) {
            self.close_pane_by_id(pid, window, cx);
        } else {
            self.open_secrets_vault_pane(window, cx);
        }
    }

    pub fn open_memory_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;

        for tab in &self.workspace.tabs {
            if let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Memory))
            {
                let tid = tab.id;
                let cwd = self.pane_cwd(pid);
                self.workspace.select_tab(tid);
                self.workspace.focus_pane(pid);
                let ent = self.ensure_memory_spawned(pid, cwd, window, cx);
                ent.update(cx, |v, cx| v.reload(window, cx));
                self.focus_active_pane(window, cx);
                cx.notify();
                return;
            }
        }
        if let Some(tab) = self.workspace.active_tab_mut() {
            let cwd = tab.focused_cwd();
            let pid = PaneId::new();
            if tab.root.split_pane(tab.focused_pane, SplitAxis::Horizontal, pid) {
                tab.panes.insert(
                    pid,
                    PaneInfo {
                        id: pid,
                        cwd: cwd.clone(),
                        title: Some("Shared Memory".to_string()),
                        kind: PaneKind::Memory,
                    },
                );
                tab.focused_pane = pid;
                tab.maximized_pane = None;
                self.ensure_memory_spawned(pid, cwd, window, cx);
                self.focus_active_pane(window, cx);
                self.schedule_session_save(cx);
                cx.notify();
            }
        }
    }

    pub fn toggle_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.active_tab().and_then(|t| {
            t.panes
                .iter()
                .find(|(_, i)| matches!(i.kind, PaneKind::Memory))
                .map(|(&id, _)| id)
        }) {
            self.close_pane_by_id(pid, window, cx);
        } else {
            self.open_memory_pane(window, cx);
        }
    }

    /// Pops any pane out of the split layout into a floating Picture-in-Picture overlay window
    /// anchored in the bottom-right corner (YouTube miniplayer style).
    pub fn pop_out_pane_to_pip(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pip_pane.as_ref().is_some_and(|p| p.pane_id == pane_id) {
            if let Some(p) = &mut self.pip_pane {
                p.minimized = false;
            }
            cx.notify();
            return;
        }
        if self.pip_pane.is_some() {
            self.dock_pip_to_split(window, cx);
        }
        let Some((info, replacement_term)) = self.workspace.extract_pane_for_pip(pane_id) else {
            return;
        };
        if let Some(rep_id) = replacement_term {
            self.ensure_pane_spawned(rep_id, window, cx);
        }
        if let Some(b_ent) = self.browser_panes.get(&pane_id) {
            b_ent.update(cx, |v, cx| v.set_pip_mode(true, cx));
        }
        let (default_w, default_h) = match info.kind {
            PaneKind::Agent { .. } => (460.0, 400.0),
            PaneKind::Browser { .. } => (480.0, 330.0),
            _ => (450.0, 310.0),
        };
        self.pip_pane = Some(PipPaneState {
            pane_id,
            info,
            corner: PipCorner::BottomRight,
            width: default_w,
            height: default_h,
            minimized: false,
        });
        self.schedule_session_save(cx);
        cx.notify();
    }

    pub fn dock_pip_to_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pip) = self.pip_pane.take() else {
            return;
        };
        if let Some(b_ent) = self.browser_panes.get(&pip.pane_id) {
            b_ent.update(cx, |v, cx| v.set_pip_mode(false, cx));
        }
        let pid = pip.pane_id;
        self.workspace.dock_pip_pane(pip.info, SplitAxis::Horizontal);
        self.workspace.focus_pane(pid);
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    pub fn close_pip_pane(&mut self, cx: &mut Context<Self>) {
        let Some(pip) = self.pip_pane.take() else {
            return;
        };
        let pid = pip.pane_id;
        self.panes.remove(&pid);
        self.pane_subs.remove(&pid);
        self.preview_panes.remove(&pid);
        self.preview_subs.remove(&pid);
        self.agent_panes.remove(&pid);
        self.agent_subs.remove(&pid);
        self.usage_panes.remove(&pid);
        self.usage_subs.remove(&pid);
        self.automations_panes.remove(&pid);
        self.automations_subs.remove(&pid);
        self.browser_panes.remove(&pid);
        self.browser_subs.remove(&pid);
        self.secrets_panes.remove(&pid);
        self.secrets_subs.remove(&pid);
        self.memory_panes.remove(&pid);
        self.memory_subs.remove(&pid);
        self.diff_review_panes.remove(&pid);
        self.diff_review_subs.remove(&pid);
        cx.notify();
    }

    /// Starts a `/btw` forked-context floating Agent thread in a bottom-right PiP overlay window.
    #[allow(clippy::too_many_arguments)]
    fn spawn_btw_pip_thread(
        &mut self,
        agent: AgentKind,
        cwd: PathBuf,
        title: String,
        forked_context: String,
        forked_turns: usize,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pip_pane.is_some() {
            self.dock_pip_to_split(window, cx);
        }
        let pid = PaneId::new();
        let combined_initial = initial_prompt.map(|q| format!("{forked_context}\n\n{q}"));
        let entity = self.ensure_agent_spawned(
            pid,
            agent,
            cwd.clone(),
            None,
            false,
            combined_initial.clone(),
            window,
            cx,
        );
        if combined_initial.is_none() {
            entity.update(cx, |v, cx| v.set_forked_context(forked_context, forked_turns, cx));
        }
        let focus = entity.read(cx).focus_handle(cx);
        window.focus(&focus, cx);

        self.pip_pane = Some(PipPaneState {
            pane_id: pid,
            info: PaneInfo {
                id: pid,
                cwd,
                title: Some(title),
                kind: PaneKind::Agent {
                    agent,
                    session_id: None,
                },
            },
            corner: PipCorner::BottomRight,
            width: 470.0,
            height: 410.0,
            minimized: false,
        });
        cx.notify();
    }

    fn resolve_browser_caller_context(
        &self,
        caller_pane_id: Option<&str>,
        caller_tab_id: Option<&str>,
    ) -> (Option<TabId>, Option<PaneId>) {
        let pane_id = caller_pane_id
            .and_then(|raw| uuid::Uuid::parse_str(raw.trim()).ok())
            .map(PaneId);
        let tab_id = caller_tab_id
            .and_then(|raw| uuid::Uuid::parse_str(raw.trim()).ok())
            .map(TabId)
            .filter(|tid| self.workspace.tabs.iter().any(|t| t.id == *tid))
            .or_else(|| pane_id.and_then(|pid| self.workspace.find_tab_for_pane(pid)));
        (tab_id, pane_id)
    }

    /// Resolves the target browser pane for an IPC/MCP command.
    /// - If `requested_id` (`--pane-id`) is explicitly provided, it MUST match that exact pane
    ///   (lazily spawning it if it lives in an inactive/restored tab without switching tabs or
    ///   bleeding its WKWebView onto the active tab). It NEVER silently falls back to another tab.
    /// - If `requested_id` is omitted, prefers a browser pane in the calling agent's own tab
    ///   (`caller_tab_id`), then PiP, then the active tab, then any open browser pane.
    fn resolve_target_browser_pane(
        &mut self,
        requested_id: Option<&str>,
        caller_tab_id: Option<TabId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<PaneId>, String> {
        if let Some(raw) = requested_id.map(str::trim).filter(|s| !s.is_empty()) {
            let uuid = uuid::Uuid::parse_str(raw)
                .map_err(|_| format!("Invalid browser pane_id '{raw}'"))?;
            let pid = PaneId(uuid);
            if self.browser_panes.contains_key(&pid) {
                return Ok(Some(pid));
            }
            if let Some((_, url)) = self.workspace.find_browser_pane_url(pid) {
                self.ensure_browser_spawned(pid, url, false, window, cx);
                return Ok(Some(pid));
            }
            return Err(format!("Browser pane '{raw}' not found"));
        }

        if let Some(tid) = caller_tab_id
            && let Some((pid, url)) = self.workspace.find_browser_pane_in_tab(tid)
        {
            if !self.browser_panes.contains_key(&pid) {
                self.ensure_browser_spawned(pid, url, false, window, cx);
            }
            return Ok(Some(pid));
        }

        if let Some(pip) = &self.pip_pane
            && self.browser_panes.contains_key(&pip.pane_id)
        {
            return Ok(Some(pip.pane_id));
        }

        // If the command originated from a background tab that has no browser pane of its own
        // (and no PiP), do NOT silently hijack a browser pane belonging to the user's active tab.
        if caller_tab_id.is_some_and(|tid| tid != self.workspace.active_tab_id) {
            return Ok(None);
        }

        if let Some(tab) = self.workspace.active_tab()
            && let Some((&pid, _)) = tab
                .panes
                .iter()
                .find(|(id, _)| self.browser_panes.contains_key(id))
        {
            return Ok(Some(pid));
        }
        Ok(self.browser_panes.keys().next().copied())
    }

    fn resolve_ipc_cwd(&self, raw: Option<&str>, fallback: PathBuf) -> Result<PathBuf, String> {
        let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(fallback);
        };
        let expanded = if let Some(rest) = text.strip_prefix("~/") {
            dirs::home_dir()
                .map(|h| h.join(rest))
                .unwrap_or_else(|| PathBuf::from(text))
        } else if text == "~" {
            dirs::home_dir().unwrap_or_else(|| PathBuf::from(text))
        } else {
            let p = PathBuf::from(text);
            if p.is_relative() {
                fallback.join(p)
            } else {
                p
            }
        };
        if expanded.is_dir() {
            Ok(expanded)
        } else {
            Err(format!("Directory does not exist: {}", expanded.display()))
        }
    }

    fn resolve_ipc_agent_kind(raw: Option<&str>, default_kind: AgentKind) -> AgentKind {
        match raw
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("emu") => AgentKind::Emu,
            Some("omp") => AgentKind::Omp,
            Some("claude" | "claude-code" | "claudecode") => AgentKind::ClaudeCode,
            Some("antigravity" | "agy") => AgentKind::Antigravity,
            Some("codex") => AgentKind::Codex,
            Some("pi") => AgentKind::Pi,
            _ => default_kind,
        }
    }

    fn resolve_ipc_tab_id(&self, query: &str) -> Option<TabId> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if let Ok(uuid) = uuid::Uuid::parse_str(q) {
            let tid = TabId(uuid);
            if self.workspace.tabs.iter().any(|t| t.id == tid) {
                return Some(tid);
            }
        }
        if let Ok(idx) = q.parse::<usize>()
            && idx >= 1
            && let Some(tab) = self.workspace.tabs.get(idx - 1)
        {
            return Some(tab.id);
        }
        self.workspace
            .tabs
            .iter()
            .find(|t| t.display_title().eq_ignore_ascii_case(q))
            .map(|t| t.id)
    }

    fn create_tab_from_ipc_spec(
        &mut self,
        spec: CreateTabSpec,
        default_cwd: PathBuf,
        default_agent: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<serde_json::Value, String> {
        let cwd = self.resolve_ipc_cwd(spec.cwd.as_deref(), default_cwd)?;
        let is_terminal = spec
            .kind
            .as_deref()
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("terminal"));
        let agent = Self::resolve_ipc_agent_kind(spec.agent.as_deref(), default_agent);
        let pane_kind = if is_terminal {
            PaneKind::Terminal
        } else {
            PaneKind::Agent {
                agent,
                session_id: None,
            }
        };
        let focus = spec.focus.unwrap_or(false);
        let group = spec
            .group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(g) = &group {
            self.collapsed_tab_groups.remove(g);
        }
        let prompt = spec
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (tid, pid) = self.workspace.create_tab_configured(
            cwd.clone(),
            pane_kind.clone(),
            spec.title.clone(),
            group.clone(),
            spec.color_tag,
            focus,
        );
        // Spawn eagerly only when focusing or dispatching an initial prompt; otherwise keep
        // background tabs lazy so batch-creating dozens of threads takes 0ms and 0 extra procs.
        if is_terminal {
            if focus {
                self.ensure_pane_spawned(pid, window, cx);
            }
        } else if focus || prompt.is_some() {
            self.ensure_agent_spawned(pid, agent, cwd.clone(), None, false, prompt, window, cx);
        }
        if focus {
            self.notify_active_tab_agents(cx);
            self.sync_files_root_to_active_pane(cx);
            self.focus_active_pane(window, cx);
        }
        let title = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == tid)
            .map(|t| t.display_title())
            .unwrap_or_default();
        Ok(serde_json::json!({
            "tab_id": tid.0.to_string(),
            "pane_id": pid.0.to_string(),
            "title": title,
            "group": group,
            "cwd": cwd.to_string_lossy(),
            "kind": if is_terminal { "terminal" } else { "agent" },
            "agent": if is_terminal { serde_json::Value::Null } else { serde_json::Value::String(agent.display_name().to_string()) },
            "focused": focus,
        }))
    }

    fn handle_workspace_ipc_request(
        &mut self,
        req: WorkspaceIpcRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply_tx = req.reply_tx;
        let default_agent = cx.global::<AppThemeState>().settings.agent_default_kind;
        let default_cwd = self.workspace.focused_cwd();

        let response = match req.command {
            WorkspaceWireCommand::Extended(ext) => {
                let resp = self.handle_extended_app_command(ext, default_cwd, default_agent, window, cx);
                let _ = reply_tx.send(resp);
                return;
            }
            WorkspaceWireCommand::Legacy(legacy_cmd) => match legacy_cmd {
            WorkspaceCommand::List => {
                let active_id = self.workspace.active_tab_id;
                let tabs_json: Vec<serde_json::Value> = self
                    .workspace
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(idx, tab)| {
                        let panes_json: Vec<serde_json::Value> = tab
                            .panes
                            .iter()
                            .map(|(&pid, info)| {
                                let (kind_str, agent_str, sid) = match &info.kind {
                                    PaneKind::Terminal => ("terminal", None, None),
                                    PaneKind::Agent { agent, session_id } => (
                                        "agent",
                                        Some(agent.display_name()),
                                        session_id.clone(),
                                    ),
                                    PaneKind::Browser { .. } => ("browser", None, None),
                                    PaneKind::FilePreview { .. } => ("file_preview", None, None),
                                    PaneKind::Settings => ("settings", None, None),
                                    PaneKind::UsageInsights => ("usage_insights", None, None),
                                    PaneKind::Automations => ("automations", None, None),
                                    PaneKind::SecretsVault => ("secrets", None, None),
                                    PaneKind::Memory => ("memory", None, None),
                                    PaneKind::DiffReview { .. } => ("diff_review", None, None),
                                };
                                serde_json::json!({
                                    "pane_id": pid.0.to_string(),
                                    "kind": kind_str,
                                    "agent": agent_str,
                                    "session_id": sid,
                                    "cwd": info.cwd.to_string_lossy(),
                                    "spawned": self.agent_panes.contains_key(&pid) || self.panes.contains_key(&pid),
                                })
                            })
                            .collect();
                        serde_json::json!({
                            "tab_id": tab.id.0.to_string(),
                            "index": idx + 1,
                            "title": tab.display_title(),
                            "custom_title": tab.custom_title,
                            "group": tab.group,
                            "color_tag": tab.color_tag,
                            "active": tab.id == active_id,
                            "cwd": tab.focused_cwd().to_string_lossy(),
                            "panes": panes_json,
                        })
                    })
                    .collect();
                let groups_json: Vec<serde_json::Value> = self
                    .workspace
                    .existing_tab_groups()
                    .into_iter()
                    .map(|g| {
                        let ids: Vec<String> = self
                            .workspace
                            .tabs
                            .iter()
                            .filter(|t| {
                                t.group
                                    .as_deref()
                                    .is_some_and(|tg| tg.eq_ignore_ascii_case(&g))
                            })
                            .map(|t| t.id.0.to_string())
                            .collect();
                        serde_json::json!({
                            "name": g,
                            "collapsed": self.collapsed_tab_groups.contains(&g),
                            "tab_ids": ids,
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({
                    "active_tab_id": active_id.0.to_string(),
                    "tabs": tabs_json,
                    "groups": groups_json,
                }))
            }
            WorkspaceCommand::CreateTab(spec) => {
                match self.create_tab_from_ipc_spec(spec, default_cwd, default_agent, window, cx) {
                    Ok(val) => {
                        self.schedule_session_save(cx);
                        cx.notify();
                        WorkspaceResponse::ok(val)
                    }
                    Err(e) => WorkspaceResponse::err(e),
                }
            }
            WorkspaceCommand::CreateGroup {
                name,
                tabs,
                tab_ids,
                cwd,
                agent,
                focus_first,
            } => {
                let group_name = name.trim().to_string();
                if group_name.is_empty() {
                    WorkspaceResponse::err("Group name must not be empty")
                } else {
                    match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                        Err(e) => WorkspaceResponse::err(e),
                        Ok(group_cwd) => {
                            let group_agent =
                                Self::resolve_ipc_agent_kind(agent.as_deref(), default_agent);
                            self.collapsed_tab_groups.remove(&group_name);
                            let mut moved = Vec::new();
                            for raw_id in &tab_ids {
                                if let Some(tid) = self.resolve_ipc_tab_id(raw_id)
                                    && self
                                        .workspace
                                        .set_tab_group(tid, Some(group_name.clone()))
                                {
                                    moved.push(tid.0.to_string());
                                }
                            }
                            let mut specs = tabs;
                            if specs.is_empty() && moved.is_empty() {
                                specs.push(CreateTabSpec {
                                    title: Some(group_name.clone()),
                                    ..Default::default()
                                });
                            }
                            let mut created = Vec::new();
                            let mut first_err = None;
                            let focus_first_flag = focus_first.unwrap_or(false);
                            for (i, mut spec) in specs.into_iter().enumerate() {
                                spec.group = Some(group_name.clone());
                                if focus_first_flag && i == 0 && spec.focus.is_none() {
                                    spec.focus = Some(true);
                                }
                                match self.create_tab_from_ipc_spec(
                                    spec,
                                    group_cwd.clone(),
                                    group_agent,
                                    window,
                                    cx,
                                ) {
                                    Ok(v) => created.push(v),
                                    Err(e) => {
                                        first_err = Some(e);
                                        break;
                                    }
                                }
                            }
                            self.schedule_session_save(cx);
                            cx.notify();
                            if let Some(e) = first_err {
                                WorkspaceResponse::err(e)
                            } else {
                                WorkspaceResponse::ok(serde_json::json!({
                                    "group": group_name,
                                    "created_tabs": created,
                                    "moved_tab_ids": moved,
                                }))
                            }
                        }
                    }
                }
            }
            WorkspaceCommand::RenameTab { tab_id, title } => {
                if let Some(tid) = self.resolve_ipc_tab_id(&tab_id) {
                    self.workspace.rename_tab(tid, Some(title.clone()));
                    self.schedule_session_save(cx);
                    cx.notify();
                    WorkspaceResponse::ok(serde_json::json!({
                        "tab_id": tid.0.to_string(),
                        "title": title,
                    }))
                } else {
                    WorkspaceResponse::err(format!("Tab not found: {tab_id}"))
                }
            }
            WorkspaceCommand::SetTabGroup { tab_id, group } => {
                if let Some(tid) = self.resolve_ipc_tab_id(&tab_id) {
                    let norm = group
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    self.set_tab_group_name(tid, norm.clone(), cx);
                    WorkspaceResponse::ok(serde_json::json!({
                        "tab_id": tid.0.to_string(),
                        "group": norm,
                    }))
                } else {
                    WorkspaceResponse::err(format!("Tab not found: {tab_id}"))
                }
            }
            WorkspaceCommand::RenameGroup { old_name, new_name } => {
                let updated = self.workspace.rename_tab_group(&old_name, &new_name);
                if updated == 0 {
                    WorkspaceResponse::err(format!("Group not found: {old_name}"))
                } else {
                    if self.collapsed_tab_groups.remove(old_name.trim())
                        && !new_name.trim().is_empty()
                    {
                        self.collapsed_tab_groups.insert(new_name.trim().to_string());
                    }
                    self.schedule_session_save(cx);
                    cx.notify();
                    WorkspaceResponse::ok(serde_json::json!({
                        "old_name": old_name,
                        "new_name": new_name,
                        "updated_tabs": updated,
                    }))
                }
            }
            WorkspaceCommand::FocusTab { tab_id } => {
                if let Some(tid) = self.resolve_ipc_tab_id(&tab_id) {
                    self.select_tab(tid, window, cx);
                    let title = self
                        .workspace
                        .tabs
                        .iter()
                        .find(|t| t.id == tid)
                        .map(|t| t.display_title())
                        .unwrap_or_default();
                    WorkspaceResponse::ok(serde_json::json!({
                        "tab_id": tid.0.to_string(),
                        "title": title,
                    }))
                } else {
                    WorkspaceResponse::err(format!("Tab not found: {tab_id}"))
                }
            }
            WorkspaceCommand::CloseTab { tab_id } => {
                if let Some(tid) = self.resolve_ipc_tab_id(&tab_id) {
                    self.close_tab_by_id(tid, window, cx);
                    WorkspaceResponse::ok(serde_json::json!({
                        "closed_tab_id": tid.0.to_string(),
                    }))
                } else {
                    WorkspaceResponse::err(format!("Tab not found: {tab_id}"))
                }
            }
            WorkspaceCommand::SendPrompt {
                tab_id,
                prompt,
                focus,
            } => {
                if let Some(tid) = self.resolve_ipc_tab_id(&tab_id) {
                    let target = self.workspace.tabs.iter().find(|t| t.id == tid).and_then(|t| {
                        t.panes.iter().find_map(|(&pid, info)| match &info.kind {
                            PaneKind::Agent { agent, session_id } => {
                                Some((pid, *agent, info.cwd.clone(), session_id.clone()))
                            }
                            _ => None,
                        })
                    });
                    if let Some((pid, agent_kind, cwd, sid)) = target {
                        if let Some(existing) = self.agent_panes.get(&pid).cloned() {
                            existing.update(cx, |v, cx| v.send_prompt_text_pub(&prompt, cx));
                        } else {
                            self.ensure_agent_spawned(
                                pid,
                                agent_kind,
                                cwd,
                                sid,
                                false,
                                Some(prompt),
                                window,
                                cx,
                            );
                        }
                        if focus.unwrap_or(false) {
                            self.select_tab(tid, window, cx);
                        }
                        self.schedule_session_save(cx);
                        cx.notify();
                        WorkspaceResponse::ok(serde_json::json!({
                            "tab_id": tid.0.to_string(),
                            "pane_id": pid.0.to_string(),
                            "sent": true,
                        }))
                    } else {
                        WorkspaceResponse::err(format!("Tab {tab_id} has no agent pane"))
                    }
                } else {
                    WorkspaceResponse::err(format!("Tab not found: {tab_id}"))
                }
            }
            WorkspaceCommand::SplitPane {
                tab_id,
                axis,
                kind,
                agent,
                cwd,
            } => {
                if let Some(raw_tid) = tab_id.as_deref() {
                    if let Some(tid) = self.resolve_ipc_tab_id(raw_tid) {
                        self.workspace.select_tab(tid);
                    } else {
                        let _ = reply_tx.send(WorkspaceResponse::err(format!(
                            "Tab not found: {raw_tid}"
                        )));
                        return;
                    }
                }
                let split_axis = match axis.as_deref().map(str::to_ascii_lowercase).as_deref() {
                    Some("vertical" | "down" | "v") => SplitAxis::Vertical,
                    _ => SplitAxis::Horizontal,
                };
                match self.resolve_ipc_cwd(cwd.as_deref(), self.workspace.focused_cwd()) {
                    Err(e) => WorkspaceResponse::err(e),
                    Ok(target_cwd) => {
                        let is_agent = kind
                            .as_deref()
                            .is_some_and(|k| k.trim().eq_ignore_ascii_case("agent"));
                        let res = if is_agent {
                            let agent_kind =
                                Self::resolve_ipc_agent_kind(agent.as_deref(), default_agent);
                            self.workspace
                                .open_agent_pane(split_axis, agent_kind, None)
                                .map(|(pid, _)| {
                                    self.ensure_agent_spawned(
                                        pid,
                                        agent_kind,
                                        target_cwd.clone(),
                                        None,
                                        false,
                                        None,
                                        window,
                                        cx,
                                    );
                                    pid
                                })
                        } else {
                            self.workspace.split_focused(split_axis).map(|(pid, _)| {
                                self.ensure_pane_spawned(pid, window, cx);
                                pid
                            })
                        };
                        if let Some(pid) = res {
                            self.schedule_session_save(cx);
                            cx.notify();
                            WorkspaceResponse::ok(serde_json::json!({
                                "tab_id": self.workspace.active_tab_id.0.to_string(),
                                "pane_id": pid.0.to_string(),
                            }))
                        } else {
                            WorkspaceResponse::err("Failed to split active pane")
                        }
                    }
                }
            }
            }
        };

        let _ = reply_tx.send(response);
    }

    fn resolve_ipc_pane_id(&self, raw: &str) -> Option<PaneId> {
        let q = raw.trim();
        let uuid = uuid::Uuid::parse_str(q).ok()?;
        let pid = PaneId(uuid);
        if self.workspace.find_tab_for_pane(pid).is_some()
            || self.pip_pane.as_ref().is_some_and(|p| p.pane_id == pid)
        {
            Some(pid)
        } else {
            None
        }
    }

    fn handle_extended_app_command(
        &mut self,
        cmd: ExtendedAppCommand,
        default_cwd: PathBuf,
        default_agent: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WorkspaceResponse {
        match cmd {
            ExtendedAppCommand::ClosePane { pane_id } => {
                let Some(pid) = self.resolve_ipc_pane_id(&pane_id) else {
                    return WorkspaceResponse::err(format!("Pane not found: {pane_id}"));
                };
                if self.pip_pane.as_ref().is_some_and(|p| p.pane_id == pid) {
                    self.close_pip_pane(cx);
                } else {
                    self.close_pane_by_id(pid, window, cx);
                }
                WorkspaceResponse::ok(serde_json::json!({ "closed_pane_id": pid.0.to_string() }))
            }
            ExtendedAppCommand::FocusPane { pane_id } => {
                let Some(pid) = self.resolve_ipc_pane_id(&pane_id) else {
                    return WorkspaceResponse::err(format!("Pane not found: {pane_id}"));
                };
                if let Some(tid) = self.workspace.find_tab_for_pane(pid) {
                    self.select_tab(tid, window, cx);
                }
                self.workspace.focus_pane(pid);
                self.focus_active_pane(window, cx);
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "focused_pane_id": pid.0.to_string() }))
            }
            ExtendedAppCommand::SwapPane { pane_a, pane_b } => {
                let (Some(a), Some(b)) = (
                    self.resolve_ipc_pane_id(&pane_a),
                    self.resolve_ipc_pane_id(&pane_b),
                ) else {
                    return WorkspaceResponse::err("One or both pane IDs not found");
                };
                let swapped = self
                    .workspace
                    .active_tab_mut()
                    .is_some_and(|tab| tab.root.swap_panes(a, b));
                if swapped {
                    self.schedule_session_save(cx);
                    cx.notify();
                    WorkspaceResponse::ok(serde_json::json!({ "swapped": true }))
                } else {
                    WorkspaceResponse::err("Panes must belong to the active tab to swap")
                }
            }
            ExtendedAppCommand::Rebalance { tab_id } => {
                if let Some(raw_tid) = tab_id.as_deref() {
                    if let Some(tid) = self.resolve_ipc_tab_id(raw_tid) {
                        self.workspace.select_tab(tid);
                    } else {
                        return WorkspaceResponse::err(format!("Tab not found: {raw_tid}"));
                    }
                }
                let ok = self.workspace.rebalance_active_tab();
                self.schedule_session_save(cx);
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "rebalanced": ok }))
            }
            ExtendedAppCommand::ToggleMaximize { pane_id } => {
                if let Some(raw_pid) = pane_id.as_deref() {
                    if let Some(pid) = self.resolve_ipc_pane_id(raw_pid) {
                        self.workspace.focus_pane(pid);
                    } else {
                        return WorkspaceResponse::err(format!("Pane not found: {raw_pid}"));
                    }
                }
                let state = self.workspace.toggle_maximize_focused();
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "maximized": state.unwrap_or(false) }))
            }
            ExtendedAppCommand::OpenPane {
                kind,
                tab_id,
                path,
                url,
                cwd,
                split,
            } => {
                if let Some(raw_tid) = tab_id.as_deref()
                    && let Some(tid) = self.resolve_ipc_tab_id(raw_tid)
                {
                    self.select_tab(tid, window, cx);
                }
                let resolved_cwd = match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                    Ok(p) => p,
                    Err(e) => return WorkspaceResponse::err(e),
                };
                match kind.trim().to_ascii_lowercase().as_str() {
                    "terminal" => {
                        let res = if split {
                            self.workspace.split_focused(SplitAxis::Horizontal).map(|(p, _)| p)
                        } else {
                            Some(self.workspace.create_tab(resolved_cwd.clone()).1)
                        };
                        if let Some(pid) = res {
                            self.ensure_pane_spawned(pid, window, cx);
                            self.schedule_session_save(cx);
                            cx.notify();
                            WorkspaceResponse::ok(serde_json::json!({ "pane_id": pid.0.to_string(), "kind": "terminal" }))
                        } else {
                            WorkspaceResponse::err("Failed to open terminal pane")
                        }
                    }
                    "agent" => {
                        if let Some((pid, _)) =
                            self.workspace.open_agent_pane(SplitAxis::Horizontal, default_agent, None)
                        {
                            self.ensure_agent_spawned(pid, default_agent, resolved_cwd, None, false, None, window, cx);
                            self.schedule_session_save(cx);
                            cx.notify();
                            WorkspaceResponse::ok(serde_json::json!({ "pane_id": pid.0.to_string(), "kind": "agent" }))
                        } else {
                            WorkspaceResponse::err("Failed to open agent pane")
                        }
                    }
                    "browser" => {
                        let target_url = url.unwrap_or_else(|| term_core::DEFAULT_BROWSER_URL.to_string());
                        let pid = self.open_browser_pane_for_caller(
                            target_url,
                            BrowserPlacement::Pane,
                            Some(self.workspace.active_tab_id),
                            self.workspace.focused_pane_id(),
                            window,
                            cx,
                        );
                        WorkspaceResponse::ok(serde_json::json!({ "pane_id": pid.0.to_string(), "kind": "browser" }))
                    }
                    "file_preview" | "editor" => {
                        let Some(p) = path else {
                            return WorkspaceResponse::err("open_pane kind='file_preview' requires 'path'");
                        };
                        let resolved = self.resolve_ipc_file_path(&p, &resolved_cwd);
                        self.open_file_in_viewer(resolved.clone(), window, cx);
                        WorkspaceResponse::ok(serde_json::json!({
                            "kind": "file_preview",
                            "path": resolved.to_string_lossy(),
                            "pane_id": self.workspace.focused_pane_id().map(|id| id.0.to_string()),
                        }))
                    }
                    "diff_review" | "diff" => {
                        self.open_diff_review_pane(
                            resolved_cwd,
                            path,
                            DiffReviewMode::Git(GitDiffScope::WorkingTree),
                            None,
                            window,
                            cx,
                        );
                        WorkspaceResponse::ok(serde_json::json!({
                            "kind": "diff_review",
                            "pane_id": self.workspace.focused_pane_id().map(|id| id.0.to_string()),
                        }))
                    }
                    "settings" => {
                        self.open_settings_pane(window, cx);
                        WorkspaceResponse::ok(serde_json::json!({ "kind": "settings", "opened": true }))
                    }
                    "usage_insights" | "usage" => {
                        self.open_usage_insights_pane(window, cx);
                        WorkspaceResponse::ok(serde_json::json!({ "kind": "usage_insights", "opened": true }))
                    }
                    "automations" => {
                        self.open_automations_pane(window, cx);
                        WorkspaceResponse::ok(serde_json::json!({ "kind": "automations", "opened": true }))
                    }
                    "secrets" | "secrets_vault" => {
                        self.open_secrets_vault_pane(window, cx);
                        WorkspaceResponse::ok(serde_json::json!({ "kind": "secrets_vault", "opened": true }))
                    }
                    "memory" => {
                        self.open_memory_pane(window, cx);
                        WorkspaceResponse::ok(serde_json::json!({ "kind": "memory", "opened": true }))
                    }
                    other => WorkspaceResponse::err(format!("Unknown pane kind: {other}")),
                }
            }
            ExtendedAppCommand::TogglePip { pane_id } => {
                if let Some(pip) = &self.pip_pane {
                    let pip_id = pip.pane_id;
                    if pane_id.is_none()
                        || pane_id.as_deref() == Some(pip_id.0.to_string().as_str())
                    {
                        self.dock_pip_to_split(window, cx);
                        return WorkspaceResponse::ok(serde_json::json!({ "pip": false, "pane_id": pip_id.0.to_string() }));
                    }
                }
                let target = pane_id
                    .as_deref()
                    .and_then(|s| self.resolve_ipc_pane_id(s))
                    .or_else(|| self.workspace.focused_pane_id());
                let Some(pid) = target else {
                    return WorkspaceResponse::err("No pane available for PiP");
                };
                self.pop_out_pane_to_pip(pid, window, cx);
                WorkspaceResponse::ok(serde_json::json!({ "pip": true, "pane_id": pid.0.to_string() }))
            }
            ExtendedAppCommand::SetLayout { layout } => {
                let mode = match layout.trim().to_ascii_lowercase().as_str() {
                    "rail" | "edge" => LayoutMode::Rail,
                    "float" => LayoutMode::Float,
                    "studio" | "deck" => LayoutMode::Studio,
                    "dock" => LayoutMode::Dock,
                    "focus" | "zen" => LayoutMode::Focus,
                    other => return WorkspaceResponse::err(format!("Unknown layout mode: {other}")),
                };
                self.set_layout_mode(mode, cx);
                WorkspaceResponse::ok(serde_json::json!({ "layout": layout }))
            }
            ExtendedAppCommand::TogglePanel { panel, open } => {
                match panel.trim().to_ascii_lowercase().as_str() {
                    "files" | "explorer" => {
                        let target = open.unwrap_or(!self.files_open);
                        if self.files_open != target {
                            self.toggle_files_panel(cx);
                        }
                        WorkspaceResponse::ok(serde_json::json!({ "panel": "files", "open": self.files_open }))
                    }
                    "git" | "companion" => {
                        let target = open.unwrap_or(!self.companion_open);
                        if target {
                            self.set_companion_tab(CompanionPanelTab::Git, cx);
                        } else {
                            self.close_companion_panel(cx);
                        }
                        WorkspaceResponse::ok(serde_json::json!({ "panel": "git", "open": self.companion_open }))
                    }
                    "changes" => {
                        let target = open.unwrap_or(!self.companion_open || self.companion_tab != CompanionPanelTab::Changes);
                        if target {
                            self.set_companion_tab(CompanionPanelTab::Changes, cx);
                        } else {
                            self.close_companion_panel(cx);
                        }
                        WorkspaceResponse::ok(serde_json::json!({ "panel": "changes", "open": self.companion_open }))
                    }
                    other => WorkspaceResponse::err(format!("Unknown panel: {other}")),
                }
            }
            ExtendedAppCommand::EditorOpen {
                path,
                line,
                col,
                split: _,
            } => {
                let resolved = self.resolve_ipc_file_path(&path, &default_cwd);
                self.open_file_in_viewer(resolved.clone(), window, cx);
                if let Some(l) = line
                    && let Some(pid) = self.workspace.focused_pane_id()
                    && let Some(ed) = self.preview_panes.get(&pid).cloned()
                {
                    ed.update(cx, |v, cx| v.jump_to_line_col(l, col, window, cx));
                }
                WorkspaceResponse::ok(serde_json::json!({
                    "path": resolved.to_string_lossy(),
                    "line": line,
                    "col": col,
                    "pane_id": self.workspace.focused_pane_id().map(|id| id.0.to_string()),
                }))
            }
            ExtendedAppCommand::EditorList => {
                let editors: Vec<serde_json::Value> = self
                    .preview_panes
                    .iter()
                    .map(|(&pid, ent)| {
                        let v = ent.read(cx);
                        serde_json::json!({
                            "pane_id": pid.0.to_string(),
                            "path": v.path.to_string_lossy(),
                            "is_dirty": v.is_dirty,
                            "can_edit": v.can_edit(),
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({ "editors": editors }))
            }
            ExtendedAppCommand::EditorGetBuffer { path } => {
                let resolved = self.resolve_ipc_file_path(&path, &default_cwd);
                if let Some((&pid, ent)) = self
                    .preview_panes
                    .iter()
                    .find(|(_, e)| e.read(cx).path == resolved)
                {
                    let view = ent.read(cx);
                    let content = view.buffer_text(cx).unwrap_or_default();
                    WorkspaceResponse::ok(serde_json::json!({
                        "pane_id": pid.0.to_string(),
                        "path": resolved.to_string_lossy(),
                        "is_dirty": view.is_dirty,
                        "open_in_editor": true,
                        "content": content,
                    }))
                } else {
                    match std::fs::read_to_string(&resolved) {
                        Ok(content) => WorkspaceResponse::ok(serde_json::json!({
                            "path": resolved.to_string_lossy(),
                            "is_dirty": false,
                            "open_in_editor": false,
                            "content": content,
                        })),
                        Err(e) => WorkspaceResponse::err(format!("Cannot read {}: {e}", resolved.display())),
                    }
                }
            }
            ExtendedAppCommand::EditorSave { path } => {
                let resolved = self.resolve_ipc_file_path(&path, &default_cwd);
                if let Some((_, ent)) = self
                    .preview_panes
                    .iter()
                    .find(|(_, e)| e.read(cx).path == resolved)
                {
                    ent.clone().update(cx, |v, cx| v.save_to_disk(cx));
                    WorkspaceResponse::ok(serde_json::json!({ "saved": true, "path": resolved.to_string_lossy() }))
                } else {
                    WorkspaceResponse::err(format!("No open editor for {}", resolved.display()))
                }
            }
            ExtendedAppCommand::EditorReveal { path } => {
                let resolved = self.resolve_ipc_file_path(&path, &default_cwd);
                self.files.selected_path = Some(resolved.clone());
                if !self.files_open {
                    self.toggle_files_panel(cx);
                }
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "revealed": resolved.to_string_lossy() }))
            }
            ExtendedAppCommand::DiffOpen {
                mode,
                path,
                agent_pane_id,
            } => {
                let linked_agent = agent_pane_id
                    .as_deref()
                    .and_then(|s| self.resolve_ipc_pane_id(s))
                    .or_else(|| self.active_agent_pane_id());
                let diff_mode = match mode.as_deref().map(str::to_ascii_lowercase).as_deref() {
                    Some("staged") => DiffReviewMode::Git(GitDiffScope::Staged),
                    Some("agent" | "agent_review") => {
                        if let Some(aid) = linked_agent {
                            DiffReviewMode::AgentReview { agent_pane_id: aid }
                        } else {
                            DiffReviewMode::Git(GitDiffScope::WorkingTree)
                        }
                    }
                    _ => DiffReviewMode::Git(GitDiffScope::WorkingTree),
                };
                self.open_diff_review_pane(default_cwd, path, diff_mode, linked_agent, window, cx);
                WorkspaceResponse::ok(serde_json::json!({
                    "opened": true,
                    "pane_id": self.workspace.focused_pane_id().map(|id| id.0.to_string()),
                }))
            }
            ExtendedAppCommand::CheckpointList { agent_pane_id } => {
                let Some(aid) = self.resolve_ipc_pane_id(&agent_pane_id) else {
                    return WorkspaceResponse::err(format!("Agent pane not found: {agent_pane_id}"));
                };
                let Some(ap) = self.agent_panes.get(&aid) else {
                    return WorkspaceResponse::err("Agent pane is not spawned");
                };
                let store = ap.read(cx).checkpoints_snapshot();
                let list: Vec<serde_json::Value> = store
                    .checkpoints
                    .iter()
                    .map(|cp| {
                        serde_json::json!({
                            "turn_idx": cp.turn_idx,
                            "label": cp.label,
                            "created_ms": cp.created_ms,
                            "files": cp.files.keys().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({ "agent_pane_id": aid.0.to_string(), "checkpoints": list }))
            }
            ExtendedAppCommand::CheckpointRestore {
                agent_pane_id,
                turn_idx,
            } => {
                let Some(aid) = self.resolve_ipc_pane_id(&agent_pane_id) else {
                    return WorkspaceResponse::err(format!("Agent pane not found: {agent_pane_id}"));
                };
                let Some(ap) = self.agent_panes.get(&aid) else {
                    return WorkspaceResponse::err("Agent pane is not spawned");
                };
                let Some(handle) = ap.read(cx).checkpoint_handle() else {
                    return WorkspaceResponse::err("Checkpoint store unavailable");
                };
                match handle.with_checkpoints_mut(|store, cwd| store.restore_turn(cwd, turn_idx)) {
                    Ok(restored) => {
                        let restored_strs: Vec<String> = restored
                            .into_iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect();
                        self.refresh_all_diff_review_panes(cx);
                        self.git_panel.update(cx, |g, cx| g.refresh(cx));
                        self.refresh_files_panel(cx);
                        WorkspaceResponse::ok(serde_json::json!({ "restored_files": restored_strs }))
                    }
                    Err(e) => WorkspaceResponse::err(format!("Checkpoint restore failed: {e}")),
                }
            }
            ExtendedAppCommand::GitStatus { cwd } => {
                let dir = match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                    Ok(d) => d,
                    Err(e) => return WorkspaceResponse::err(e),
                };
                let root = git_repo_root(&dir).unwrap_or(dir);
                match git_status_snapshot(&root) {
                    Ok(snap) => {
                        let staged: Vec<&str> = snap
                            .changes
                            .iter()
                            .filter(|c| c.group == GitChangeGroup::Staged)
                            .map(|c| c.path.as_str())
                            .collect();
                        let unstaged: Vec<&str> = snap
                            .changes
                            .iter()
                            .filter(|c| c.group == GitChangeGroup::Unstaged)
                            .map(|c| c.path.as_str())
                            .collect();
                        let untracked: Vec<&str> = snap
                            .changes
                            .iter()
                            .filter(|c| c.group == GitChangeGroup::Untracked)
                            .map(|c| c.path.as_str())
                            .collect();
                        WorkspaceResponse::ok(serde_json::json!({
                            "repo_root": snap.repo_root.to_string_lossy(),
                            "branch": snap.branch,
                            "ahead": snap.ahead,
                            "behind": snap.behind,
                            "staged_count": staged.len(),
                            "unstaged_count": unstaged.len(),
                            "untracked_count": untracked.len(),
                            "staged": staged,
                            "unstaged": unstaged,
                            "untracked": untracked,
                        }))
                    }
                    Err(e) => WorkspaceResponse::err(e),
                }
            }
            ExtendedAppCommand::GitWorktrees { cwd } => {
                let dir = match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                    Ok(d) => d,
                    Err(e) => return WorkspaceResponse::err(e),
                };
                let root = git_repo_root(&dir).unwrap_or(dir);
                match git_list_worktrees(&root) {
                    Ok(wts) => {
                        let list: Vec<serde_json::Value> = wts
                            .into_iter()
                            .map(|w| {
                                serde_json::json!({
                                    "path": w.path.to_string_lossy(),
                                    "branch": w.branch,
                                    "head": w.head_sha,
                                    "is_main": w.is_main,
                                })
                            })
                            .collect();
                        WorkspaceResponse::ok(serde_json::json!({ "worktrees": list }))
                    }
                    Err(e) => WorkspaceResponse::err(e),
                }
            }
            ExtendedAppCommand::GitOpenWorktreeTab { path, kind, agent } => {
                let spec = CreateTabSpec {
                    kind,
                    agent,
                    cwd: Some(path),
                    focus: Some(true),
                    ..Default::default()
                };
                match self.create_tab_from_ipc_spec(spec, default_cwd, default_agent, window, cx) {
                    Ok(v) => {
                        self.schedule_session_save(cx);
                        cx.notify();
                        WorkspaceResponse::ok(v)
                    }
                    Err(e) => WorkspaceResponse::err(e),
                }
            }
            ExtendedAppCommand::TerminalList => {
                let mut terms = Vec::new();
                for tab in &self.workspace.tabs {
                    for (&pid, info) in &tab.panes {
                        if matches!(info.kind, PaneKind::Terminal) {
                            let (running, exited, title, cwd) = self
                                .panes
                                .get(&pid)
                                .map(|tp| {
                                    let eng = &tp.read(cx).engine;
                                    (
                                        eng.is_running(),
                                        eng.is_exited(),
                                        eng.title(),
                                        eng.cwd().to_string_lossy().into_owned(),
                                    )
                                })
                                .unwrap_or_else(|| {
                                    (
                                        false,
                                        false,
                                        info.title.clone(),
                                        info.cwd.to_string_lossy().into_owned(),
                                    )
                                });
                            terms.push(serde_json::json!({
                                "pane_id": pid.0.to_string(),
                                "tab_id": tab.id.0.to_string(),
                                "title": title,
                                "cwd": cwd,
                                "running": running,
                                "exited": exited,
                            }));
                        }
                    }
                }
                WorkspaceResponse::ok(serde_json::json!({ "terminals": terms }))
            }
            ExtendedAppCommand::TerminalRead {
                pane_id,
                lines,
                include_scrollback,
            } => {
                let target = pane_id
                    .as_deref()
                    .and_then(|s| self.resolve_ipc_pane_id(s))
                    .or_else(|| {
                        self.workspace
                            .focused_pane_id()
                            .filter(|p| self.panes.contains_key(p))
                    })
                    .or_else(|| self.panes.keys().next().copied());
                let Some(pid) = target else {
                    return WorkspaceResponse::err("No live terminal pane found");
                };
                let Some(tp) = self.panes.get(&pid) else {
                    return WorkspaceResponse::err("Terminal pane is not spawned");
                };
                let eng = &tp.read(cx).engine;
                let text_lines = eng.read_text_lines(lines.unwrap_or(100), include_scrollback);
                WorkspaceResponse::ok(serde_json::json!({
                    "pane_id": pid.0.to_string(),
                    "cwd": eng.cwd().to_string_lossy(),
                    "running": eng.is_running(),
                    "lines": text_lines,
                    "text": text_lines.join("\n"),
                }))
            }
            ExtendedAppCommand::TerminalRun {
                command,
                pane_id,
                new_tab,
                cwd,
            } => {
                let pid = if new_tab {
                    let dir = match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                        Ok(d) => d,
                        Err(e) => return WorkspaceResponse::err(e),
                    };
                    let (_, new_pid) = self.workspace.create_tab(dir);
                    self.ensure_pane_spawned(new_pid, window, cx);
                    new_pid
                } else {
                    let target = pane_id
                        .as_deref()
                        .and_then(|s| self.resolve_ipc_pane_id(s))
                        .or_else(|| {
                            self.workspace
                                .focused_pane_id()
                                .filter(|p| self.panes.contains_key(p))
                        })
                        .or_else(|| self.panes.keys().next().copied());
                    match target {
                        Some(p) => p,
                        None => {
                            let dir = match self.resolve_ipc_cwd(cwd.as_deref(), default_cwd) {
                                Ok(d) => d,
                                Err(e) => return WorkspaceResponse::err(e),
                            };
                            let (_, new_pid) = self.workspace.create_tab(dir);
                            self.ensure_pane_spawned(new_pid, window, cx);
                            new_pid
                        }
                    }
                };
                let Some(tp) = self.panes.get(&pid) else {
                    return WorkspaceResponse::err("Terminal pane unavailable");
                };
                let mut bytes = command.as_bytes().to_vec();
                if !bytes.ends_with(b"\r") && !bytes.ends_with(b"\n") {
                    bytes.push(b'\r');
                }
                tp.read(cx).engine.write_bytes(&bytes);
                WorkspaceResponse::ok(serde_json::json!({
                    "pane_id": pid.0.to_string(),
                    "sent": true,
                }))
            }
            ExtendedAppCommand::TerminalStatus { pane_id } => {
                let target = pane_id
                    .as_deref()
                    .and_then(|s| self.resolve_ipc_pane_id(s))
                    .or_else(|| {
                        self.workspace
                            .focused_pane_id()
                            .filter(|p| self.panes.contains_key(p))
                    })
                    .or_else(|| self.panes.keys().next().copied());
                let Some(pid) = target else {
                    return WorkspaceResponse::err("No live terminal pane found");
                };
                let Some(tp) = self.panes.get(&pid) else {
                    return WorkspaceResponse::err("Terminal pane is not spawned");
                };
                let eng = &tp.read(cx).engine;
                WorkspaceResponse::ok(serde_json::json!({
                    "pane_id": pid.0.to_string(),
                    "cwd": eng.cwd().to_string_lossy(),
                    "title": eng.title(),
                    "running": eng.is_running(),
                    "exited": eng.is_exited(),
                    "alt_screen": eng.is_alt_screen(),
                    "idle_prompt": eng.is_at_idle_prompt(),
                }))
            }
            ExtendedAppCommand::AutomationsList => {
                let snap = self.automation_runtime.snapshot();
                let list: Vec<serde_json::Value> = snap
                    .workflows
                    .iter()
                    .map(|w| {
                        serde_json::json!({
                            "id": w.id.to_string(),
                            "name": w.name,
                            "description": w.description,
                            "enabled": w.enabled,
                            "cwd": w.cwd,
                            "node_count": w.nodes.len(),
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({ "workflows": list }))
            }
            ExtendedAppCommand::AutomationsTrigger {
                workflow_id,
                simulate,
                payload: _,
            } => {
                let Ok(wf_uuid) = uuid::Uuid::parse_str(workflow_id.trim()) else {
                    return WorkspaceResponse::err(format!("Invalid workflow UUID: {workflow_id}"));
                };
                let mode = if simulate {
                    RunMode::Simulation
                } else {
                    RunMode::Live
                };
                match self.automation_runtime.launch_workflow_run(
                    wf_uuid,
                    mode,
                    RunTriggerKind::Manual,
                    "Triggered via Emu IPC".to_string(),
                    None,
                    false,
                ) {
                    Some(run_id) => WorkspaceResponse::ok(serde_json::json!({
                        "workflow_id": wf_uuid.to_string(),
                        "run_id": run_id.to_string(),
                        "mode": if simulate { "simulation" } else { "live" },
                    })),
                    None => WorkspaceResponse::err(format!("Workflow not found: {workflow_id}")),
                }
            }
            ExtendedAppCommand::AutomationsRuns { workflow_id } => {
                let snap = self.automation_runtime.snapshot();
                let filter_id = workflow_id
                    .as_deref()
                    .and_then(|s| uuid::Uuid::parse_str(s.trim()).ok());
                let runs: Vec<serde_json::Value> = snap
                    .runs
                    .iter()
                    .filter(|r| filter_id.is_none_or(|fid| r.workflow_id == fid))
                    .take(25)
                    .map(|r| {
                        serde_json::json!({
                            "run_id": r.id.to_string(),
                            "workflow_id": r.workflow_id.to_string(),
                            "workflow_name": r.workflow_name,
                            "status": format!("{:?}", r.status),
                            "started_at_ms": r.started_at_ms,
                            "finished_at_ms": r.finished_at_ms,
                            "total_cost_usd": r.total_cost_usd,
                            "steps": r.steps.len(),
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({ "runs": runs }))
            }
            ExtendedAppCommand::NotificationsList { unread_only } => {
                let items: Vec<serde_json::Value> = self
                    .notifications
                    .items()
                    .iter()
                    .filter(|n| !unread_only || !n.read)
                    .map(|n| {
                        serde_json::json!({
                            "id": n.id.0,
                            "title": n.title,
                            "body": n.body,
                            "kind": n.kind.label(),
                            "read": n.read,
                            "created_at_ms": n.created_at_ms,
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({
                    "unread_count": self.notifications.unread_count(),
                    "notifications": items,
                }))
            }
            ExtendedAppCommand::NotificationsMarkRead { id } => {
                let changed = if let Some(raw_id) = id {
                    raw_id
                        .parse::<u64>()
                        .ok()
                        .is_some_and(|n| self.notifications.mark_read(NotificationId(n)))
                } else {
                    self.notifications.mark_all_read()
                };
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "updated": changed }))
            }
            ExtendedAppCommand::NotificationsPush { title, body, kind } => {
                let k = kind
                    .as_deref()
                    .and_then(NotificationKind::parse_loose)
                    .unwrap_or(NotificationKind::Info);
                self.notifications.push(
                    self.workspace.focused_pane_id(),
                    Some(self.workspace.active_tab_id),
                    self.workspace.active_tab().map(|t| t.display_title()),
                    Some("Emu".to_string()),
                    k,
                    NotificationOrigin::AgentHook,
                    title,
                    body,
                    Some(default_cwd.to_string_lossy().into_owned()),
                    false,
                    false,
                    now_unix_ms(),
                );
                cx.notify();
                WorkspaceResponse::ok(serde_json::json!({ "pushed": true }))
            }
            ExtendedAppCommand::MarketplaceSearchSkills { query } => {
                self.open_skills_marketplace(Some(query.clone()), None, Some(default_cwd), window, cx);
                WorkspaceResponse::ok(serde_json::json!({ "opened": "skills_marketplace", "query": query }))
            }
            ExtendedAppCommand::MarketplaceInstallSkill { source, global: _ } => {
                self.open_skills_marketplace(None, Some(source.clone()), Some(default_cwd), window, cx);
                WorkspaceResponse::ok(serde_json::json!({ "opened": "skills_marketplace", "source": source }))
            }
            ExtendedAppCommand::MarketplaceSearchMcp { query } => {
                self.open_mcp_marketplace(Some(query.clone()), None, Some(default_cwd), window, cx);
                WorkspaceResponse::ok(serde_json::json!({ "opened": "mcp_marketplace", "query": query }))
            }
            ExtendedAppCommand::MarketplaceInstallMcp { name, global: _ } => {
                self.open_mcp_marketplace(Some(name.clone()), None, Some(default_cwd), window, cx);
                WorkspaceResponse::ok(serde_json::json!({ "opened": "mcp_marketplace", "name": name }))
            }
            ExtendedAppCommand::SettingsGet { keys } => {
                let s = &cx.global::<AppThemeState>().settings;
                let mut map = serde_json::Map::new();
                let all = serde_json::json!({
                    "theme_id": s.theme_id,
                    "layout_mode": format!("{:?}", s.layout),
                    "agent_default_kind": s.agent_default_kind.short_name(),
                    "agent_permission_mode": format!("{:?}", s.agent_permission_mode),
                    "agent_sandbox_mode": format!("{:?}", s.agent_sandbox_mode),
                    "agent_isolation_mode": format!("{:?}", s.agent_isolation_mode),
                    "agent_thinking_style": format!("{:?}", s.agent_thinking_style),
                    "font_family": s.font_family,
                    "font_size": s.font_size,
                });
                if keys.is_empty() {
                    WorkspaceResponse::ok(all)
                } else {
                    if let Some(obj) = all.as_object() {
                        for k in keys {
                            if let Some(v) = obj.get(&k) {
                                map.insert(k, v.clone());
                            }
                        }
                    }
                    WorkspaceResponse::ok(serde_json::Value::Object(map))
                }
            }
            ExtendedAppCommand::VaultStatus => {
                // Strictly non-secret booleans only — never returns key material!
                let providers: Vec<serde_json::Value> = AGENT_API_KEY_ENV_VARS
                    .iter()
                    .map(|&env_var| {
                        let status = agent_api_key_status(env_var);
                        let in_vault = matches!(status, AgentApiKeyStatus::SavedInVault);
                        let in_env = matches!(status, AgentApiKeyStatus::FromEnvironment);
                        serde_json::json!({
                            "env_var": env_var,
                            "in_vault": in_vault,
                            "in_env": in_env,
                            "configured": in_vault || in_env,
                        })
                    })
                    .collect();
                WorkspaceResponse::ok(serde_json::json!({ "providers": providers }))
            }
        }
    }

    fn resolve_ipc_file_path(&self, raw: &str, base_cwd: &PathBuf) -> PathBuf {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("~/")
            && let Some(home) = dirs::home_dir()
        {
            return home.join(rest);
        }
        let p = PathBuf::from(trimmed);
        if p.is_relative() {
            base_cwd.join(p)
        } else {
            p
        }
    }

    fn handle_browser_ipc_request(
        &mut self,
        req: BrowserIpcRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply_tx = req.reply_tx;
        let (caller_tab, caller_pane) = self.resolve_browser_caller_context(
            req.caller_pane_id.as_deref(),
            req.caller_tab_id.as_deref(),
        );
        match req.command {
            BrowserCommand::Open { url, mode, pane_id } => {
                if pane_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx)
                    {
                        Ok(Some(existing_pid)) => {
                            if let Some(ent) = self.browser_panes.get(&existing_pid).cloned() {
                                ent.update(cx, |v, cx| {
                                    v.mark_agent_action("Navigating", cx);
                                    v.navigate(&url, window, cx);
                                });
                                let summary = ent.read(cx).summary();
                                let _ = reply_tx.send(BrowserResponse::ok(
                                    serde_json::to_value(summary).unwrap_or_default(),
                                ));
                                return;
                            }
                        }
                        Err(err) => {
                            let _ = reply_tx.send(BrowserResponse::err(err));
                            return;
                        }
                        Ok(None) => {}
                    }
                }
                let pid = self.open_browser_pane_for_caller(
                    url,
                    mode,
                    caller_tab,
                    caller_pane,
                    window,
                    cx,
                );
                if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                    ent.update(cx, |v, cx| v.mark_agent_action("Agent opened", cx));
                    let summary = ent.read(cx).summary();
                    let _ = reply_tx.send(BrowserResponse::ok(
                        serde_json::to_value(summary).unwrap_or_default(),
                    ));
                } else {
                    let _ = reply_tx.send(BrowserResponse::err("Failed to open browser pane"));
                }
            }
            BrowserCommand::Navigate { url, pane_id } => {
                let resolved =
                    match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx)
                    {
                        Ok(Some(pid)) => pid,
                        Ok(None) => self.open_browser_pane_for_caller(
                            url.clone(),
                            BrowserPlacement::Pane,
                            caller_tab,
                            caller_pane,
                            window,
                            cx,
                        ),
                        Err(err) => {
                            let _ = reply_tx.send(BrowserResponse::err(err));
                            return;
                        }
                    };
                if let Some(ent) = self.browser_panes.get(&resolved).cloned() {
                    ent.update(cx, |v, cx| {
                        v.mark_agent_action("Navigating", cx);
                        v.navigate(&url, window, cx);
                    });
                    let summary = ent.read(cx).summary();
                    let _ = reply_tx.send(BrowserResponse::ok(
                        serde_json::to_value(summary).unwrap_or_default(),
                    ));
                } else {
                    let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                }
            }
            BrowserCommand::Snapshot { pane_id, max_chars } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_snapshot(max_chars.unwrap_or(4000), reply_tx, cx)
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err(
                            "No browser pane open. Call browser_open first.",
                        ));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Click {
                selector,
                text,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| v.rpc_click(selector, text, reply_tx, cx));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Type {
                selector,
                text,
                clear,
                submit,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_type(
                                    &selector,
                                    &text,
                                    clear.unwrap_or(true),
                                    submit.unwrap_or(false),
                                    reply_tx,
                                    cx,
                                )
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Scroll {
                dx,
                dy,
                selector,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_scroll(
                                    dx.unwrap_or(0.0),
                                    dy.unwrap_or(400.0),
                                    selector,
                                    reply_tx,
                                    cx,
                                )
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Eval { script, pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| v.rpc_eval(&script, reply_tx, cx));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Back { pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.mark_agent_action("Back", cx);
                                v.go_back(cx);
                            });
                            let _ =
                                reply_tx.send(BrowserResponse::ok(serde_json::json!({"ok": true})));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Forward { pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.mark_agent_action("Forward", cx);
                                v.go_forward(cx);
                            });
                            let _ =
                                reply_tx.send(BrowserResponse::ok(serde_json::json!({"ok": true})));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Reload { pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.mark_agent_action("Reloading", cx);
                                v.reload(cx);
                            });
                            let _ =
                                reply_tx.send(BrowserResponse::ok(serde_json::json!({"ok": true})));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::SetMode { mode, pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if mode.eq_ignore_ascii_case("pip") {
                            self.pop_out_pane_to_pip(pid, window, cx);
                        } else if self.pip_pane.as_ref().is_some_and(|p| p.pane_id == pid) {
                            self.dock_pip_to_split(window, cx);
                        }
                        let _ = reply_tx.send(BrowserResponse::ok(
                            serde_json::json!({"pane_id": pid.0.to_string(), "mode": mode}),
                        ));
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Close { pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if self.pip_pane.as_ref().is_some_and(|p| p.pane_id == pid) {
                            self.close_pip_pane(cx);
                        } else {
                            self.close_pane_by_id(pid, window, cx);
                        }
                        let _ = reply_tx.send(BrowserResponse::ok(
                            serde_json::json!({"closed": pid.0.to_string()}),
                        ));
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::List => {
                let mut seen: HashSet<PaneId> = HashSet::new();
                let mut panes: Vec<BrowserPaneSummary> = self
                    .browser_panes
                    .iter()
                    .map(|(&pid, e)| {
                        seen.insert(pid);
                        e.read(cx).summary()
                    })
                    .collect();
                for tab in &self.workspace.tabs {
                    for (&pid, info) in &tab.panes {
                        if seen.contains(&pid) {
                            continue;
                        }
                        if let PaneKind::Browser { url } = &info.kind {
                            seen.insert(pid);
                            panes.push(BrowserPaneSummary {
                                pane_id: pid.0.to_string(),
                                url: url.clone(),
                                title: info
                                    .title
                                    .clone()
                                    .unwrap_or_else(|| term_core::display_label_for_url(url)),
                                mode: BrowserPlacement::Pane,
                                loading: false,
                            });
                        }
                    }
                }
                let _ = reply_tx.send(BrowserResponse::ok(
                    serde_json::json!({"panes": panes}),
                ));
            }
            BrowserCommand::Screenshot { pane_id, full_page } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_screenshot(full_page.unwrap_or(false), reply_tx, cx)
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Press {
                key,
                modifiers,
                selector,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_press(&key, &modifiers, selector, reply_tx, cx)
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::SelectOption {
                selector,
                value,
                label,
                index,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_select_option(&selector, value, label, index, reply_tx, cx)
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::WaitForSelector {
                selector,
                state,
                timeout_ms,
                pane_id,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_wait_for_selector(
                                    &selector,
                                    state,
                                    timeout_ms.unwrap_or(5000),
                                    reply_tx,
                                    cx,
                                )
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Console {
                pane_id,
                clear,
                level,
            } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| {
                                v.rpc_console(clear.unwrap_or(false), level, reply_tx, cx)
                            });
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
            BrowserCommand::Batch { steps, pane_id } => {
                match self.resolve_target_browser_pane(pane_id.as_deref(), caller_tab, window, cx) {
                    Ok(Some(pid)) => {
                        if let Some(ent) = self.browser_panes.get(&pid).cloned() {
                            ent.update(cx, |v, cx| v.rpc_batch(steps, reply_tx, cx));
                        } else {
                            let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                        }
                    }
                    Ok(None) => {
                        let _ = reply_tx.send(BrowserResponse::err("No browser pane open"));
                    }
                    Err(err) => {
                        let _ = reply_tx.send(BrowserResponse::err(err));
                    }
                }
            }
        }
    }

    /// Ensures native WKWebView children are visible ONLY for active, non-minimized,
    /// unoccluded browser panes so native NSViews never bleed over Command Palette,
    /// Marketplaces, Context Menus, or inactive tabs.
    fn sync_browser_webview_visibility(&self, cx: &App) {
        let occluded = self.overlay != ActiveOverlay::None
            || self.pane_menu.is_some()
            || self.tab_menu.is_some()
            || self.rename_tab.tab_id.is_some();

        let mut visible_ids: HashSet<PaneId> = HashSet::new();
        if !occluded {
            if let Some(tab) = self.workspace.active_tab() {
                if let Some(max_id) = tab.maximized_pane {
                    visible_ids.insert(max_id);
                } else {
                    for pid in tab.root.pane_ids() {
                        visible_ids.insert(pid);
                    }
                }
            }
            if let Some(pip) = &self.pip_pane
                && !pip.minimized
            {
                visible_ids.insert(pip.pane_id);
            }
        }

        for (pid, ent) in &self.browser_panes {
            ent.read(cx).set_native_visible(visible_ids.contains(pid));
        }
    }

    fn render_pip_overlay(
        &mut self,
        settings: &AppSettings,
        tokens: &ThemeTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pip = self.pip_pane.clone()?;
        let is_dark = tokens.is_dark;
        let hover_bg = tokens.hover_bg;

        let bottom_inset = match settings.layout {
            LayoutMode::Dock => 60.0,
            LayoutMode::Focus => 40.0,
            _ => 16.0,
        };
        let top_inset = match settings.layout {
            LayoutMode::Float => 58.0,
            LayoutMode::Studio => 46.0,
            _ => 16.0,
        };
        let right_inset = self.effective_right_rail_inset_px(settings);
        let left_inset = self.effective_left_rail_inset_px(settings);

        let title_str = pip.info.display_name();
        let (ico, ico_col) = match &pip.info.kind {
            PaneKind::Browser { .. } => (IconName::Globe, tokens.accent),
            PaneKind::Agent { agent, .. } => (IconName::Sparkles, rgb_hex(agent.accent_hex())),
            PaneKind::SecretsVault => (IconName::ShieldCheck, tokens.accent),
            PaneKind::Memory => (IconName::Brain, tokens.accent),
            PaneKind::DiffReview { .. } => (IconName::FileDiff, tokens.accent),
            PaneKind::FilePreview { path } => {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                language_icon_and_color(name, tokens)
            }
            _ => (IconName::Terminal, tokens.text_muted),
        };
        let agent_brand = match &pip.info.kind {
            PaneKind::Agent { agent, .. } => Some(*agent),
            _ => None,
        };
        let icon_el: AnyElement = if let Some(ag) = agent_brand {
            render_provider_svg(ag.brand_icon_key(), 12.0, rgb_hex(ag.accent_hex()))
                .into_any_element()
        } else {
            Icon::new(ico).size(px(12.0)).text_color(ico_col).into_any_element()
        };

        let anchor = |d: gpui_kit::Stateful<Div>| match pip.corner {
            PipCorner::BottomRight => d.bottom(px(bottom_inset)).right(px(right_inset)),
            PipCorner::BottomLeft => d.bottom(px(bottom_inset)).left(px(left_inset)),
            PipCorner::TopRight => d.top(px(top_inset)).right(px(right_inset)),
            PipCorner::TopLeft => d.top(px(top_inset)).left(px(left_inset)),
        };

        if pip.minimized {
            let pill = anchor(div().id("pip-minimized-pill").absolute())
                .h(px(34.0))
                .max_w(px(320.0))
                .px(px(10.0))
                .rounded_full()
                .bg(cx.theme().popover)
                .border_1()
                .border_color(tokens.border_strong)
                .shadow(floating_shadows(tokens.is_dark))
                .flex()
                .items_center()
                .gap(px(7.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .id("pip-pill-expand")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(p) = &mut this.pip_pane {
                                p.minimized = false;
                            }
                            cx.notify();
                        }))
                        .child(icon_el)
                        .child(
                            div()
                                .max_w(px(160.0))
                                .truncate()
                                .text_size(px(11.4))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(title_str),
                        ),
                )
                .child(self.pane_hdr_btn(
                    "pip-pill-dock".into(),
                    IconName::PanelRightOpen,
                    "Dock into split pane",
                    hover_bg,
                    tokens.text_muted,
                    cx.listener(|this, _, w, cx| this.dock_pip_to_split(w, cx)),
                ))
                .child(self.pane_hdr_btn(
                    "pip-pill-close".into(),
                    IconName::X,
                    "Close PiP window",
                    hover_bg,
                    tokens.text_muted,
                    cx.listener(|this, _, _, cx| this.close_pip_pane(cx)),
                ));
            return Some(pill.into_any_element());
        }

        let body_el: AnyElement = match pip.info.kind.clone() {
            PaneKind::Terminal => self
                .ensure_pane_spawned(pip.pane_id, window, cx)
                .into_any_element(),
            PaneKind::FilePreview { path } => self
                .ensure_preview_spawned(pip.pane_id, path, window, cx)
                .into_any_element(),
            PaneKind::Agent { agent, session_id } => self
                .ensure_agent_spawned(
                    pip.pane_id,
                    agent,
                    pip.info.cwd.clone(),
                    session_id,
                    false,
                    None,
                    window,
                    cx,
                )
                .into_any_element(),
            PaneKind::Browser { url } => self
                .ensure_browser_spawned(pip.pane_id, url, true, window, cx)
                .into_any_element(),
            PaneKind::SecretsVault => self
                .ensure_secrets_spawned(pip.pane_id, window, cx)
                .into_any_element(),
            PaneKind::Memory => self
                .ensure_memory_spawned(pip.pane_id, pip.info.cwd.clone(), window, cx)
                .into_any_element(),
            PaneKind::UsageInsights => self
                .ensure_usage_spawned(pip.pane_id, window, cx)
                .into_any_element(),
            PaneKind::Automations => self
                .ensure_automations_spawned(pip.pane_id, pip.info.cwd.clone(), window, cx)
                .into_any_element(),
            PaneKind::DiffReview {
                repo_root,
                focus_path,
                agent_pane_id,
            } => {
                let mode = if let Some(aid) = agent_pane_id {
                    DiffReviewMode::AgentReview { agent_pane_id: aid }
                } else {
                    DiffReviewMode::Git(GitDiffScope::WorkingTree)
                };
                self.ensure_diff_review_spawned(
                    pip.pane_id,
                    repo_root,
                    mode,
                    focus_path,
                    agent_pane_id,
                    window,
                    cx,
                )
                .into_any_element()
            }
            PaneKind::Settings => render_settings_pane(self, pip.pane_id, false, window, cx),
        };

        let cur_corner = pip.corner;
        let cur_w = pip.width;
        let cur_h = pip.height;
        let resize_handle = div()
            .id("pip-resize-grip")
            .w(px(16.0))
            .h(px(16.0))
            .rounded(px(4.0))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(|w, cx| Tooltip::new("Drag to resize floating window").build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                    this.resizing_pip = Some(ActivePipResize {
                        start_x: f32::from(ev.position.x),
                        start_y: f32::from(ev.position.y),
                        start_w: cur_w,
                        start_h: cur_h,
                        corner: cur_corner,
                    });
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(1.5))
                    .bg(if is_dark {
                        gpui_kit::Hsla::white().opacity(0.28)
                    } else {
                        gpui_kit::Hsla::black().opacity(0.24)
                    }),
            );

        let win = anchor(div().id("pip-floating-window").absolute())
            .w(px(cur_w))
            .h(px(cur_h))
            .rounded(px(12.0))
            .bg(cx.theme().popover)
            .border_1()
            .border_color(tokens.border_strong)
            .shadow(floating_shadows(tokens.is_dark))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Sleek PiP Title Bar
            .child(
                div()
                    .h(px(30.0))
                    .flex_none()
                    .px(px(8.0))
                    .bg(tokens.pane_header_bg)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(resize_handle)
                            .child(icon_el)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.2))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text)
                                    .child(title_str),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(self.pane_hdr_btn(
                                "pip-cycle-corner".into(),
                                IconName::Pin,
                                "Move corner (Bottom-Right → Left → Top)",
                                hover_bg,
                                tokens.text_muted,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(p) = &mut this.pip_pane {
                                        p.corner = p.corner.next();
                                        let lbl = p.corner.label();
                                        this.show_toast(format!("PiP moved to {lbl}"), cx);
                                    }
                                }),
                            ))
                            .child(self.pane_hdr_btn(
                                "pip-minimize".into(),
                                IconName::Minimize2,
                                "Minimize to corner pill",
                                hover_bg,
                                tokens.text_muted,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(p) = &mut this.pip_pane {
                                        p.minimized = true;
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(self.pane_hdr_btn(
                                "pip-dock".into(),
                                IconName::PanelRightOpen,
                                "Dock back into split pane",
                                hover_bg,
                                tokens.text_muted,
                                cx.listener(|this, _, w, cx| this.dock_pip_to_split(w, cx)),
                            ))
                            .child(self.pane_hdr_btn(
                                "pip-close".into(),
                                IconName::X,
                                "Close floating pane",
                                hover_bg,
                                tokens.text_muted,
                                cx.listener(|this, _, _, cx| this.close_pip_pane(cx)),
                            )),
                    ),
            )
            // Live Pane Content
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body_el));

        Some(win.into_any_element())
    }

    pub fn open_omp_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_agent = cx.global::<AppThemeState>().settings.agent_default_kind;
        self.open_agent_kind(default_agent, window, cx);
    }

    pub fn open_agent_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id()
            && let Some(agent) = self.agent_panes.get(&pid).cloned()
        {
            agent.update(cx, |v, cx| v.open_history_overlay(window, cx));
            return;
        }
        self.dock_plus_menu_open = false;
        self.overlay = ActiveOverlay::CommandPalette;
        let root = self.files.root_dir.clone();
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.command_palette.prepare_open_with_filter(
            &root,
            show_hidden,
            PaletteFilter::History,
            window,
            cx,
        );
        cx.notify();
    }

    pub fn open_agent_in_split(
        &mut self,
        agent: AgentKind,
        cwd: PathBuf,
        session_id: Option<String>,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((pid, fallback_cwd)) =
            self.workspace.open_agent_pane(axis, agent, session_id.clone())
        {
            let target_cwd = if cwd.is_dir() { cwd } else { fallback_cwd };
            self.ensure_agent_spawned(
                pid,
                agent,
                target_cwd,
                session_id,
                false,
                None,
                window,
                cx,
            );
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn open_agent_kind(
        &mut self,
        agent: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = cx.global::<AppThemeState>().settings.agent_interface_mode;
        match mode {
            AgentInterfaceMode::AcpFrontend => self.open_agent_acp_pane(agent, None, window, cx),
            AgentInterfaceMode::CliTerminal => self.open_agent_cli_pane(agent, None, window, cx),
        }
    }

    pub fn open_agent_acp_pane(
        &mut self,
        agent: AgentKind,
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = cx.global::<AppThemeState>().settings.agent_open_placement;

        if placement == AgentOpenPlacement::NewTab {
            let cwd = self.workspace.focused_cwd();
            let (_tid, old_id) = self.workspace.create_tab(cwd);
            if let Some((new_id, agent_cwd)) = self
                .workspace
                .convert_pane_to_agent(old_id, agent, session_id.clone())
            {
                self.ensure_agent_spawned(
                    new_id,
                    agent,
                    agent_cwd,
                    session_id,
                    false,
                    None,
                    window,
                    cx,
                );
                self.focus_active_pane(window, cx);
                self.schedule_session_save(cx);
                cx.notify();
                return;
            }
        }

        let single_empty_terminal = placement == AgentOpenPlacement::Replace
            && self.workspace.active_tab().is_some_and(|tab| {
                if tab.root.pane_count() != 1 {
                    return false;
                }
                let Some(pid) = tab.root.pane_ids().into_iter().next() else {
                    return false;
                };
                let is_term = tab
                    .panes
                    .get(&pid)
                    .is_some_and(|info| matches!(info.kind, PaneKind::Terminal));
                is_term
                    && self
                        .panes
                        .get(&pid)
                        .is_none_or(|p| !p.read(cx).engine.has_user_input())
            });

        if single_empty_terminal
            && let Some(old_id) = self.workspace.focused_pane_id()
            && let Some((new_id, cwd)) = self
                .workspace
                .convert_pane_to_agent(old_id, agent, session_id.clone())
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            self.ensure_agent_spawned(new_id, agent, cwd, session_id, false, None, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

        if let Some((pid, cwd)) = self
            .workspace
            .open_agent_pane(SplitAxis::Horizontal, agent, session_id.clone())
        {
            self.ensure_agent_spawned(pid, agent, cwd, session_id, false, None, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn open_agent_cli_pane(
        &mut self,
        agent: AgentKind,
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let bin = resolve_agent_binary(agent, settings.agent_binary_override(agent));
        let focus_cwd = self.workspace.focused_cwd();
        let enabled_mcp: Vec<String> = discover_mcp_servers_with_enabled(
            Some(&focus_cwd),
            &settings.agent_custom_mcp_servers,
            &settings.agent_disabled_mcp_servers,
            &settings.agent_enabled_mcp_servers,
        )
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| m.name)
        .collect();
        let cmd = build_agent_cli_command_with_mcp(
            agent,
            bin.as_deref(),
            session_id.as_deref(),
            Some(&enabled_mcp),
        );
        let placement = settings.agent_open_placement;

        let target_pid = if placement == AgentOpenPlacement::NewTab {
            let cwd = self.workspace.focused_cwd();
            let (_tid, pid) = self.workspace.create_tab(cwd);
            pid
        } else {
            let single_empty_terminal = if placement == AgentOpenPlacement::Replace {
                self.workspace.active_tab().and_then(|tab| {
                    if tab.root.pane_count() != 1 {
                        return None;
                    }
                    let pid = tab.root.pane_ids().into_iter().next()?;
                    let is_term = tab
                        .panes
                        .get(&pid)
                        .is_some_and(|info| matches!(info.kind, PaneKind::Terminal));
                    if is_term
                        && self
                            .panes
                            .get(&pid)
                            .is_none_or(|p| !p.read(cx).engine.has_user_input())
                    {
                        Some(pid)
                    } else {
                        None
                    }
                })
            } else {
                None
            };

            if let Some(pid) = single_empty_terminal {
                pid
            } else if let Some((pid, _)) = self.workspace.split_focused(SplitAxis::Horizontal) {
                pid
            } else {
                return;
            }
        };

        let pane = self.ensure_pane_spawned(target_pid, window, cx);
        let line = format!("{cmd}\r");
        pane.read(cx).engine.write_bytes(line.as_bytes());
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    pub fn return_agent_pane_to_terminal(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((new_pid, _cwd)) = self.workspace.convert_pane_to_terminal(pane_id) {
            self.agent_panes.remove(&pane_id);
            self.agent_subs.remove(&pane_id);
            self.ensure_pane_spawned(new_pid, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn switch_agent_pane_to_cli(
        &mut self,
        pane_id: PaneId,
        agent: AgentKind,
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let bin = resolve_agent_binary(agent, settings.agent_binary_override(agent));
        let focus_cwd = self.pane_cwd(pane_id);
        let enabled_mcp: Vec<String> = discover_mcp_servers_with_enabled(
            Some(&focus_cwd),
            &settings.agent_custom_mcp_servers,
            &settings.agent_disabled_mcp_servers,
            &settings.agent_enabled_mcp_servers,
        )
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| m.name)
        .collect();
        let cmd = build_agent_cli_command_with_mcp(
            agent,
            bin.as_deref(),
            session_id.as_deref(),
            Some(&enabled_mcp),
        );

        if let Some((new_pid, _cwd)) = self.workspace.convert_pane_to_terminal(pane_id) {
            self.agent_panes.remove(&pane_id);
            self.agent_subs.remove(&pane_id);
            let pane = self.ensure_pane_spawned(new_pid, window, cx);
            let line = format!("{cmd}\r");
            pane.read(cx).engine.write_bytes(line.as_bytes());
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            self.show_toast(
                format!("Switched pane to {} CLI", agent.display_name()),
                cx,
            );
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn launch_agent_visual_from_terminal(
        &mut self,
        pane_id: PaneId,
        agent: AgentKind,
        initial_prompt: Option<String>,
        resume_session_id: Option<String>,
        continue_latest: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((new_pid, cwd)) =
            self.workspace
                .convert_pane_to_agent(pane_id, agent, resume_session_id.clone())
        {
            self.panes.remove(&pane_id);
            self.pane_subs.remove(&pane_id);
            self.ensure_agent_spawned(
                new_pid,
                agent,
                cwd,
                resume_session_id,
                continue_latest,
                initial_prompt,
                window,
                cx,
            );
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn toggle_agent_interface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            match self.pane_kind(pid) {
                PaneKind::Agent { agent, .. } => {
                    let (live_agent, sid) = self
                        .agent_panes
                        .get(&pid)
                        .map(|ap| {
                            let view = ap.read(cx);
                            (view.agent_kind, view.session_id())
                        })
                        .unwrap_or((agent, None));
                    self.switch_agent_pane_to_cli(pid, live_agent, sid, window, cx);
                    return;
                }
                PaneKind::Terminal => {
                    let title = self.pane_title(pid);
                    let detected_agent = detect_agent_name(&title, None)
                        .and_then(AgentKind::from_detected_name)
                        .unwrap_or_else(|| {
                            cx.global::<AppThemeState>().settings.agent_default_kind
                        });
                    if let Some((new_pid, cwd)) =
                        self.workspace
                            .convert_pane_to_agent(pid, detected_agent, None)
                    {
                        self.panes.remove(&pid);
                        self.pane_subs.remove(&pid);
                        self.mutate_settings(
                            |s| s.agent_interface_mode = AgentInterfaceMode::AcpFrontend,
                            cx,
                        );
                        self.ensure_agent_spawned(
                            new_pid,
                            detected_agent,
                            cwd,
                            None,
                            false,
                            None,
                            window,
                            cx,
                        );
                        self.focus_active_pane(window, cx);
                        self.schedule_session_save(cx);
                        self.show_toast(
                            format!("Switched to {} Visual Agent", detected_agent.display_name()),
                            cx,
                        );
                        cx.notify();
                        return;
                    }
                }
                _ => {}
            }
        }
        let next = cx
            .global::<AppThemeState>()
            .settings
            .agent_interface_mode
            .toggle();
        self.mutate_settings(|s| s.agent_interface_mode = next, cx);
        self.show_toast(format!("Agent interface: {}", next.label()), cx);
        self.open_omp_agent(window, cx);
    }

    fn ensure_pane_spawned(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalPaneView> {
        if let Some(existing) = self.panes.get(&pane_id) {
            return existing.clone();
        }
        let cwd = self.pane_cwd(pane_id);
        let tab_id = self
            .tab_id_for_pane(pane_id)
            .unwrap_or(self.workspace.active_tab_id);
        let notify_sock = self.notify_socket_path.clone();
        let entity = cx.new(|cx| TerminalPaneView::new(pane_id, tab_id, notify_sock, cwd, window, cx));
        let sub = cx.subscribe_in(&entity, window, Self::on_terminal_event);
        self.pane_subs.insert(pane_id, sub);
        self.panes.insert(pane_id, entity.clone());
        entity
    }

    pub fn tab_id_for_pane_pub(&self, pane_id: PaneId) -> Option<TabId> {
        self.tab_id_for_pane(pane_id)
    }

    fn tab_id_for_pane(&self, pane_id: PaneId) -> Option<TabId> {
        self.workspace
            .tabs
            .iter()
            .find(|t| t.panes.contains_key(&pane_id))
            .map(|t| t.id)
    }

    fn tab_label_for(&self, tab_id: TabId) -> Option<String> {
        self.workspace
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.display_title())
    }

    fn detect_agent_for_pane(&self, pane_id: PaneId) -> Option<String> {
        let title = self.pane_title(pane_id);
        detect_agent_name(&title, None).map(str::to_string)
    }

    fn on_terminal_event(
        &mut self,
        _emitter: &Entity<TerminalPaneView>,
        event: &TerminalPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.clone() {
            TerminalPaneEvent::Focused(pane_id) => {
                let read_changed = self.notifications.mark_pane_read(pane_id);
                if self.workspace.focus_pane(pane_id) {
                    self.sync_files_root_to_active_pane(cx);
                    cx.notify();
                } else if read_changed {
                    cx.notify();
                }
            }
            TerminalPaneEvent::CwdChanged { pane_id, cwd } => {
                self.workspace.update_pane_cwd(pane_id, cwd);
                if self.workspace.focused_pane_id() == Some(pane_id) {
                    self.sync_files_root_to_active_pane(cx);
                }
                self.schedule_session_save(cx);
                cx.notify();
            }
            TerminalPaneEvent::TitleChanged { pane_id, title } => {
                self.workspace.update_pane_title(pane_id, title);
                cx.notify();
            }
            TerminalPaneEvent::Bell { pane_id } => {
                self.handle_pane_bell(pane_id, window, cx);
            }
            TerminalPaneEvent::Notification {
                pane_id,
                title,
                body,
                urgency,
            } => {
                self.handle_osc_notification(pane_id, title, body, urgency, window, cx);
            }
            TerminalPaneEvent::Progress {
                pane_id,
                state,
                percent,
            } => {
                self.handle_pane_progress(pane_id, state, percent, window, cx);
            }
            TerminalPaneEvent::OpenUrl(url) => {
                let _ = std::process::Command::new("/usr/bin/open")
                    .arg(&url)
                    .spawn();
                self.show_toast("Opened URL in browser".into(), cx);
            }
            TerminalPaneEvent::OpenFileAtLine { path, line } => {
                self.open_file_at_line_in_viewer(path, line, window, cx);
            }
            TerminalPaneEvent::LaunchAgentVisual {
                pane_id,
                agent,
                initial_prompt,
                resume_session_id,
                continue_latest,
            } => {
                self.launch_agent_visual_from_terminal(
                    pane_id,
                    agent,
                    initial_prompt,
                    resume_session_id,
                    continue_latest,
                    window,
                    cx,
                );
            }
            TerminalPaneEvent::Exited { pane_id, exit_code } => {
                self.handle_pane_exit_notification(pane_id, exit_code, window, cx);
                let close = cx.global::<AppThemeState>().settings.close_on_exit;
                let should_close = match close {
                    CloseOnExit::AlwaysClose => true,
                    CloseOnExit::CloseIfClean => exit_code == Some(0),
                    CloseOnExit::KeepOpen => false,
                };
                if should_close {
                    self.close_pane_by_id(pane_id, window, cx);
                } else {
                    self.show_toast(
                        format!(
                            "Process exited ({})",
                            exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
                        ),
                        cx,
                    );
                }
            }
            TerminalPaneEvent::ContextMenu { pane_id, position } => {
                self.open_pane_context_menu(pane_id, position, cx);
            }
        }
    }

    // ── Agent & Terminal Notification Engine ─────────────────────────────

    fn handle_osc_notification(
        &mut self,
        pane_id: PaneId,
        title: Option<String>,
        body: String,
        urgency: OscUrgency,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = self.detect_agent_for_pane(pane_id).or_else(|| {
            title
                .as_deref()
                .and_then(|t| detect_agent_name(t, None))
                .or_else(|| detect_agent_name(&body, None))
                .map(str::to_string)
        });
        let resolved_title = title.unwrap_or_else(|| {
            agent
                .as_deref()
                .map(|a| format!("{a} notification"))
                .unwrap_or_else(|| self.pane_title(pane_id))
        });
        let kind = classify_notification_kind(&resolved_title, &body, None, urgency);
        let cwd = Some(self.pane_cwd(pane_id).display().to_string());
        self.ingest_notification(
            Some(pane_id),
            self.tab_id_for_pane(pane_id),
            agent,
            kind,
            NotificationOrigin::Osc,
            truncate_chars(&resolved_title, 120),
            truncate_chars(&body, 220),
            cwd,
            false,
            window,
            cx,
        );
    }

    fn handle_pane_bell(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        if !settings.notifications.enabled
            || !settings.notifications.promote_agent_bell
            || settings.bell_behavior == BellBehavior::Silent
        {
            return;
        }
        let is_focused = self.workspace.focused_pane_id() == Some(pane_id) && window.is_window_active();
        let agent = self.detect_agent_for_pane(pane_id);
        // Only promote BEL when the pane is unfocused/background OR running a detected coding agent.
        if is_focused && agent.is_none() {
            return;
        }
        let title = match &agent {
            Some(a) => format!("{a} needs attention"),
            None => format!("Bell in {}", self.pane_title(pane_id)),
        };
        let body = if agent.is_some() {
            format!("Terminal alert in {}", self.pane_title(pane_id))
        } else {
            String::new()
        };
        let kind = if agent.is_some() {
            NotificationKind::NeedsInput
        } else {
            NotificationKind::Info
        };
        let cwd = Some(self.pane_cwd(pane_id).display().to_string());
        self.ingest_notification(
            Some(pane_id),
            self.tab_id_for_pane(pane_id),
            agent,
            kind,
            NotificationOrigin::Bell,
            title,
            body,
            cwd,
            false,
            window,
            cx,
        );
    }

    fn handle_pane_progress(
        &mut self,
        pane_id: PaneId,
        state: u8,
        percent: Option<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // OSC 9;4 states: 2 = error, 4 = paused / needs attention
        let (kind, verb) = match state {
            2 => (NotificationKind::Error, "reported an error"),
            4 => (NotificationKind::NeedsInput, "is waiting for input"),
            _ => return,
        };
        let agent = self.detect_agent_for_pane(pane_id);
        let subject = agent
            .clone()
            .unwrap_or_else(|| self.pane_title(pane_id));
        let title = format!("{subject} {verb}");
        let body = percent
            .map(|p| format!("Stopped at {p}% in {}", self.pane_title(pane_id)))
            .unwrap_or_else(|| format!("Check {}", self.pane_title(pane_id)));
        let cwd = Some(self.pane_cwd(pane_id).display().to_string());
        self.ingest_notification(
            Some(pane_id),
            self.tab_id_for_pane(pane_id),
            agent,
            kind,
            NotificationOrigin::Osc,
            title,
            body,
            cwd,
            false,
            window,
            cx,
        );
    }

    fn handle_pane_exit_notification(
        &mut self,
        pane_id: PaneId,
        exit_code: Option<i32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = &cx.global::<AppThemeState>().settings;
        if !settings.notifications.enabled || !settings.notifications.notify_on_background_exit {
            return;
        }
        let is_focused =
            self.workspace.focused_pane_id() == Some(pane_id) && window.is_window_active();
        if is_focused {
            return;
        }
        let agent = self.detect_agent_for_pane(pane_id);
        let is_err = exit_code.is_some_and(|c| c != 0);
        if !is_err && agent.is_none() {
            return;
        }
        let label = agent.clone().unwrap_or_else(|| self.pane_title(pane_id));
        let (kind, title, body) = if is_err {
            (
                NotificationKind::Error,
                format!("{label} exited with code {}", exit_code.unwrap_or(1)),
                format!("Background session stopped in {}", self.pane_title(pane_id)),
            )
        } else {
            (
                NotificationKind::Completed,
                format!("{label} session finished"),
                format!("Exited cleanly in {}", self.pane_title(pane_id)),
            )
        };
        let cwd = Some(self.pane_cwd(pane_id).display().to_string());
        self.ingest_notification(
            Some(pane_id),
            self.tab_id_for_pane(pane_id),
            agent,
            kind,
            NotificationOrigin::ProcessExit,
            title,
            body,
            cwd,
            false,
            window,
            cx,
        );
    }

    fn handle_incoming_shell_command(
        &mut self,
        cmd: ShellCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match cmd {
            ShellCommand::OpenSkillsMarketplace { query, source, cwd } => {
                cx.activate(true);
                let cwd_path = cwd.map(PathBuf::from);
                self.open_skills_marketplace(query, source, cwd_path, window, cx);
            }
            ShellCommand::OpenMcpMarketplace {
                query,
                category,
                cwd,
            } => {
                cx.activate(true);
                let cwd_path = cwd.map(PathBuf::from);
                self.open_mcp_marketplace(query, category, cwd_path, window, cx);
            }
        }
    }

    pub fn open_skills_overlay_flag(&mut self) {
        self.dock_plus_menu_open = false;
        self.overlay = ActiveOverlay::SkillsMarketplace;
    }

    pub fn open_mcp_overlay_flag(&mut self) {
        self.dock_plus_menu_open = false;
        self.overlay = ActiveOverlay::McpMarketplace;
    }

    pub fn is_skills_marketplace_open(&self) -> bool {
        self.overlay == ActiveOverlay::SkillsMarketplace
    }

    pub fn is_mcp_marketplace_open(&self) -> bool {
        self.overlay == ActiveOverlay::McpMarketplace
    }

    pub fn toggle_skills_marketplace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::SkillsMarketplace {
            self.close_overlays(window, cx);
        } else {
            self.open_skills_marketplace(None, None, None, window, cx);
        }
    }

    pub fn toggle_mcp_marketplace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::McpMarketplace {
            self.close_overlays(window, cx);
        } else {
            self.open_mcp_marketplace(None, None, None, window, cx);
        }
    }

    fn handle_incoming_hook_payload(
        &mut self,
        payload: IncomingHookPayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut pane_id = payload
            .parsed_pane_id()
            .filter(|pid| self.tab_id_for_pane(*pid).is_some());
        let mut tab_id = payload
            .parsed_tab_id()
            .filter(|tid| self.workspace.tabs.iter().any(|t| t.id == *tid));

        // If hook didn't inherit TERMEMU_PANE_ID (e.g. external subshell), match by cwd.
        if pane_id.is_none()
            && let Some(cwd_str) = payload.cwd.as_deref()
        {
            let target_path = PathBuf::from(cwd_str);
            if let Some((tid, pid)) = self.workspace.tabs.iter().find_map(|t| {
                t.panes
                    .iter()
                    .find(|(_, info)| info.cwd == target_path)
                    .map(|(pid, _)| (t.id, *pid))
            }) {
                tab_id = Some(tid);
                pane_id = Some(pid);
            }
        }
        if tab_id.is_none() {
            tab_id = pane_id.and_then(|pid| self.tab_id_for_pane(pid));
        }
        if pane_id.is_none()
            && let Some(tid) = tab_id
        {
            pane_id = self
                .workspace
                .tabs
                .iter()
                .find(|t| t.id == tid)
                .map(|t| t.focused_pane);
        }

        let agent = payload.agent.clone().or_else(|| {
            pane_id.and_then(|pid| self.detect_agent_for_pane(pid))
        });
        let kind = payload.kind.unwrap_or_else(|| {
            classify_notification_kind(
                &payload.title,
                &payload.body,
                payload.event.as_deref(),
                OscUrgency::Normal,
            )
        });
        let title = if payload.title.trim().is_empty() {
            agent
                .as_deref()
                .map(|a| format!("{a} notification"))
                .unwrap_or_else(|| "Agent notification".to_string())
        } else {
            truncate_chars(&payload.title, 120)
        };
        let body = truncate_chars(&payload.body, 220);

        self.ingest_notification(
            pane_id,
            tab_id,
            agent,
            kind,
            NotificationOrigin::AgentHook,
            title,
            body,
            payload.cwd,
            false,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn ingest_notification(
        &mut self,
        pane_id: Option<PaneId>,
        tab_id: Option<TabId>,
        agent: Option<String>,
        kind: NotificationKind,
        origin: NotificationOrigin,
        title: String,
        body: String,
        cwd: Option<String>,
        force_deliver: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ncfg = cx.global::<AppThemeState>().settings.notifications.clone();
        if !ncfg.enabled && !force_deliver {
            return;
        }
        let window_active = window.is_window_active();
        let viewing_target_pane = pane_id.is_some()
            && self.workspace.focused_pane_id() == pane_id
            && window_active
            && self.overlay == ActiveOverlay::None;

        let suppressed = !force_deliver && ncfg.suppress_focused_pane && viewing_target_pane;
        let muted = !force_deliver && ncfg.do_not_disturb;

        let resolved_tab_id = tab_id.or_else(|| pane_id.and_then(|p| self.tab_id_for_pane(p)));
        let tab_label = resolved_tab_id.and_then(|tid| self.tab_label_for(tid));
        let now = now_unix_ms();

        let pushed = self.notifications.push(
            pane_id,
            resolved_tab_id,
            tab_label.clone(),
            agent.clone(),
            kind,
            origin,
            title.clone(),
            body.clone(),
            cwd,
            suppressed,
            suppressed || muted || !ncfg.in_app_toasts,
            now,
        );
        if pushed.is_none() {
            return;
        }

        if !suppressed && !muted {
            if ncfg.in_app_toasts {
                self.schedule_toast_expiry(cx);
            }
            if !ncfg.sound.eq_ignore_ascii_case("off") {
                play_notification_sound(&ncfg.sound);
            }
            let send_os = ncfg.desktop_notifications
                && (!window_active || ncfg.desktop_when_focused || force_deliver);
            if send_os {
                let subtitle = match (&agent, &tab_label) {
                    (Some(a), Some(t)) => format!("{a} · {t}"),
                    (Some(a), None) => a.clone(),
                    (None, Some(t)) => t.clone(),
                    (None, None) => "TermEmu".to_string(),
                };
                crate::macos_notifications::deliver_macos_notification(
                    title,
                    subtitle,
                    body,
                    resolved_tab_id,
                    pane_id,
                );
            }
        }
        cx.notify();
    }

    fn schedule_toast_expiry(&mut self, cx: &mut Context<Self>) {
        self._notif_expiry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(DEFAULT_TOAST_DURATION_MS + 120))
                .await;
            let _ = this.update(cx, |_v, cx| {
                cx.notify();
            });
        }));
    }

    pub fn toggle_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        if self.overlay == ActiveOverlay::Notifications {
            self.close_overlays(window, cx);
        } else {
            self.agent_hook_statuses = detect_all_agent_hooks();
            self.overlay = ActiveOverlay::Notifications;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub fn open_notification_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_category = SettingsCategory::Notifications;
        self.open_settings_pane(window, cx);
    }

    pub fn open_agent_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_category = SettingsCategory::AgentsAndChat;
        self.refresh_agent_config_async(window, cx);
        self.open_settings_pane(window, cx);
    }

    pub fn refresh_agent_config_async(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.omp_config_loading {
            return;
        }
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        let omp_override_prov = omp_override.clone();
        self.omp_config_loading = true;
        self.omp_providers_loading = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (cfg, infra) = cx
                .background_executor()
                .spawn(async move {
                    term_core::invalidate_isolation_infra_cache();
                    (
                        load_omp_live_config(omp_override.as_deref()),
                        detect_isolation_infra(),
                    )
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.settings_controls
                    .sync_omp_from_config(&cfg, window, cx);
                view.omp_live_config = cfg;
                view.isolation_infra = infra;
                view.omp_config_loading = false;
                cx.notify();
            });
        })
        .detach();
        self.refresh_provider_snapshot_with_override(omp_override_prov, cx);
    }

    pub fn refresh_provider_snapshot_async(&mut self, cx: &mut Context<Self>) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_providers_loading = true;
        cx.notify();
        self.refresh_provider_snapshot_with_override(omp_override, cx);
    }

    fn refresh_provider_snapshot_with_override(
        &mut self,
        omp_override: Option<String>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { detect_provider_snapshot(omp_override.as_deref()) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.omp_provider_snapshot = snap;
                view.omp_providers_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn probe_omp_enum_async(&mut self, key: String, cx: &mut Context<Self>) {
        if self.omp_enum_options_cache.contains_key(&key)
            || self.omp_enum_loading_keys.contains(&key)
        {
            return;
        }
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_enum_loading_keys.insert(key.clone());
        cx.notify();
        let key_bg = key.clone();
        cx.spawn(async move |this, cx| {
            let opts = cx
                .background_executor()
                .spawn(async move { probe_omp_enum_options(omp_override.as_deref(), &key_bg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.omp_enum_loading_keys.remove(&key);
                view.omp_enum_options_cache.insert(key, opts);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_omp_dynamic_setting(
        &mut self,
        key: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_config_write_seq = self.omp_config_write_seq.wrapping_add(1);
        let write_seq = self.omp_config_write_seq;
        // Optimistic update on both curated fields and the dynamic catalog entry.
        self.apply_omp_optimistic_str(&key, &value);
        if let Some(entry) = self.omp_live_config.entries.iter_mut().find(|e| e.key == key) {
            entry.is_overridden = true;
            entry.value = match entry.value_type {
                OmpValueType::Boolean => serde_json::Value::Bool(value.eq_ignore_ascii_case("true")),
                OmpValueType::Number => serde_json::from_str::<serde_json::Value>(&value)
                    .unwrap_or_else(|_| serde_json::Value::String(value.clone())),
                OmpValueType::Array | OmpValueType::Record => {
                    serde_json::from_str::<serde_json::Value>(&value)
                        .unwrap_or_else(|_| serde_json::Value::String(value.clone()))
                }
                OmpValueType::Enum | OmpValueType::String => {
                    serde_json::Value::String(value.clone())
                }
            };
        }
        self.omp_all_edit_error = None;
        self.omp_config_loading = true;
        self.omp_config_status = Some((format!("Saving {key}…"), false));
        cx.notify();

        let key_bg = key.clone();
        let val_bg = value.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = set_omp_config_value(omp_override.as_deref(), &key_bg, &val_bg);
                    let fresh = load_omp_live_config(omp_override.as_deref());
                    (res, fresh)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.omp_config_write_seq != write_seq {
                    return;
                }
                let (res, fresh) = result;
                view.omp_live_config = fresh;
                view.omp_config_loading = false;
                match res {
                    Ok(()) => {
                        view.omp_all_edit_error = None;
                        if view.omp_all_editing_key.as_deref() == Some(key.as_str()) {
                            view.omp_all_editing_key = None;
                        }
                        view.omp_config_status = Some((format!("Saved {key} = {value}"), false));
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        view.omp_all_edit_error = Some(msg.clone());
                        view.omp_config_status = Some((msg, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn reset_omp_dynamic_setting(&mut self, key: String, cx: &mut Context<Self>) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_config_write_seq = self.omp_config_write_seq.wrapping_add(1);
        let write_seq = self.omp_config_write_seq;
        self.omp_all_edit_error = None;
        self.omp_config_loading = true;
        self.omp_config_status = Some((format!("Resetting {key}…"), false));
        cx.notify();

        let key_bg = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = reset_omp_config_value(omp_override.as_deref(), &key_bg);
                    let fresh = load_omp_live_config(omp_override.as_deref());
                    (res, fresh)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.omp_config_write_seq != write_seq {
                    return;
                }
                let (res, fresh) = result;
                view.omp_live_config = fresh;
                view.omp_config_loading = false;
                match res {
                    Ok(()) => {
                        if view.omp_all_editing_key.as_deref() == Some(key.as_str()) {
                            view.omp_all_editing_key = None;
                        }
                        view.omp_config_status = Some((format!("Reset {key} to default"), false));
                    }
                    Err(err) => {
                        view.omp_config_status = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn launch_omp_provider_login(
        &mut self,
        login_id: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        let bin = resolve_omp_binary(omp_override.as_deref())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "omp".to_string());
        let cmd = match login_id {
            Some(id) => format!("{bin} login {id}"),
            None => format!("{bin} login"),
        };
        self.run_command_in_terminal(cmd, window, cx);
    }

    pub fn toggle_omp_disabled_provider(
        &mut self,
        provider_id: &'static str,
        enable: bool,
        cx: &mut Context<Self>,
    ) {
        let mut disabled = self.omp_live_config.disabled_providers.clone();
        if enable {
            disabled.retain(|p| !p.eq_ignore_ascii_case(provider_id));
        } else if !disabled.iter().any(|p| p.eq_ignore_ascii_case(provider_id)) {
            disabled.push(provider_id.to_string());
        }
        let json = serde_json::to_string(&disabled).unwrap_or_else(|_| "[]".to_string());
        self.set_omp_dynamic_setting("disabledProviders".to_string(), json, cx);
    }

    pub fn apply_omp_optimistic(&mut self, key: &'static str, value: &str) {
        self.apply_omp_optimistic_str(key, value);
    }

    fn apply_omp_optimistic_str(&mut self, key: &str, value: &str) {
        let cfg = &mut self.omp_live_config;
        let parse_bool = |v: &str| v.eq_ignore_ascii_case("true");
        match key {
            "defaultThinkingLevel" => cfg.default_thinking_level = value.to_string(),
            "providers.autoThinkingMaxEffort" => {
                cfg.providers_auto_thinking_max_effort = value.to_string()
            }
            "tools.approvalMode" => cfg.approval_mode = value.to_string(),
            "steeringMode" => cfg.steering_mode = value.to_string(),
            "followUpMode" => cfg.follow_up_mode = value.to_string(),
            "edit.mode" => cfg.edit_mode = value.to_string(),
            "prewalk.enabled" => cfg.prewalk_enabled = parse_bool(value),
            "tier.google" => cfg.tier_google = value.to_string(),
            "tier.anthropic" => cfg.tier_anthropic = value.to_string(),
            "tier.openai" => cfg.tier_openai = value.to_string(),
            "providers.fireworksTier" => cfg.providers_fireworks_tier = value.to_string(),
            "providers.cacheRetention" => cfg.providers_cache_retention = value.to_string(),
            "providers.anthropic.cacheKeepalive" => {
                cfg.providers_anthropic_cache_keepalive = parse_bool(value)
            }
            "providers.openaiWebsockets" => cfg.providers_openai_websockets = value.to_string(),
            "providers.deltaTunnel" => cfg.providers_delta_tunnel = parse_bool(value),
            "compaction.enabled" => cfg.compaction_enabled = parse_bool(value),
            "compaction.thresholdPercent" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.compaction_threshold_percent = n.clamp(15, 95);
                }
            }
            "compaction.reserveTokens" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.compaction_reserve_tokens = n.clamp(2_048, 131_072);
                }
            }
            "compaction.keepRecentTokens" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.compaction_keep_recent_tokens = n.clamp(2_048, 131_072);
                }
            }
            "compaction.midTurnEnabled" => cfg.compaction_mid_turn_enabled = parse_bool(value),
            "compaction.autoContinue" => cfg.compaction_auto_continue = parse_bool(value),
            "compaction.supersedeReads" => cfg.compaction_supersede_reads = parse_bool(value),
            "compaction.dropUseless" => cfg.compaction_drop_useless = parse_bool(value),
            "extendedContext" => cfg.extended_context = parse_bool(value),
            "retry.enabled" => cfg.retry_enabled = parse_bool(value),
            "retry.maxRetries" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.retry_max_retries = n.clamp(0, 12);
                }
            }
            "retry.baseDelayMs" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.retry_base_delay_ms = n.clamp(250, 30_000);
                }
            }
            "lsp.enabled" => cfg.lsp_enabled = parse_bool(value),
            "lsp.diagnosticsOnWrite" => cfg.lsp_diagnostics_on_write = parse_bool(value),
            "plan.enabled" => cfg.plan_enabled = parse_bool(value),
            "todo.enabled" => cfg.todo_enabled = parse_bool(value),
            "todo.reminders" => cfg.todo_reminders = parse_bool(value),
            "web_search.enabled" => cfg.web_search_enabled = parse_bool(value),
            "astEdit.enabled" => cfg.ast_edit_enabled = parse_bool(value),
            "browser.enabled" => cfg.browser_enabled = parse_bool(value),
            "checkpoint.enabled" => cfg.checkpoint_enabled = parse_bool(value),
            "memory.backend" => cfg.memory_backend = value.to_string(),
            "task.maxConcurrency" => {
                if let Ok(n) = value.parse::<u32>() {
                    cfg.task_max_concurrency = n.clamp(1, 64);
                }
            }
            "task.isolation.enabled" => cfg.task_isolation_enabled = parse_bool(value),
            "disabledProviders" => {
                if let Ok(arr) = serde_json::from_str::<Vec<String>>(value) {
                    cfg.disabled_providers = arr;
                }
            }
            _ => {}
        }
        if let Some(entry) = cfg.entries.iter_mut().find(|e| e.key == key) {
            entry.is_overridden = true;
            entry.value = match entry.value_type {
                OmpValueType::Boolean => serde_json::Value::Bool(parse_bool(value)),
                OmpValueType::Number | OmpValueType::Array | OmpValueType::Record => {
                    serde_json::from_str::<serde_json::Value>(value)
                        .unwrap_or_else(|_| serde_json::Value::String(value.to_string()))
                }
                OmpValueType::Enum | OmpValueType::String => {
                    serde_json::Value::String(value.to_string())
                }
            };
        }
    }

    pub fn set_omp_setting(
        &mut self,
        key: &'static str,
        value: String,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_config_write_seq = self.omp_config_write_seq.wrapping_add(1);
        let write_seq = self.omp_config_write_seq;
        // Optimistic immediate UI sync for smooth dragging & click feedback
        self.apply_omp_optimistic(key, &value);
        self.omp_config_loading = true;
        self.omp_config_status = Some((format!("Saving {label}…"), false));
        cx.notify();

        let val_bg = value.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let res = set_omp_config_value(omp_override.as_deref(), key, &val_bg);
                    let fresh = load_omp_live_config(omp_override.as_deref());
                    (res, fresh)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.omp_config_write_seq != write_seq {
                    return;
                }
                let (res, fresh) = result;
                view.omp_live_config = fresh;
                view.omp_config_loading = false;
                match res {
                    Ok(()) => {
                        view.omp_config_status = Some((format!("Saved {label} = {value}"), false));
                    }
                    Err(err) => {
                        view.omp_config_status = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_all_agent_mcp_servers(&mut self, cx: &mut Context<Self>) {
        let live: Vec<Entity<AgentPaneView>> = self.agent_panes.values().cloned().collect();
        for ap in live {
            ap.update(cx, |v, cx| v.sync_mcp_servers_from_settings(false, cx));
        }
    }

    pub fn run_command_in_terminal(
        &mut self,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_is_settings()
            && let Some(pid) = self.workspace.focused_pane_id()
        {
            self.close_pane_by_id(pid, window, cx);
        }
        let target_pid = if let Some((pid, _)) = self.workspace.split_focused(SplitAxis::Horizontal)
        {
            pid
        } else if let Some(pid) = self.workspace.focused_pane_id() {
            pid
        } else {
            return;
        };
        let pane = self.ensure_pane_spawned(target_pid, window, cx);
        let line = format!("{command}\r");
        pane.read(cx).engine.write_bytes(line.as_bytes());
        self.focus_active_pane(window, cx);
        cx.notify();
    }

    pub fn activate_notification(
        &mut self,
        id: NotificationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .notifications
            .items()
            .iter()
            .find(|n| n.id == id)
            .map(|n| (n.tab_id, n.pane_id));
        self.notifications.mark_read(id);
        if self.overlay == ActiveOverlay::Notifications {
            self.overlay = ActiveOverlay::None;
        }
        if let Some((tab_id, pane_id)) = target {
            let resolved_tab = tab_id.or_else(|| pane_id.and_then(|p| self.tab_id_for_pane(p)));
            if let Some(tid) = resolved_tab {
                self.workspace.select_tab(tid);
            }
            if let Some(pid) = pane_id {
                if let Some(tab) = self.workspace.active_tab_mut()
                    && tab.maximized_pane.is_some_and(|m| m != pid)
                {
                    tab.maximized_pane = None;
                }
                self.workspace.focus_pane(pid);
                self.notifications.mark_pane_read(pid);
            }
            self.sync_files_root_to_active_pane(cx);
            self.focus_active_pane(window, cx);
            cx.activate(true);
        }
        cx.notify();
    }

    pub fn jump_to_latest_notification(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.notifications.latest_unread().map(|n| n.id) {
            self.activate_notification(id, window, cx);
        } else {
            self.toggle_notifications(window, cx);
        }
    }

    pub fn dismiss_notification_toast(&mut self, id: NotificationId, cx: &mut Context<Self>) {
        if self.notifications.dismiss_toast(id) {
            cx.notify();
        }
    }

    pub fn remove_notification(&mut self, id: NotificationId, cx: &mut Context<Self>) {
        if self.notifications.remove(id) {
            cx.notify();
        }
    }

    pub fn mark_all_notifications_read(&mut self, cx: &mut Context<Self>) {
        if self.notifications.mark_all_read() {
            cx.notify();
        }
    }

    pub fn clear_all_notifications(&mut self, cx: &mut Context<Self>) {
        if self.notifications.clear_all() {
            cx.notify();
        }
    }

    pub fn toggle_do_not_disturb(&mut self, cx: &mut Context<Self>) {
        let next = !cx.global::<AppThemeState>().settings.notifications.do_not_disturb;
        self.mutate_settings(|s| s.notifications.do_not_disturb = next, cx);
        self.show_toast(
            if next {
                "Do Not Disturb enabled".into()
            } else {
                "Notifications unmuted".into()
            },
            cx,
        );
    }

    pub fn toggle_agent_hook(&mut self, kind: AgentHookKind, cx: &mut Context<Self>) {
        let already = self
            .agent_hook_statuses
            .iter()
            .find(|s| s.kind == kind)
            .is_some_and(|s| s.installed);
        let result = if already {
            uninstall_agent_hook(kind)
        } else {
            let bin = resolve_notify_binary_path();
            install_agent_hook(kind, &bin)
        };
        self.agent_hook_statuses = detect_all_agent_hooks();
        match result {
            Ok(_) => {
                let verb = if already { "Disconnected" } else { "Connected" };
                self.show_toast(format!("{verb} {} hook", kind.name()), cx);
            }
            Err(err) => {
                self.show_toast(format!("Hook update failed: {err}"), cx);
            }
        }
        cx.notify();
    }

    pub fn send_test_agent_notification(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pid = self.workspace.focused_pane_id();
        let tid = Some(self.workspace.active_tab_id);
        let cwd = pid.map(|p| self.pane_cwd(p).display().to_string());
        self.ingest_notification(
            pid,
            tid,
            Some("Antigravity".to_string()),
            NotificationKind::NeedsInput,
            NotificationOrigin::AgentHook,
            "Antigravity needs approval".to_string(),
            "Run `cargo test --workspace` and deploy release bundle?".to_string(),
            cwd,
            true,
            window,
            cx,
        );
    }

    // ── Right-Click Pane Context Menu ────────────────────────────────────

    pub fn open_pane_context_menu(
        &mut self,
        pane_id: PaneId,
        position: gpui_kit::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dock_plus_menu(cx);
        self.workspace.focus_pane(pane_id);
        self.pane_menu = Some(PaneContextMenu {
            pane_id,
            position,
            move_submenu_open: false,
        });
        cx.notify();
    }

    pub fn close_pane_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.pane_menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn set_pane_menu_move_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.pane_menu
            && menu.move_submenu_open != hovered
        {
            menu.move_submenu_open = hovered;
            cx.notify();
        }
    }

    pub fn is_preview_pane_dirty(&self, pane_id: PaneId, cx: &App) -> bool {
        self.preview_panes
            .get(&pane_id)
            .is_some_and(|e| e.read(cx).is_dirty)
    }

    pub fn ctx_copy_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(&pane_id).cloned() {
            pane.update(cx, |p, cx| p.copy_selection(cx));
        } else if let Some(ed) = self.preview_panes.get(&pane_id).cloned() {
            ed.update(cx, |v, cx| v.copy_contents(cx));
        }
    }

    pub fn ctx_paste_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(&pane_id).cloned() {
            pane.update(cx, |p, cx| p.paste_clipboard(cx));
        }
    }

    pub fn ctx_save_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(ed) = self.preview_panes.get(&pane_id).cloned() {
            ed.update(cx, |v, cx| v.save_to_disk(cx));
        }
    }

    pub fn ctx_copy_pane_id(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let short = pane_id.0.to_string().chars().take(8).collect::<String>();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(short.clone()));
        self.show_toast(format!("Copied pane ID {short}"), cx);
    }

    pub fn ctx_split_pane(
        &mut self,
        pane_id: PaneId,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_pane_by_id(pane_id, axis, window, cx);
    }

    pub fn ctx_split_pane_with_agent(
        &mut self,
        pane_id: PaneId,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.focus_pane(pane_id);
        let agent = match self.pane_kind(pane_id) {
            PaneKind::Agent { agent, .. } => agent,
            _ => cx.global::<AppThemeState>().settings.agent_default_kind,
        };
        let cwd = self.pane_cwd(pane_id);
        self.open_agent_in_split(agent, cwd, None, axis, window, cx);
    }

    pub fn ctx_open_agent_history(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(agent) = self.agent_panes.get(&pane_id).cloned() {
            self.workspace.focus_pane(pane_id);
            agent.update(cx, |v, cx| v.open_history_overlay(window, cx));
        } else {
            self.open_agent_history(window, cx);
        }
    }

    pub fn ctx_new_agent_conversation(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(agent) = self.agent_panes.get(&pane_id).cloned() {
            agent.update(cx, |v, cx| v.start_new_conversation(cx));
        }
    }

    pub fn ctx_switch_agent_to_cli(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(agent) = self.agent_panes.get(&pane_id).cloned() {
            let (kind, sid) = {
                let v = agent.read(cx);
                (v.agent_kind, v.session_id())
            };
            self.switch_agent_pane_to_cli(pane_id, kind, sid, window, cx);
        }
    }

    pub fn ctx_move_pane(&mut self, pane_id: PaneId, dir: Direction, cx: &mut Context<Self>) {
        self.workspace.focus_pane(pane_id);
        if self.workspace.swap_focused_with_neighbor(dir) {
            cx.notify();
        }
    }

    pub fn ctx_toggle_maximize_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        self.workspace.focus_pane(pane_id);
        self.workspace.toggle_maximize_focused();
        cx.notify();
    }

    pub fn ctx_rebalance_panes(&mut self, cx: &mut Context<Self>) {
        if self.workspace.rebalance_active_tab() {
            self.show_toast("Splits rebalanced".into(), cx);
        }
    }

    pub fn ctx_find_in_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(&pane_id).cloned() {
            pane.update(cx, |p, cx| p.toggle_find(cx));
        }
    }

    pub fn ctx_clear_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get(&pane_id) {
            pane.read(cx).engine.write_bytes(b"\x0c");
        }
    }

    pub fn ctx_close_pane(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pane_by_id(pane_id, window, cx);
    }

    // ── Right-Click Tab Context Menu & Rename ────────────────────────────

    pub fn open_tab_context_menu(
        &mut self,
        tab_id: TabId,
        position: gpui_kit::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dock_plus_menu(cx);
        self.pane_menu = None;
        self.tab_menu = Some(TabContextMenu {
            tab_id,
            position,
            move_submenu_open: false,
        });
        cx.notify();
    }

    pub fn close_tab_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.tab_menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn set_tab_menu_move_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.tab_menu
            && menu.move_submenu_open != hovered
        {
            menu.move_submenu_open = hovered;
            cx.notify();
        }
    }

    pub fn begin_rename_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        self.pane_menu = None;
        let current = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.custom_title.clone().unwrap_or_else(|| t.display_title()))
            .unwrap_or_default();
        self.rename_tab.open_for(tab_id, &current, window, cx);
        cx.notify();
    }

    pub fn begin_group_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_menu = None;
        self.pane_menu = None;
        let current = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.group.clone())
            .unwrap_or_default();
        self.rename_tab.open_for_group(tab_id, &current, window, cx);
        cx.notify();
    }

    pub fn set_tab_group_name(
        &mut self,
        tab_id: TabId,
        group: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.set_tab_group(tab_id, group.clone()) {
            if let Some(g) = &group {
                self.collapsed_tab_groups.remove(g);
            }
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn toggle_tab_group_collapsed(&mut self, group_name: String, cx: &mut Context<Self>) {
        if !self.collapsed_tab_groups.remove(&group_name) {
            self.collapsed_tab_groups.insert(group_name);
        }
        cx.notify();
    }

    pub fn new_tab_in_group(
        &mut self,
        group_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dock_plus_menu(cx);
        self.collapsed_tab_groups.remove(&group_name);
        let cwd = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.group.as_deref() == Some(group_name.as_str()))
            .map(|t| t.focused_cwd())
            .unwrap_or_else(|| self.workspace.focused_cwd());
        let (_tid, pid) = self.workspace.create_tab_in_group(cwd, Some(group_name));
        self.ensure_pane_spawned(pid, window, cx);
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    pub fn commit_rename_tab(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(tid) = self.rename_tab.tab_id else {
            return;
        };
        let value = self.rename_tab.input.read(cx).value().to_string();
        match self.rename_tab.mode {
            TabModalMode::Rename => {
                self.workspace.rename_tab(tid, Some(value));
            }
            TabModalMode::Group => {
                let normalized = value.trim().to_string();
                let next = (!normalized.is_empty()).then_some(normalized);
                if let Some(g) = &next {
                    self.collapsed_tab_groups.remove(g);
                }
                self.workspace.set_tab_group(tid, next);
            }
        }
        self.rename_tab.close();
        self.schedule_session_save(cx);
        if let Some(w) = window {
            self.focus_active_pane(w, cx);
        }
        cx.notify();
    }

    pub fn set_tab_base_folder(&mut self, tab_id: TabId, dir: PathBuf, cx: &mut Context<Self>) {
        if !dir.is_dir() {
            return;
        }
        let escaped = format!("'{}'", dir.display().to_string().replace('\'', "'\\''"));
        let cmd = format!(" cd {escaped}\r");
        let term_panes = self.workspace.set_tab_base_folder(tab_id, dir.clone());
        for pid in term_panes {
            if let Some(pane) = self.panes.get(&pid) {
                pane.read(cx).engine.write_bytes(cmd.as_bytes());
            }
        }
        if self.workspace.active_tab_id == tab_id {
            self.sync_files_root_to_active_pane(cx);
        }
        self.schedule_session_save(cx);
        let folder_name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| dir.display().to_string());
        self.show_toast(format!("Moved workspace to {folder_name}"), cx);
        cx.notify();
    }

    pub fn prompt_change_tab_folder(
        &mut self,
        tab_id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Base Folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |view, window, cx| {
                crate::browser_pane::ensure_gpui_first_responder(window, true);
                if let Ok(Ok(Some(paths))) = picked
                    && let Some(dir) = paths.into_iter().next()
                {
                    view.set_tab_base_folder(tab_id, dir, cx);
                }
                view.focus_active_pane(window, cx);
            });
        })
        .detach();
    }

    pub fn prompt_browse_startup_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Startup Folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |view, window, cx| {
                crate::browser_pane::ensure_gpui_first_responder(window, true);
                if let Ok(Ok(Some(paths))) = picked
                    && let Some(dir) = paths.into_iter().next()
                {
                    let formatted = if let Some(home) = dirs::home_dir()
                        && let Ok(rel) = dir.strip_prefix(&home)
                    {
                        let s = rel.display().to_string();
                        if s.is_empty() {
                            "~".to_string()
                        } else {
                            format!("~/{s}")
                        }
                    } else {
                        dir.display().to_string()
                    };
                    view.mutate_settings(|s| s.startup_directory = formatted.clone(), cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    view.settings_controls
                        .sync_from_settings(&next, window, cx);
                }
            });
        })
        .detach();
    }

    pub fn cancel_rename_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename_tab.tab_id.is_some() {
            self.rename_tab.close();
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    pub fn ctx_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab(window, cx);
    }

    pub fn ctx_close_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_by_id(tab_id, window, cx);
    }

    fn focus_active_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            // Reclaim AppKit firstResponder for GPUIView whenever GPUI explicitly focuses
            // a pane (including a newly opened Browser pane's address bar; clicking inside
            // a live WKWebView webpage still natively hands firstResponder to WKWebView).
            crate::browser_pane::ensure_gpui_first_responder(window, true);
            if let Some(pane) = self.panes.get(&pid) {
                let handle = pane.read(cx).focus_handle.clone();
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(prev) = self.preview_panes.get(&pid) {
                let handle = prev.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(agent) = self.agent_panes.get(&pid) {
                let handle = agent.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(usage) = self.usage_panes.get(&pid) {
                let handle = usage.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(auto) = self.automations_panes.get(&pid) {
                let handle = auto.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(browser) = self.browser_panes.get(&pid) {
                let handle = browser.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(vault) = self.secrets_panes.get(&pid) {
                let handle = vault.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(mem) = self.memory_panes.get(&pid) {
                let handle = mem.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if let Some(diff) = self.diff_review_panes.get(&pid) {
                let handle = diff.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.pending_focus_active_pane = false;
            } else if matches!(self.pane_kind(pid), PaneKind::Settings) {
                window.focus(&self.focus_handle, cx);
                self.pending_focus_active_pane = false;
            } else {
                // Lazy tab/pane has not been spawned yet; focus it immediately once render spawns it.
                self.pending_focus_active_pane = true;
            }
        }
    }

    fn sync_files_root_to_active_pane(&mut self, cx: &mut Context<Self>) {
        let cwd = self.workspace.focused_cwd();
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.files
            .set_root_if_open(cwd.clone(), show_hidden, self.files_open);
        self.git_panel.update(cx, |g, cx| g.set_root_dir(cwd, cx));
    }

    pub fn refresh_files_panel(&mut self, cx: &mut Context<Self>) {
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.files.refresh(show_hidden);
        cx.notify();
    }

    pub fn set_companion_tab(&mut self, tab: CompanionPanelTab, cx: &mut Context<Self>) {
        self.companion_tab = tab;
        self.companion_open = true;
        self.sync_files_root_to_active_pane(cx);
        self.git_panel
            .update(cx, |g, cx| g.set_visible(tab == CompanionPanelTab::Git, cx));
        cx.notify();
    }

    pub fn close_companion_panel(&mut self, cx: &mut Context<Self>) {
        self.companion_open = false;
        self.git_panel.update(cx, |g, cx| g.set_visible(false, cx));
        cx.notify();
    }

    pub fn toggle_git_panel(&mut self, cx: &mut Context<Self>) {
        if self.companion_open {
            self.close_companion_panel(cx);
        } else {
            self.set_companion_tab(CompanionPanelTab::Git, cx);
        }
    }

    pub fn toggle_files_panel(&mut self, cx: &mut Context<Self>) {
        self.files_open = !self.files_open;
        if self.files_open {
            // Mark dirty and delegate to sync_files_root_to_active_pane so opening refreshes once.
            self.files.dirty = true;
            self.sync_files_root_to_active_pane(cx);
        }
        cx.notify();
    }

    fn handle_companion_changes_action(
        &mut self,
        action: CompanionChangesAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(agent_pid) = self.active_agent_pane_id() else {
            return;
        };
        let Some(agent_ent) = self.agent_panes.get(&agent_pid).cloned() else {
            return;
        };
        let cwd = self.pane_cwd(agent_pid);
        let handle = agent_ent.read(cx).checkpoint_handle();
        match action {
            CompanionChangesAction::OpenDiffReview { path } => {
                self.open_diff_review_pane(
                    cwd,
                    path,
                    DiffReviewMode::AgentReview {
                        agent_pane_id: agent_pid,
                    },
                    Some(agent_pid),
                    window,
                    cx,
                );
            }
            CompanionChangesAction::KeepFile(rel_path) => {
                let Some(handle) = handle else { return };
                let kept = handle.with_checkpoints_mut(|store, _| store.keep_file(&rel_path));
                if kept {
                    self.show_toast(format!("Kept {}", rel_path.display()), cx);
                    self.refresh_all_diff_review_panes(cx);
                    cx.notify();
                }
            }
            CompanionChangesAction::RejectFile(rel_path) => {
                let Some(handle) = handle else { return };
                match handle.with_checkpoints_mut(|store, cp_cwd| store.reject_file(cp_cwd, &rel_path)) {
                    Ok(true) => {
                        self.show_toast(format!("Reverted {}", rel_path.display()), cx);
                        self.refresh_all_diff_review_panes(cx);
                        self.git_panel.update(cx, |g, cx| g.refresh(cx));
                        self.refresh_files_panel(cx);
                        cx.notify();
                    }
                    Ok(false) => {}
                    Err(err) => {
                        self.show_toast(format!("Revert failed: {err}"), cx);
                    }
                }
            }
            CompanionChangesAction::KeepAll => {
                let Some(handle) = handle else { return };
                let count = handle.with_checkpoints_mut(|store, _| store.keep_all());
                if count > 0 {
                    self.show_toast(format!("Kept {count} file(s)"), cx);
                    self.refresh_all_diff_review_panes(cx);
                    cx.notify();
                }
            }
            CompanionChangesAction::RejectAll => {
                let Some(handle) = handle else { return };
                match handle.with_checkpoints_mut(|store, cp_cwd| store.reject_all(cp_cwd)) {
                    Ok(count) if count > 0 => {
                        self.show_toast(format!("Reverted {count} file(s)"), cx);
                        self.refresh_all_diff_review_panes(cx);
                        self.git_panel.update(cx, |g, cx| g.refresh(cx));
                        self.refresh_files_panel(cx);
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(err) => {
                        self.show_toast(format!("Revert all failed: {err}"), cx);
                    }
                }
            }
            CompanionChangesAction::RestoreTurn(turn_idx) => {
                let Some(handle) = handle else { return };
                match handle.with_checkpoints_mut(|store, cp_cwd| store.restore_turn(cp_cwd, turn_idx)) {
                    Ok(actions) => {
                        self.show_toast(
                            format!("Restored {} file(s) to turn {}", actions.len(), turn_idx + 1),
                            cx,
                        );
                        self.refresh_all_diff_review_panes(cx);
                        self.git_panel.update(cx, |g, cx| g.refresh(cx));
                        self.refresh_files_panel(cx);
                        cx.notify();
                    }
                    Err(err) => {
                        self.show_toast(format!("Checkpoint restore failed: {err}"), cx);
                    }
                }
            }
        }
    }

    pub fn open_file_in_viewer(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files.selected_path = Some(path.clone());
        if cx.global::<AppThemeState>().settings.files_auto_hide_on_open {
            self.files_open = false;
        }
        let single_empty_terminal = self.workspace.active_tab().is_some_and(|tab| {
            if tab.root.pane_count() != 1 {
                return false;
            }
            let Some(pid) = tab.root.pane_ids().into_iter().next() else {
                return false;
            };
            let is_term = tab
                .panes
                .get(&pid)
                .is_some_and(|info| matches!(info.kind, PaneKind::Terminal));
            is_term
                && self
                    .panes
                    .get(&pid)
                    .is_none_or(|p| !p.read(cx).engine.has_user_input())
        });

        if single_empty_terminal
            && let Some((old_id, new_id)) = self
                .workspace
                .replace_single_pane_with_file_preview(path.clone())
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            self.ensure_preview_spawned(new_id, path, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

        if let Some((pid, created)) = self
            .workspace
            .open_file_preview_pane(path.clone(), SplitAxis::Horizontal)
        {
            if created {
                self.ensure_preview_spawned(pid, path, window, cx);
            }
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
        }
        cx.notify();
    }

    pub fn open_file_at_line_in_viewer(
        &mut self,
        path: PathBuf,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        self.open_file_in_viewer(path, window, cx);
        if let Some(pid) = self.workspace.focused_pane_id()
            && let Some(ed) = self.preview_panes.get(&pid).cloned()
        {
            ed.update(cx, |v, cx| v.jump_to_line(line, window, cx));
            if line > 1 {
                self.show_toast(format!("{filename}:{line}"), cx);
            }
        }
    }

    pub fn open_settings_json_in_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = default_settings_path() {
            if !path.exists() {
                let s = cx.global::<AppThemeState>().settings.clone();
                let _ = save_settings(&path, &s);
            }
            self.close_overlays(window, cx);
            self.open_file_in_viewer(path, window, cx);
        }
    }

    pub(crate) fn sync_agent_sandbox_policies(&mut self, cx: &mut Context<Self>) {
        let live: Vec<Entity<AgentPaneView>> = self.agent_panes.values().cloned().collect();
        for ap in live {
            ap.update(cx, |v, cx| v.sync_sandbox_policy_from_settings(cx));
        }
    }

    pub fn mutate_settings(&mut self, f: impl FnOnce(&mut AppSettings), cx: &mut Context<Self>) {
        self.mutate_settings_ex(true, f, cx);
    }

    pub fn mutate_settings_ex(
        &mut self,
        persist: bool,
        f: impl FnOnce(&mut AppSettings),
        cx: &mut Context<Self>,
    ) {
        let prev = cx.global::<AppThemeState>().settings.clone();
        let mut next = (*prev).clone();
        f(&mut next);
        next.clamp();
        let theme_or_chrome_changed = next.visual_fingerprint_changed(&prev);
        let prompt_or_theme_changed = prev.prompt != next.prompt
            || prev.theme_id != next.theme_id
            || prev.theme_dark != next.theme_dark
            || prev.theme_light != next.theme_light
            || prev.appearance_mode != next.appearance_mode
            || prev.follow_omp_theme != next.follow_omp_theme
            || prev.accent_preset != next.accent_preset
            || prev.color_adjustments != next.color_adjustments;
        let wallpaper_path_changed = prev.background_image.path != next.background_image.path;
        let menubar_vis_changed = prev.show_menubar_icon != next.show_menubar_icon;
        let pty_opts_changed = prev.cursor_shape != next.cursor_shape
            || prev.cursor_blink != next.cursor_blink
            || prev.scrollback_lines != next.scrollback_lines
            || prev.semantic_escape_chars != next.semantic_escape_chars;
        if menubar_vis_changed {
            crate::macos_menubar::set_visible(next.show_menubar_icon);
            if next.show_menubar_icon {
                self.sync_menubar_status(cx);
            }
        }
        if theme_or_chrome_changed {
            sync_kit_theme_with_override(&next, self.preview_theme_id.as_deref(), true, cx);
        }
        let tokens = if theme_or_chrome_changed {
            ThemeTokens::from_settings_with_override(&next, self.preview_theme_id.as_deref(), cx)
        } else {
            cx.global::<AppThemeState>().tokens.clone()
        };
        let prompt_accents = tokens.prompt_theme_accents();
        let next_arc = Arc::new(next);
        cx.global_mut::<AppThemeState>()
            .set_state_arc(Arc::clone(&next_arc), tokens);
        if prompt_or_theme_changed {
            let prompt_cfg = next_arc.prompt.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = write_native_prompt_config(&prompt_cfg);
                    let _ = write_native_prompt_env(&prompt_cfg);
                    let _ = write_zero_fork_zsh_prompt_script_with_theme(
                        &prompt_cfg,
                        Some(prompt_accents),
                    );
                })
                .detach();
        }
        if wallpaper_path_changed {
            self.sync_wallpaper_from_path(next_arc.background_image.path.clone(), cx);
        }
        if pty_opts_changed {
            for pane in self.panes.values() {
                pane.read(cx).engine.update_runtime_options(
                    next_arc.cursor_shape,
                    next_arc.cursor_blink,
                    next_arc.scrollback_lines,
                    &next_arc.semantic_escape_chars,
                );
            }
        }
        self.git_panel
            .update(cx, |g, cx| g.update_settings(Arc::clone(&next_arc), cx));
        for diff in self.diff_review_panes.values() {
            diff.update(cx, |d, cx| d.update_settings(Arc::clone(&next_arc), cx));
        }
        if persist && let Some(path) = default_settings_path() {
            let to_save = Arc::clone(&next_arc);
            self._settings_save_task = Some(cx.spawn(async move |_this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                cx.background_executor()
                    .spawn(async move {
                        let _ = save_settings(&path, &to_save);
                        let _ = write_zero_fork_zsh_prompt_script_with_theme(
                            &to_save.prompt,
                            Some(prompt_accents),
                        );
                    })
                    .await;
            }));
        }
        cx.notify();
        if theme_or_chrome_changed {
            cx.refresh_windows();
        }
    }

    fn on_system_appearance_changed(&mut self, cx: &mut Context<Self>) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        if settings.appearance_mode != AppearanceMode::System {
            return;
        }
        sync_kit_theme_with_override(&settings, self.preview_theme_id.as_deref(), false, cx);
        let tokens = ThemeTokens::from_settings_with_override(
            &settings,
            self.preview_theme_id.as_deref(),
            cx,
        );
        let prompt_accents = tokens.prompt_theme_accents();
        cx.global_mut::<AppThemeState>()
            .set_state_arc(Arc::clone(&settings), tokens);
        let prompt_cfg = settings.prompt.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = write_zero_fork_zsh_prompt_script_with_theme(
                    &prompt_cfg,
                    Some(prompt_accents),
                );
            })
            .detach();
        cx.notify();
        cx.refresh_windows();
    }

    pub fn toggle_agent_fold_work(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mutate_settings(|s| s.agent_fold_work = !s.agent_fold_work, cx);
        let synced = cx.global::<AppThemeState>().settings.clone();
        self.settings_controls
            .sync_from_settings(&synced, window, cx);
        self.show_toast(
            if synced.agent_fold_work {
                "Fold work: On".to_string()
            } else {
                "Fold work: Off".to_string()
            },
            cx,
        );
    }

    pub fn open_agent_customize_studio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.active_agent_pane_id()
            && let Some(ap) = self.agent_panes.get(&pid).cloned()
        {
            ap.update(cx, |a, cx| a.toggle_customize_panel_pub(cx));
            return;
        }
        self.settings_category = SettingsCategory::AgentsAndChat;
        self.open_settings_pane(window, cx);
    }

    pub(crate) fn set_appearance_mode(&mut self, mode: AppearanceMode, cx: &mut Context<Self>) {
        self.preview_theme_id = None;
        let os_dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        self.mutate_settings(
            |s| {
                s.appearance_mode = mode;
                s.theme_id = s.active_theme_id(os_dark).to_string();
            },
            cx,
        );
    }

    pub(crate) fn set_preview_theme_id(
        &mut self,
        theme_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let normalized = theme_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if self.preview_theme_id == normalized {
            return;
        }
        self.preview_theme_id = normalized;
        let settings = cx.global::<AppThemeState>().settings.clone();
        sync_kit_theme_with_override(&settings, self.preview_theme_id.as_deref(), false, cx);
        let tokens = ThemeTokens::from_settings_with_override(
            &settings,
            self.preview_theme_id.as_deref(),
            cx,
        );
        cx.global_mut::<AppThemeState>()
            .set_state_arc(settings, tokens);
        cx.notify();
    }

    pub(crate) fn clear_preview_theme_if_matches(
        &mut self,
        theme_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .preview_theme_id
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(theme_id))
        {
            self.set_preview_theme_id(None, cx);
        }
    }

    pub(crate) fn sync_palette_theme_preview(&mut self, cx: &mut Context<Self>) {
        if self.overlay != ActiveOverlay::CommandPalette {
            return;
        }
        let target = highlighted_theme_id(self, cx);
        self.set_preview_theme_id(target, cx);
    }

    pub(crate) fn end_palette_theme_hover(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        if self
            .preview_theme_id
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(theme_id))
        {
            self.sync_palette_theme_preview(cx);
        }
    }

    pub(crate) fn set_settings_peeking(&mut self, peeking: bool, cx: &mut Context<Self>) {
        if self.settings_peeking != peeking {
            self.settings_peeking = peeking;
            cx.notify();
        }
    }

    pub(crate) fn toggle_settings_maximize(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self.active_tab_settings_pane() else {
            return;
        };
        if let Some(tab) = self.workspace.active_tab_mut() {
            if tab.maximized_pane == Some(pid) {
                tab.maximized_pane = None;
            } else {
                tab.maximized_pane = Some(pid);
            }
            cx.notify();
        }
    }

    pub(crate) fn is_settings_maximized(&self) -> bool {
        self.workspace.active_tab().is_some_and(|tab| {
            tab.maximized_pane.is_some_and(|pid| {
                tab.panes
                    .get(&pid)
                    .is_some_and(|info| matches!(info.kind, PaneKind::Settings))
            })
        })
    }

    pub(crate) fn import_theme_file_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Theme File (JSON, Ghostty, or Alacritty TOML)".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            let Ok(Ok(Some(paths))) = picked else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { import_theme_file_to_disk(&path) })
                .await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(pack) => {
                    view.theme_import_status = Some(format!("Imported \"{}\"", pack.name));
                    view.apply_theme_pack(&pack.id, cx);
                }
                Err(err) => {
                    view.theme_import_status = Some(format!("Import failed: {err}"));
                    view.show_toast("Theme import failed".to_string(), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn reload_custom_themes(&mut self, cx: &mut Context<Self>) {
        reload_disk_themes();
        let settings = cx.global::<AppThemeState>().settings.clone();
        sync_kit_theme_with_override(&settings, self.preview_theme_id.as_deref(), false, cx);
        let tokens = ThemeTokens::from_settings_with_override(
            &settings,
            self.preview_theme_id.as_deref(),
            cx,
        );
        let prompt_accents = tokens.prompt_theme_accents();
        cx.global_mut::<AppThemeState>()
            .set_state_arc(Arc::clone(&settings), tokens);
        let prompt_cfg = settings.prompt.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = write_zero_fork_zsh_prompt_script_with_theme(
                    &prompt_cfg,
                    Some(prompt_accents),
                );
            })
            .detach();
        let count = all_available_themes().len();
        self.theme_import_status = Some(format!("Reloaded themes ({count} available)"));
        self.show_toast(format!("Themes reloaded ({count})"), cx);
        cx.notify();
        cx.refresh_windows();
    }

    fn sync_wallpaper_from_path(&mut self, raw_path: String, cx: &mut Context<Self>) {
        let trimmed = raw_path.trim().to_string();
        if trimmed == self.wallpaper_loaded_path
            && (trimmed.is_empty() || self.wallpaper_image.is_some())
        {
            return;
        }
        self.wallpaper_loading_gen = self.wallpaper_loading_gen.wrapping_add(1);
        let load_gen = self.wallpaper_loading_gen;
        self.wallpaper_loaded_path = trimmed.clone();
        if trimmed.is_empty() {
            if let Some(old) = self.wallpaper_image.take() {
                self.pending_drop_wallpapers.push(old);
            }
            cx.notify();
            return;
        }
        let path_buf = expand_tilde_path(&trimmed);
        cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_executor()
                .spawn(async move { decode_wallpaper_render_image(&path_buf) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.wallpaper_loading_gen != load_gen {
                    if let Ok(stale) = decoded {
                        view.pending_drop_wallpapers.push(stale);
                    }
                    return;
                }
                match decoded {
                    Ok(img_arc) => {
                        if let Some(old) = view.wallpaper_image.replace(img_arc) {
                            view.pending_drop_wallpapers.push(old);
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        tracing::warn!("Failed to decode wallpaper image: {err:#}");
                        if let Some(old) = view.wallpaper_image.take() {
                            view.pending_drop_wallpapers.push(old);
                        }
                        view.show_toast(format!("Wallpaper load failed: {err}"), cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn pick_wallpaper_image_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Wallpaper Image".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            let Ok(Ok(Some(paths))) = picked else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path_str = path.to_string_lossy().to_string();
            let _ = this.update(cx, |view, cx| {
                view.mutate_settings(|s| s.background_image.path = path_str, cx);
            });
        })
        .detach();
    }

    pub(crate) fn clear_wallpaper_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wallpaper_loading_gen = self.wallpaper_loading_gen.wrapping_add(1);
        self.wallpaper_loaded_path.clear();
        if let Some(old) = self.wallpaper_image.take() {
            let _ = window.drop_image(old);
        }
        self.mutate_settings(|s| s.background_image.path.clear(), cx);
    }

    pub(crate) fn toggle_rail_collapsed(&mut self, cx: &mut Context<Self>) {
        let next = !cx.global::<AppThemeState>().settings.rail_collapsed;
        self.mutate_settings(|s| s.rail_collapsed = next, cx);
        self.show_toast(
            if next {
                "Rail collapsed".to_string()
            } else {
                "Rail expanded".to_string()
            },
            cx,
        );
    }

    pub(crate) fn set_show_hidden_files(&mut self, show: bool, cx: &mut Context<Self>) {
        self.mutate_settings(|s| s.show_hidden_files = show, cx);
        self.refresh_files_panel(cx);
    }

    pub(crate) fn open_theme_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::CommandPalette;
        let root = self.files.root_dir.clone();
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.command_palette
            .prepare_open(&root, show_hidden, window, cx);
        self.command_palette.open_with_query("Theme: ", window, cx);
        self.sync_palette_theme_preview(cx);
        cx.notify();
    }

    pub(crate) fn effective_rail_width_px(&self, settings: &AppSettings) -> f32 {
        if settings.layout != LayoutMode::Rail || settings.rail_collapsed {
            return 0.0;
        }
        if settings.rail_side == RailSide::Left && self.files_open {
            52.0
        } else {
            self.live_rail_width
                .unwrap_or(settings.rail_width)
                .clamp(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH)
        }
    }

    pub(crate) fn effective_left_rail_inset_px(&self, settings: &AppSettings) -> f32 {
        if settings.layout == LayoutMode::Rail && settings.rail_side == RailSide::Left {
            let w = self.effective_rail_width_px(settings);
            if w > 0.0 { w + 8.0 } else { 16.0 }
        } else {
            16.0
        }
    }

    pub(crate) fn effective_right_rail_inset_px(&self, settings: &AppSettings) -> f32 {
        if settings.layout == LayoutMode::Rail && settings.rail_side == RailSide::Right {
            let w = self.effective_rail_width_px(settings);
            if w > 0.0 { w + 8.0 } else { 16.0 }
        } else {
            16.0
        }
    }

    pub fn start_recording_shortcut(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recording_shortcut_id == Some(id) {
            self.recording_shortcut_id = None;
        } else {
            self.recording_shortcut_id = Some(id);
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub fn cancel_recording_shortcut(&mut self, cx: &mut Context<Self>) {
        if self.recording_shortcut_id.take().is_some() {
            cx.notify();
        }
    }

    pub fn set_shortcut_override(
        &mut self,
        id: &'static str,
        spec: String,
        cx: &mut Context<Self>,
    ) {
        self.recording_shortcut_id = None;
        let is_default = SHORTCUT_DEFS
            .iter()
            .find(|d| d.id == id)
            .is_some_and(|d| d.default_binding == spec);
        self.mutate_settings(
            |s| {
                if is_default {
                    s.keybinding_overrides.remove(id);
                } else {
                    s.keybinding_overrides.insert(id.to_string(), spec.clone());
                }
            },
            cx,
        );
        let overrides = cx
            .global::<AppThemeState>()
            .settings
            .keybinding_overrides
            .clone();
        register_keybindings_with_overrides(&overrides, cx);
        let msg = if spec.is_empty() {
            "Shortcut unbound".to_string()
        } else {
            format!("Shortcut set to {}", format_keystroke_display(&spec))
        };
        self.show_toast(msg, cx);
    }

    pub fn reset_shortcut_override(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.recording_shortcut_id = None;
        self.mutate_settings(
            |s| {
                s.keybinding_overrides.remove(id);
            },
            cx,
        );
        let overrides = cx
            .global::<AppThemeState>()
            .settings
            .keybinding_overrides
            .clone();
        register_keybindings_with_overrides(&overrides, cx);
        self.show_toast("Shortcut reset to default".into(), cx);
    }

    pub fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.recording_shortcut_id = None;
        self.mutate_settings(
            |s| {
                s.keybinding_overrides.clear();
            },
            cx,
        );
        let overrides = cx
            .global::<AppThemeState>()
            .settings
            .keybinding_overrides
            .clone();
        register_keybindings_with_overrides(&overrides, cx);
        self.show_toast("All shortcuts reset to defaults".into(), cx);
    }

    pub fn reset_settings_to_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        self.recording_shortcut_id = None;
        self.preview_theme_id = None;
        self.mutate_settings(|s| *s = defaults.clone(), cx);
        register_keybindings_with_overrides(&defaults.keybinding_overrides, cx);
        self.settings_controls
            .sync_from_settings(&defaults, window, cx);
        self.show_toast("Settings reset to defaults".into(), cx);
    }

    pub fn set_layout_mode(&mut self, mode: LayoutMode, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.mutate_settings(
            |s| {
                s.layout = mode;
            },
            cx,
        );
        self.show_toast(format!("Layout · {}", mode.label()), cx);
    }

    pub(crate) fn set_rail_side(&mut self, side: RailSide, cx: &mut Context<Self>) {
        self.mutate_settings(
            |s| {
                s.layout = LayoutMode::Rail;
                s.rail_side = side;
            },
            cx,
        );
        self.show_toast(format!("Rail · {}", side.label()), cx);
    }

    pub fn toggle_rail_side(&mut self, cx: &mut Context<Self>) {
        let next = cx.global::<AppThemeState>().settings.rail_side.toggled();
        self.set_rail_side(next, cx);
    }

    pub fn apply_design_schema(
        &mut self,
        schema_id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = DESIGN_SCHEMAS.iter().find(|s| s.id == schema_id) {
            self.preview_theme_id = None;
            self.mutate_settings(|s| schema.apply_to(s), cx);
            let next = cx.global::<AppThemeState>().settings.clone();
            self.settings_controls.sync_from_settings(&next, window, cx);
            self.show_toast(format!("Preset · {}", schema.name), cx);
        }
    }

    pub(crate) fn apply_theme_pack(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        self.preview_theme_id = None;
        let pack = all_available_themes()
            .into_iter()
            .find(|p| p.id.eq_ignore_ascii_case(theme_id))
            .unwrap_or_else(|| DynamicThemePack::from_builtin(theme_pack_by_id(theme_id)));
        let os_dark = matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let pack_id = pack.id.clone();
        let pack_name = pack.name.clone();
        let pack_appearance = pack.appearance;
        self.mutate_settings(
            |s| {
                s.follow_omp_theme = false;
                match pack_appearance {
                    AppearanceMode::Light => {
                        s.theme_light = pack_id.clone();
                        if s.appearance_mode == AppearanceMode::System {
                            if os_dark {
                                s.appearance_mode = AppearanceMode::Light;
                            }
                        } else {
                            s.appearance_mode = AppearanceMode::Light;
                        }
                    }
                    AppearanceMode::Dark | AppearanceMode::System => {
                        s.theme_dark = pack_id.clone();
                        if s.appearance_mode == AppearanceMode::System {
                            if !os_dark {
                                s.appearance_mode = AppearanceMode::Dark;
                            }
                        } else {
                            s.appearance_mode = AppearanceMode::Dark;
                        }
                    }
                }
                s.theme_id = pack_id.clone();
            },
            cx,
        );
        self.show_toast(format!("Theme · {pack_name}"), cx);
    }

    pub fn cycle_layout_mode(&mut self, cx: &mut Context<Self>) {
        let current = cx.global::<AppThemeState>().settings.layout;
        self.set_layout_mode(current.next(), cx);
    }

    pub fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
        let until = Instant::now() + Duration::from_millis(1200);
        self.layout_toast = Some((msg, until));
        cx.notify();
        self._toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1250))
                .await;
            let _ = this.update(cx, |v, cx| {
                if let Some((_, exp)) = &v.layout_toast
                    && Instant::now() >= *exp
                {
                    v.layout_toast = None;
                    cx.notify();
                }
            });
        }));
    }

    pub fn active_tab_settings_pane(&self) -> Option<PaneId> {
        self.workspace.active_tab().and_then(|tab| {
            tab.panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Settings))
                .map(|(&pid, _)| pid)
        })
    }

    pub fn is_settings_open(&self) -> bool {
        self.active_tab_settings_pane().is_some()
    }

    pub fn focused_is_settings(&self) -> bool {
        self.workspace
            .focused_pane_id()
            .is_some_and(|pid| matches!(self.pane_kind(pid), PaneKind::Settings))
    }

    pub fn open_settings_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;
        self.agent_hook_statuses = detect_all_agent_hooks();
        if !self.omp_live_config.loaded || self.settings_category.is_agent_category() {
            self.refresh_agent_config_async(window, cx);
        }
        if self.settings_category == SettingsCategory::ProvidersAndKeys {
            self.refresh_provider_snapshot_async(cx);
        }
        if self.settings_category == SettingsCategory::SessionsAndPerf {
            self.probe_session_daemon_async(cx);
        }

        if let Some((tab_id, existing_id)) = self.workspace.find_settings_pane() {
            self.settings_peeking = false;
            self.workspace.select_tab(tab_id);
            self.workspace.focus_pane(existing_id);
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }

        // Always open Settings side-by-side next to the live workspace pane so appearance
        // and terminal adjustments are visible in real time.
        self.settings_peeking = false;
        if self.workspace.open_settings_pane(SplitAxis::Horizontal).is_some() {
            window.focus(&self.focus_handle, cx);
            self.schedule_session_save(cx);
        }
        cx.notify();
    }

    pub fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        self.dock_plus_menu_open = false;
        self.recording_shortcut_id = None;
        self.set_preview_theme_id(None, cx);
        self.command_palette.reset(window, cx);
        self.focus_active_pane(window, cx);
        cx.notify();
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        if let Some(pid) = self.active_tab_settings_pane() {
            self.recording_shortcut_id = None;
            self.close_pane_by_id(pid, window, cx);
        } else {
            self.open_settings_pane(window, cx);
        }
    }

    pub fn active_tab_usage_insights_pane(&self) -> Option<PaneId> {
        self.workspace.active_tab().and_then(|tab| {
            tab.panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::UsageInsights))
                .map(|(&pid, _)| pid)
        })
    }

    pub fn is_usage_insights_open(&self) -> bool {
        self.active_tab_usage_insights_pane().is_some()
    }

    pub fn open_usage_insights_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;

        if let Some((tab_id, existing_id)) = self.workspace.find_usage_insights_pane() {
            self.workspace.select_tab(tab_id);
            self.workspace.focus_pane(existing_id);
            let entity = self.ensure_usage_spawned(existing_id, window, cx);
            entity.update(cx, |v, cx| v.refresh_async(cx));
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            cx.notify();
            return;
        }

        let single_empty_terminal = self.workspace.active_tab().is_some_and(|tab| {
            if tab.root.pane_count() != 1 {
                return false;
            }
            let Some(pid) = tab.root.pane_ids().into_iter().next() else {
                return false;
            };
            let is_term = tab
                .panes
                .get(&pid)
                .is_some_and(|info| matches!(info.kind, PaneKind::Terminal));
            is_term
                && self
                    .panes
                    .get(&pid)
                    .is_none_or(|p| !p.read(cx).engine.has_user_input())
        });

        if single_empty_terminal
            && let Some((old_id, new_id)) = self.workspace.replace_single_pane_with_usage_insights()
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            let entity = self.ensure_usage_spawned(new_id, window, cx);
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

        if let Some((new_id, _)) = self
            .workspace
            .open_usage_insights_pane(SplitAxis::Horizontal)
        {
            let entity = self.ensure_usage_spawned(new_id, window, cx);
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.schedule_session_save(cx);
        }
        cx.notify();
    }

    pub fn toggle_usage_insights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        if let Some(pid) = self.active_tab_usage_insights_pane() {
            self.close_pane_by_id(pid, window, cx);
        } else {
            self.open_usage_insights_pane(window, cx);
        }
    }

    pub fn active_tab_automations_pane(&self) -> Option<PaneId> {
        self.workspace.active_tab().and_then(|tab| {
            tab.panes
                .iter()
                .find(|(_, info)| matches!(info.kind, PaneKind::Automations))
                .map(|(&pid, _)| pid)
        })
    }

    pub fn is_automations_open(&self) -> bool {
        self.active_tab_automations_pane().is_some()
    }

    pub fn open_automations_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.pane_menu = None;
        self.tab_menu = None;
        self.overlay = ActiveOverlay::None;

        let cwd = self.workspace.focused_cwd();
        let omp_bin = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.automation_runtime.set_environment(cwd.clone(), omp_bin);

        if let Some((tab_id, existing_id)) = self.workspace.find_automations_pane() {
            self.workspace.select_tab(tab_id);
            self.workspace.focus_pane(existing_id);
            let pane_cwd = self.pane_cwd(existing_id);
            let entity = self.ensure_automations_spawned(existing_id, pane_cwd, window, cx);
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            cx.notify();
            return;
        }

        let single_empty_terminal = self.workspace.active_tab().is_some_and(|tab| {
            if tab.root.pane_count() != 1 {
                return false;
            }
            let Some(pid) = tab.root.pane_ids().into_iter().next() else {
                return false;
            };
            let is_term = tab
                .panes
                .get(&pid)
                .is_some_and(|info| matches!(info.kind, PaneKind::Terminal));
            is_term
                && self
                    .panes
                    .get(&pid)
                    .is_none_or(|p| !p.read(cx).engine.has_user_input())
        });

        if single_empty_terminal
            && let Some((old_id, new_id)) = self.workspace.replace_single_pane_with_automations()
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            let entity = self.ensure_automations_spawned(new_id, cwd, window, cx);
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

        if let Some((new_id, _)) = self
            .workspace
            .open_automations_pane(SplitAxis::Horizontal)
        {
            let entity = self.ensure_automations_spawned(new_id, cwd, window, cx);
            let handle = entity.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
            self.schedule_session_save(cx);
        }
        cx.notify();
    }

    pub fn toggle_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        if let Some(pid) = self.active_tab_automations_pane() {
            self.close_pane_by_id(pid, window, cx);
        } else {
            self.open_automations_pane(window, cx);
        }
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        if self.overlay == ActiveOverlay::CommandPalette {
            self.close_overlays(window, cx);
        } else {
            self.overlay = ActiveOverlay::CommandPalette;
            let root = self.files.root_dir.clone();
            let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
            self.command_palette
                .prepare_open(&root, show_hidden, window, cx);
            cx.notify();
        }
    }

    pub fn focused_is_editable_file(&self) -> bool {
        self.workspace
            .focused_pane_id()
            .and_then(|pid| self.preview_panes.get(&pid))
            .is_some()
    }

    // ── Dock `+` quick-click vs long-hover launcher tray ─────────────────

    fn set_dock_plus_btn_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.dock_plus_hovering_btn = hovered;
        if hovered {
            if !self.dock_plus_menu_open {
                self._dock_plus_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(260))
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        if v.dock_plus_hovering_btn && !v.dock_plus_menu_open {
                            v.dock_plus_menu_open = true;
                            cx.notify();
                        }
                    });
                }));
            } else {
                self._dock_plus_task = None;
            }
        } else {
            self.schedule_dock_plus_close(cx);
        }
    }

    fn set_dock_plus_tray_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.dock_plus_hovering_tray = hovered;
        if hovered {
            self._dock_plus_task = None;
        } else {
            self.schedule_dock_plus_close(cx);
        }
    }

    fn schedule_dock_plus_close(&mut self, cx: &mut Context<Self>) {
        self._dock_plus_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let _ = this.update(cx, |v, cx| {
                if !v.dock_plus_hovering_btn && !v.dock_plus_hovering_tray && v.dock_plus_menu_open
                {
                    v.dock_plus_menu_open = false;
                    cx.notify();
                }
            });
        }));
    }

    fn dismiss_dock_plus_menu(&mut self, cx: &mut Context<Self>) {
        self._dock_plus_task = None;
        self.dock_plus_hovering_btn = false;
        self.dock_plus_hovering_tray = false;
        if self.dock_plus_menu_open {
            self.dock_plus_menu_open = false;
            cx.notify();
        }
    }

    // ── Tab & Pane Operations ────────────────────────────────────────────

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_dock_plus_menu(cx);
        let cwd = self.workspace.focused_cwd();
        let (_tid, pid) = self.workspace.create_tab(cwd);
        self.ensure_pane_spawned(pid, window, cx);
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    fn split_pane_by_id(
        &mut self,
        target: PaneId,
        axis: SplitAxis,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dock_plus_menu(cx);
        self.workspace.focus_pane(target);
        if let Some((new_pid, _cwd)) = self.workspace.split_focused(axis) {
            self.ensure_pane_spawned(new_pid, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    fn split_active(&mut self, axis: SplitAxis, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            self.split_pane_by_id(pid, axis, window, cx);
        }
    }

    fn record_recently_closed(&mut self, pane_id: PaneId) {
        let Some(info) = self
            .workspace
            .tabs
            .iter()
            .find_map(|t| t.panes.get(&pane_id))
            .cloned()
        else {
            return;
        };
        let (path, is_file) = match &info.kind {
            PaneKind::FilePreview { path } => (path.clone(), true),
            PaneKind::Terminal => (info.cwd.clone(), false),
            PaneKind::Settings
            | PaneKind::UsageInsights
            | PaneKind::Automations
            | PaneKind::Browser { .. }
            | PaneKind::SecretsVault
            | PaneKind::Memory
            | PaneKind::DiffReview { .. }
            | PaneKind::Agent { .. } => return,
        };
        let item = RecentlyClosedItem {
            title: info.display_name(),
            path: path.clone(),
            is_file,
        };
        self.recently_closed
            .retain(|existing| !(existing.is_file == is_file && existing.path == path));
        self.recently_closed.insert(0, item);
        self.recently_closed.truncate(6);
    }

    pub fn close_pane_by_id(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let closing_settings = matches!(self.pane_kind(pane_id), PaneKind::Settings);
        let confirm_running = cx.global::<AppThemeState>().settings.confirm_close_running;
        if confirm_running
            && let Some(pane) = self.panes.get(&pane_id)
            && pane.read(cx).engine.is_running()
            && pane.read(cx).engine.has_user_input()
        {
            let confirmed = self
                .close_confirm_pane
                .is_some_and(|(id, at)| id == pane_id && at.elapsed() < Duration::from_secs(3));
            if !confirmed {
                self.close_confirm_pane = Some((pane_id, Instant::now()));
                self.show_toast("Process running — press again to close".into(), cx);
                return;
            }
        }
        self.close_confirm_pane = None;
        self.record_recently_closed(pane_id);
        let (removed, spawned) = self.workspace.close_pane(pane_id);
        for pid in removed {
            self.panes.remove(&pid);
            self.pane_subs.remove(&pid);
            self.preview_panes.remove(&pid);
            self.preview_subs.remove(&pid);
            self.agent_panes.remove(&pid);
            self.agent_subs.remove(&pid);
            self.usage_panes.remove(&pid);
            self.usage_subs.remove(&pid);
            self.automations_panes.remove(&pid);
            self.automations_subs.remove(&pid);
            self.browser_panes.remove(&pid);
            self.browser_subs.remove(&pid);
            self.secrets_panes.remove(&pid);
            self.secrets_subs.remove(&pid);
            self.memory_panes.remove(&pid);
            self.memory_subs.remove(&pid);
            self.diff_review_panes.remove(&pid);
            self.diff_review_subs.remove(&pid);
        }
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        if closing_settings {
            self.settings_peeking = false;
            self.set_preview_theme_id(None, cx);
        }
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    fn close_tab_by_id(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.hovered_dock_tab == Some(tab_id) {
            self.hovered_dock_tab = None;
        }
        if let Some(focused) = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.focused_pane)
        {
            self.record_recently_closed(focused);
        }
        let (removed, spawned) = self.workspace.close_tab(tab_id);
        for pid in removed {
            self.panes.remove(&pid);
            self.pane_subs.remove(&pid);
            self.preview_panes.remove(&pid);
            self.preview_subs.remove(&pid);
            self.agent_panes.remove(&pid);
            self.agent_subs.remove(&pid);
            self.usage_panes.remove(&pid);
            self.usage_subs.remove(&pid);
            self.automations_panes.remove(&pid);
            self.automations_subs.remove(&pid);
            self.browser_panes.remove(&pid);
            self.browser_subs.remove(&pid);
            self.secrets_panes.remove(&pid);
            self.secrets_subs.remove(&pid);
            self.memory_panes.remove(&pid);
            self.memory_subs.remove(&pid);
            self.diff_review_panes.remove(&pid);
            self.diff_review_subs.remove(&pid);
        }
        self.collapsed_pane_groups.remove(&tab_id);
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    fn notify_active_tab_agents(&self, cx: &mut Context<Self>) {
        let active_pids: HashSet<PaneId> = self
            .workspace
            .active_tab()
            .map(|t| t.root.pane_ids().into_iter().collect())
            .unwrap_or_default();
        for (&pid, agent) in &self.agent_panes {
            let visible = self.window_active && active_pids.contains(&pid);
            agent.update(cx, |v, cx| {
                if visible {
                    // Call on_tab_activated BEFORE set_tab_visible(true) so it clears Done badge.
                    v.on_tab_activated(cx);
                }
                v.set_tab_visible(visible);
            });
        }
        for (&pid, term) in &self.panes {
            let visible = active_pids.contains(&pid);
            term.update(cx, |t, cx| t.set_tab_visible(visible, cx));
        }
    }

    fn scroll_active_tab_into_view(&self) {
        if let Some(idx) = self
            .workspace
            .tabs
            .iter()
            .position(|t| t.id == self.workspace.active_tab_id)
        {
            self.horizontal_tab_scroll.scroll_to_item(idx);
        }
    }

    fn handle_horizontal_tab_wheel(
        scroll: &gpui_kit::ScrollHandle,
        ev: &gpui_kit::ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        let delta = ev.delta.pixel_delta(px(28.0));
        // Translate vertical wheel over horizontal tab bars into smooth left/right scrolling;
        // native horizontal trackpad swipes (`delta.x != 0`) are already handled by `overflow_x_scroll`.
        if delta.x == px(0.0) && delta.y != px(0.0) {
            let max_x = f32::from(scroll.max_offset().x).max(0.0);
            if max_x > 0.5 {
                let cur = scroll.offset();
                let next_x = (f32::from(cur.x) + f32::from(delta.y)).clamp(-max_x, 0.0);
                scroll.set_offset(gpui_kit::point(px(next_x), cur.y));
                cx.stop_propagation();
            }
        }
    }

    fn select_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.select_tab(tab_id) {
            self.scroll_active_tab_into_view();
            if let Some(pid) = self.workspace.focused_pane_id() {
                self.notifications.mark_pane_read(pid);
            }
            self.notify_active_tab_agents(cx);
            self.sync_files_root_to_active_pane(cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn select_settings_category(
        &mut self,
        cat: SettingsCategory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_category = cat;
        self.settings_search_query.clear();
        self.settings_controls.search_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        self.settings_controls
            .content_scroll
            .set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(0.0)));
        if cat.is_agent_category() {
            self.refresh_agent_config_async(window, cx);
        }
        if cat == SettingsCategory::ProvidersAndKeys {
            self.refresh_provider_snapshot_async(cx);
        }
        if cat == SettingsCategory::SessionsAndPerf {
            self.probe_session_daemon_async(cx);
        }
        cx.notify();
    }

    pub fn probe_session_daemon_async(&mut self, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let (running, msg) = bg
                .spawn(async move {
                    let Some(sock) = term_core::default_daemon_socket_path() else {
                        return (false, "Socket path unavailable".to_string());
                    };
                    match term_core::DaemonClient::connect(&sock) {
                        Ok(mut client) => match client.ping() {
                            Ok(pong) => {
                                let pane_cnt = client.list_panes().map(|p| p.len()).unwrap_or(0);
                                (
                                    true,
                                    format!(
                                        "Running · PID {} · {} pane{} · up {}s",
                                        pong.pid,
                                        pane_cnt,
                                        if pane_cnt == 1 { "" } else { "s" },
                                        pong.uptime_secs
                                    ),
                                )
                            }
                            Err(_) => (false, "Not responding".to_string()),
                        },
                        Err(_) => (false, "Stopped (start on demand)".to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.settings_ui.daemon_running = running;
                view.settings_ui.daemon_status_text = Some(msg);
                view.sync_menubar_status(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_menubar_status(&self, cx: &App) {
        let launch_agent_installed =
            term_core::macos_launch_agent_path().is_some_and(|p| p.exists());
        let active_agents = self
            .agent_panes
            .values()
            .filter(|p| p.read(cx).activity_state() == AgentPaneActivity::Working)
            .count();
        let summary = self
            .settings_ui
            .daemon_status_text
            .clone()
            .unwrap_or_else(|| {
                if self.settings_ui.daemon_running {
                    "Running".to_string()
                } else {
                    "Stopped".to_string()
                }
            });
        crate::macos_menubar::update_status(crate::macos_menubar::MenuBarStatus {
            daemon_running: self.settings_ui.daemon_running,
            daemon_summary: summary,
            launch_agent_installed,
            active_agents,
        });
    }

    fn ensure_daemon_on_launch_async(&mut self, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let (running, msg) = bg
                .spawn(async move {
                    let Some(sock) = term_core::default_daemon_socket_path() else {
                        return (false, "Socket path unavailable".to_string());
                    };
                    let Ok(bin) = std::env::current_exe() else {
                        return (false, "Binary path unavailable".to_string());
                    };
                    match term_core::ensure_daemon_running(&sock, &bin) {
                        Ok(mut client) => match client.ping() {
                            Ok(pong) => {
                                let pane_cnt = client.list_panes().map(|p| p.len()).unwrap_or(0);
                                (
                                    true,
                                    format!(
                                        "Running · PID {} · {} pane{} · up {}s",
                                        pong.pid,
                                        pane_cnt,
                                        if pane_cnt == 1 { "" } else { "s" },
                                        pong.uptime_secs
                                    ),
                                )
                            }
                            Err(_) => (false, "Not responding".to_string()),
                        },
                        Err(e) => (false, format!("Stopped ({e})")),
                    }
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.settings_ui.daemon_running = running;
                view.settings_ui.daemon_status_text = Some(msg);
                view.sync_menubar_status(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn start_session_daemon_async(&mut self, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res: Result<String, String> = bg
                .spawn(async move {
                    let sock = term_core::default_daemon_socket_path()
                        .ok_or_else(|| "Could not resolve daemon socket path".to_string())?;
                    let bin = std::env::current_exe()
                        .map_err(|e| format!("Could not resolve TermEmu binary: {e}"))?;
                    let mut client = term_core::ensure_daemon_running(&sock, &bin)
                        .map_err(|e| format!("Failed to start session daemon: {e}"))?;
                    let pong = client
                        .ping()
                        .map_err(|e| format!("Daemon started but ping failed: {e}"))?;
                    Ok(format!("Running · PID {} · up {}s", pong.pid, pong.uptime_secs))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(msg) => {
                        view.settings_ui.daemon_running = true;
                        view.settings_ui.daemon_status_text = Some(msg);
                        view.show_toast("Session daemon started".to_string(), cx);
                    }
                    Err(err) => {
                        view.settings_ui.daemon_running = false;
                        view.settings_ui.daemon_status_text = Some(err.clone());
                        view.show_toast(err, cx);
                    }
                }
                view.sync_menubar_status(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn stop_session_daemon_async(&mut self, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res: Result<(), String> = bg
                .spawn(async move {
                    let sock = term_core::default_daemon_socket_path()
                        .ok_or_else(|| "Could not resolve daemon socket path".to_string())?;
                    let mut client = term_core::DaemonClient::connect(&sock)
                        .map_err(|e| format!("Daemon not running: {e}"))?;
                    client
                        .shutdown()
                        .map_err(|e| format!("Failed to stop daemon: {e}"))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(()) => {
                        view.settings_ui.daemon_running = false;
                        view.settings_ui.daemon_status_text =
                            Some("Stopped (start on demand)".to_string());
                        view.show_toast("Session daemon stopped".to_string(), cx);
                    }
                    Err(err) => {
                        view.show_toast(err, cx);
                    }
                }
                view.sync_menubar_status(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install_daemon_launch_agent(&mut self, cx: &mut Context<Self>) {
        let Some(plist_path) = term_core::macos_launch_agent_path() else {
            self.show_toast("LaunchAgent path unavailable".to_string(), cx);
            return;
        };
        let Some(sock) = term_core::default_daemon_socket_path() else {
            self.show_toast("Daemon socket path unavailable".to_string(), cx);
            return;
        };
        let Ok(bin) = std::env::current_exe() else {
            self.show_toast("Could not locate TermEmu binary".to_string(), cx);
            return;
        };
        let plist = term_core::format_macos_launch_agent_plist(&bin, &sock);
        if let Some(parent) = plist_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&plist_path, plist) {
            Ok(()) => {
                self.sync_menubar_status(cx);
                self.show_toast(
                    format!("Installed LaunchAgent at {}", plist_path.display()),
                    cx,
                );
            }
            Err(err) => self.show_toast(format!("Failed to write LaunchAgent: {err}"), cx),
        }
    }

    pub fn uninstall_daemon_launch_agent(&mut self, cx: &mut Context<Self>) {
        let Some(plist_path) = term_core::macos_launch_agent_path() else {
            self.show_toast("LaunchAgent path unavailable".to_string(), cx);
            return;
        };
        if !plist_path.exists() {
            self.sync_menubar_status(cx);
            return;
        }
        match std::fs::remove_file(&plist_path) {
            Ok(()) => {
                self.sync_menubar_status(cx);
                self.show_toast("Removed login LaunchAgent".to_string(), cx);
            }
            Err(err) => self.show_toast(format!("Failed to remove LaunchAgent: {err}"), cx),
        }
    }

    fn select_tab_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_is_settings() && self.overlay == ActiveOverlay::None {
            if let Some(&cat) = SettingsCategory::ALL.get(idx) {
                self.select_settings_category(cat, window, cx);
            }
            return;
        }
        if let Some(tab) = self.workspace.tabs.get(idx) {
            let id = tab.id;
            self.select_tab(id, window, cx);
        }
    }

    // ── Direct 1:1 Pointer Resize & Drag ─────────────────────────────────

    fn begin_split_resize(&mut self, split_id: SplitId, axis: SplitAxis, cx: &mut Context<Self>) {
        self.resizing_split = Some(ActiveSplitResize { split_id, axis });
        cx.notify();
    }

    fn begin_side_panel_resize(
        &mut self,
        target: SidePanelResizeTarget,
        start_x: f32,
        cx: &mut Context<Self>,
    ) {
        let settings = &cx.global::<AppThemeState>().settings;
        let start_width = match target {
            SidePanelResizeTarget::Explorer => {
                self.live_files_width.unwrap_or(settings.files_panel_width)
            }
            SidePanelResizeTarget::Companion => self
                .live_companion_width
                .unwrap_or(settings.companion_panel_width),
        };
        self.resizing_side_panel = Some(ActiveSidePanelResize {
            target,
            start_x,
            start_width,
        });
        cx.notify();
    }

    fn begin_rail_resize(&mut self, start_x: f32, is_right: bool, cx: &mut Context<Self>) {
        let start_width = self
            .live_rail_width
            .unwrap_or(cx.global::<AppThemeState>().settings.rail_width)
            .clamp(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH);
        self.resizing_rail = Some(ActiveRailResize {
            start_x,
            start_width,
            is_right,
        });
        cx.notify();
    }

    fn handle_root_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.resizing_split {
            let bounds_opt = self.split_bounds.borrow().get(&drag.split_id).copied();
            if let Some(bounds) = bounds_opt {
                let ratio = match drag.axis {
                    SplitAxis::Horizontal => {
                        let w = f32::from(bounds.size.width).max(1.0);
                        (f32::from(ev.position.x - bounds.origin.x) / w)
                            .clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
                    }
                    SplitAxis::Vertical => {
                        let h = f32::from(bounds.size.height).max(1.0);
                        (f32::from(ev.position.y - bounds.origin.y) / h)
                            .clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
                    }
                };
                for tab in &mut self.workspace.tabs {
                    if tab.root.set_ratio(drag.split_id, ratio) {
                        break;
                    }
                }
                cx.notify();
            }
            return;
        }

        if let Some(drag) = self.resizing_pip {
            let zoom = app_zoom().max(0.5);
            let dx = (f32::from(ev.position.x) - drag.start_x) / zoom;
            let dy = (f32::from(ev.position.y) - drag.start_y) / zoom;
            let (dw, dh) = match drag.corner {
                PipCorner::BottomRight => (-dx, -dy),
                PipCorner::BottomLeft => (dx, -dy),
                PipCorner::TopRight => (-dx, dy),
                PipCorner::TopLeft => (dx, dy),
            };
            if let Some(pip) = &mut self.pip_pane {
                pip.width = (drag.start_w + dw).clamp(300.0, 960.0);
                pip.height = (drag.start_h + dh).clamp(210.0, 740.0);
                cx.notify();
            }
            return;
        }

        if let Some(drag) = self.resizing_rail {
            let dx = (f32::from(ev.position.x) - drag.start_x) / app_zoom().max(0.5);
            let raw = if drag.is_right {
                drag.start_width - dx
            } else {
                drag.start_width + dx
            };
            self.live_rail_width = Some(raw.clamp(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH));
            cx.notify();
            return;
        }

        if let Some(drag) = self.resizing_side_panel {
            let dx = (f32::from(ev.position.x) - drag.start_x) / app_zoom().max(0.5);
            match drag.target {
                SidePanelResizeTarget::Explorer => {
                    self.live_files_width = Some((drag.start_width + dx).clamp(170.0, 420.0));
                }
                SidePanelResizeTarget::Companion => {
                    self.live_companion_width =
                        Some((drag.start_width - dx).clamp(240.0, 560.0));
                }
            }
            cx.notify();
            return;
        }
    }

    fn finish_mouse_resizes(&mut self, cx: &mut Context<Self>) {
        let mut dirty = false;
        if self.resizing_split.take().is_some() {
            dirty = true;
        }
        if let Some(drag) = self.resizing_side_panel.take() {
            match drag.target {
                SidePanelResizeTarget::Explorer => {
                    if let Some(w) = self.live_files_width.take() {
                        self.mutate_settings(|s| s.files_panel_width = w, cx);
                    }
                }
                SidePanelResizeTarget::Companion => {
                    if let Some(w) = self.live_companion_width.take() {
                        self.mutate_settings(|s| s.companion_panel_width = w, cx);
                    }
                }
            }
            dirty = true;
        }
        if self.resizing_rail.take().is_some() {
            if let Some(w) = self.live_rail_width.take() {
                self.mutate_settings(|s| s.rail_width = w, cx);
            }
            dirty = true;
        }
        if self.settings_peeking {
            self.settings_peeking = false;
            dirty = true;
        }
        if self.dragging_pane.take().is_some() {
            self.pane_drop_target = None;
            dirty = true;
        }
        if self.settings_thinking_drag_ratio.take().is_some() {
            dirty = true;
        }
        if self.resizing_pip.take().is_some() {
            dirty = true;
        }
        if dirty {
            cx.notify();
        }
    }

    /// Explicit app-owned macOS titlebar drag zone (`app_owns_titlebar_drag: true`).
    fn window_drag_zone(&self, id: &'static str) -> Stateful<Div> {
        let armed = Rc::clone(&self.window_drag_armed);
        let release = Rc::clone(&self.window_drag_armed);
        let disarm = Rc::clone(&self.window_drag_armed);
        let moving = Rc::clone(&self.window_drag_armed);
        div()
            .id(id)
            .on_mouse_down(MouseButton::Left, move |_, _, _| armed.set(true))
            .on_mouse_up(MouseButton::Left, move |_, _, _| release.set(false))
            .on_mouse_down_out(move |_, _, _| disarm.set(false))
            .on_mouse_move(move |ev, window, _| {
                if ev.dragging() && moving.replace(false) {
                    window.start_window_move();
                }
            })
            .window_control_area(WindowControlArea::Drag)
            .on_click(|click, window, _| {
                if click.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
    }

    fn toggle_pane_group_expanded(&mut self, tab_id: TabId, cx: &mut Context<Self>) {
        if !self.collapsed_pane_groups.remove(&tab_id) {
            self.collapsed_pane_groups.insert(tab_id);
        }
        cx.notify();
    }

    fn update_pane_drop_target(
        &mut self,
        source: PaneId,
        target: Option<(PaneId, PaneDropZone)>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.dragging_pane != Some(source) || self.pane_drop_target != target;
        self.dragging_pane = Some(source);
        self.pane_drop_target = target;
        if changed {
            cx.notify();
        }
    }

    fn finish_pane_drop(
        &mut self,
        source: PaneId,
        target: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = self
            .pane_drop_target
            .filter(|(tid, _)| *tid == target)
            .map(|(_, z)| z)
            .unwrap_or(PaneDropZone::Center);
        self.dragging_pane = None;
        self.pane_drop_target = None;
        if self.workspace.move_pane_in_active_tab(source, target, zone) {
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
        }
        cx.notify();
    }

    // ── Command Palette Actions & Key Routing ────────────────────────────

    pub fn execute_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let PaletteAction::ApplyTheme(id) = action {
            self.overlay = ActiveOverlay::None;
            self.dock_plus_menu_open = false;
            self.recording_shortcut_id = None;
            self.command_palette.reset(window, cx);
            self.apply_theme_pack(&id, cx);
            self.focus_active_pane(window, cx);
            cx.notify();
            return;
        }
        self.close_overlays(window, cx);
        match action {
            PaletteAction::SetLayout(mode) => self.set_layout_mode(mode, cx),
            PaletteAction::ToggleRailSide => self.toggle_rail_side(cx),
            PaletteAction::ToggleRail => self.toggle_rail_collapsed(cx),
            PaletteAction::ApplyDesignSchema(id) => self.apply_design_schema(id, window, cx),
            PaletteAction::ApplyTheme(id) => self.apply_theme_pack(&id, cx),
            PaletteAction::SetAgentBackdrop(style) => {
                self.mutate_settings(|s| s.agent_backdrop_style = style, cx);
                self.show_toast(format!("Agent backdrop: {}", style.label()), cx);
            }
            PaletteAction::OpenFile(path) => self.open_file_in_viewer(path, window, cx),
            PaletteAction::SaveFile => {
                if let Some(pid) = self.workspace.focused_pane_id()
                    && let Some(editor) = self.preview_panes.get(&pid).cloned()
                {
                    editor.update(cx, |v, cx| v.save_to_disk(cx));
                }
            }
            PaletteAction::OpenAgent => self.open_omp_agent(window, cx),
            PaletteAction::OpenAgentHistory => self.open_agent_history(window, cx),
            PaletteAction::ToggleFoldWork => self.toggle_agent_fold_work(window, cx),
            PaletteAction::CustomizeAgentView => self.open_agent_customize_studio(window, cx),
            PaletteAction::ResumeAgentSession { cwd, session_id } => {
                let target_cwd = if cwd.is_dir() {
                    cwd
                } else {
                    self.workspace.focused_cwd()
                };
                self.open_agent_acp_pane_in_dir(Some(session_id), target_cwd, window, cx);
            }
            PaletteAction::OpenAgentKind(kind) => self.open_agent_kind(kind, window, cx),
            PaletteAction::OpenBrowser => {
                self.open_browser_pane(String::new(), BrowserPlacement::Pane, window, cx);
            }
            PaletteAction::OpenBrowserPip => {
                self.open_browser_pane(String::new(), BrowserPlacement::Pip, window, cx);
            }
            PaletteAction::PopOutPaneToPip => {
                if let Some(pid) = self.workspace.focused_pane_id() {
                    self.pop_out_pane_to_pip(pid, window, cx);
                }
            }
            PaletteAction::ToggleSecretsVault => self.toggle_secrets_vault(window, cx),
            PaletteAction::ToggleMemory => self.toggle_memory(window, cx),
            PaletteAction::ToggleAgentInterface => self.toggle_agent_interface(window, cx),
            PaletteAction::OpenSkillsMarketplace => {
                self.open_skills_marketplace(None, None, None, window, cx);
            }
            PaletteAction::OpenMcpMarketplace => {
                self.open_mcp_marketplace(None, None, None, window, cx);
            }
            PaletteAction::ToggleAutomations => self.toggle_automations(window, cx),
            PaletteAction::ToggleUsageInsights => self.toggle_usage_insights(window, cx),
            PaletteAction::SetEditorKeymap(km) => {
                self.mutate_settings(|s| s.editor_keymap = km, cx);
                self.show_toast(format!("Editor bindings: {}", km.label()), cx);
            }
            PaletteAction::NewTab => self.new_tab(window, cx),
            PaletteAction::RenameTab => {
                let tid = self.workspace.active_tab_id;
                self.begin_rename_tab(tid, window, cx);
            }
            PaletteAction::ChangeFolder => {
                let tid = self.workspace.active_tab_id;
                self.prompt_change_tab_folder(tid, window, cx);
            }
            PaletteAction::SplitRight => self.split_active(SplitAxis::Horizontal, window, cx),
            PaletteAction::SplitDown => self.split_active(SplitAxis::Vertical, window, cx),
            PaletteAction::MovePane(dir) => {
                if self.workspace.swap_focused_with_neighbor(dir) {
                    cx.notify();
                }
            }
            PaletteAction::RebalancePanes => {
                if self.workspace.rebalance_active_tab() {
                    self.show_toast("Splits rebalanced".into(), cx);
                }
            }
            PaletteAction::ToggleMaximize => {
                self.workspace.toggle_maximize_focused();
                cx.notify();
            }
            PaletteAction::ToggleGit => self.toggle_git_panel(cx),
            PaletteAction::ToggleFiles => self.toggle_files_panel(cx),
            PaletteAction::ToggleFind => {
                if let Some(pid) = self.workspace.focused_pane_id() {
                    if let Some(pane) = self.panes.get(&pid).cloned() {
                        pane.update(cx, |p, cx| p.toggle_find(cx));
                    } else if let Some(ed) = self.preview_panes.get(&pid).cloned() {
                        ed.update(cx, |e, cx| e.open_search(window, cx));
                    }
                }
            }
            PaletteAction::ToggleNotifications => self.toggle_notifications(window, cx),
            PaletteAction::JumpToLatestNotification => {
                self.jump_to_latest_notification(window, cx);
            }
            PaletteAction::ToggleDoNotDisturb => self.toggle_do_not_disturb(cx),
            PaletteAction::ConfigureAgentHooks => self.open_notification_settings(window, cx),
            PaletteAction::SendTestNotification => self.send_test_agent_notification(window, cx),
            PaletteAction::OpenSettings => self.toggle_settings(window, cx),
            PaletteAction::CheckForUpdates => {
                self.settings_category = SettingsCategory::SessionsAndPerf;
                self.open_settings_pane(window, cx);
                self.check_for_updates(true, cx);
            }
            PaletteAction::SelectTab(id) => self.select_tab(id, window, cx),
            PaletteAction::ReopenClosed(item) => {
                self.recently_closed
                    .retain(|e| !(e.is_file == item.is_file && e.path == item.path));
                if item.is_file {
                    self.open_file_in_viewer(item.path, window, cx);
                } else {
                    let (_tid, pid) = self.workspace.create_tab(item.path);
                    self.ensure_pane_spawned(pid, window, cx);
                    self.focus_active_pane(window, cx);
                    cx.notify();
                }
            }
        }
    }

    fn capture_palette_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if self.is_settings_open()
            && let Some(rec_id) = self.recording_shortcut_id
        {
            let no_mods = !ks.modifiers.platform
                && !ks.modifiers.control
                && !ks.modifiers.alt
                && !ks.modifiers.shift;
            if ks.key == "escape" && no_mods {
                self.cancel_recording_shortcut(cx);
                cx.stop_propagation();
                return;
            }
            if matches!(ks.key.as_str(), "backspace" | "delete") && no_mods {
                self.set_shortcut_override(rec_id, String::new(), cx);
                cx.stop_propagation();
                return;
            }
            if let Some(spec) = keystroke_to_binding_spec(ks) {
                self.set_shortcut_override(rec_id, spec, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.rename_tab.tab_id.is_some() {
            match ks.key.as_str() {
                "escape" => {
                    self.cancel_rename_tab(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    self.commit_rename_tab(Some(window), cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if ks.key == "escape" {
            if self.settings_peeking {
                self.set_settings_peeking(false, cx);
                cx.stop_propagation();
                return;
            }
            if self.pane_menu.is_some() || self.tab_menu.is_some() {
                self.pane_menu = None;
                self.tab_menu = None;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if self.overlay == ActiveOverlay::Notifications {
                self.close_overlays(window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.overlay == ActiveOverlay::SkillsMarketplace {
            if self.handle_skills_marketplace_key(
                ks.key.as_str(),
                ks.modifiers.shift,
                ks.modifiers.platform,
                window,
                cx,
            ) {
                cx.stop_propagation();
            }
            return;
        }
        if self.overlay == ActiveOverlay::McpMarketplace {
            if self.handle_mcp_marketplace_key(
                ks.key.as_str(),
                ks.modifiers.platform,
                window,
                cx,
            ) {
                cx.stop_propagation();
            }
            return;
        }
        if self.overlay != ActiveOverlay::CommandPalette {
            return;
        }
        let grouped = self.command_palette.filter == PaletteFilter::All
            && self.command_palette.query.trim().is_empty();
        match ks.key.as_str() {
            "escape" => {
                self.close_overlays(window, cx);
                cx.stop_propagation();
            }
            "up" => {
                let items = build_palette_items(self, cx);
                if !items.is_empty() {
                    let next = (self.command_palette.selected + items.len() - 1) % items.len();
                    self.command_palette.selected = next;
                    let vis = visual_index_for_selection(&items, next, grouped);
                    self.command_palette.scroll.scroll_to_item(vis);
                    self.sync_palette_theme_preview(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "down" => {
                let items = build_palette_items(self, cx);
                if !items.is_empty() {
                    let next = (self.command_palette.selected + 1) % items.len();
                    self.command_palette.selected = next;
                    let vis = visual_index_for_selection(&items, next, grouped);
                    self.command_palette.scroll.scroll_to_item(vis);
                    self.sync_palette_theme_preview(cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "enter" => {
                let items = build_palette_items(self, cx);
                if let Some(item) = items.get(self.command_palette.selected).cloned() {
                    self.execute_palette_action(item.action, window, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn handle_shell_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if self.dock_plus_menu_open && ks.key == "escape" {
            self.dismiss_dock_plus_menu(cx);
            cx.stop_propagation();
            return;
        }
        if self.focused_is_settings() && self.overlay == ActiveOverlay::None {
            if ks.key == "escape" {
                if let Some(pid) = self.active_tab_settings_pane() {
                    self.recording_shortcut_id = None;
                    self.close_pane_by_id(pid, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            if ks.modifiers.platform
                && !ks.modifiers.shift
                && !ks.modifiers.alt
                && !ks.modifiers.control
            {
                let target_cat = match ks.key.as_str() {
                    "1" => Some(SettingsCategory::Appearance),
                    "2" => Some(SettingsCategory::Terminal),
                    "3" => Some(SettingsCategory::Prompt),
                    "4" => Some(SettingsCategory::FilesAndEditor),
                    "5" => Some(SettingsCategory::AgentsAndChat),
                    "6" => Some(SettingsCategory::ProvidersAndKeys),
                    "7" => Some(SettingsCategory::IsolationAndTools),
                    "8" => Some(SettingsCategory::OmpConfig),
                    "9" => Some(SettingsCategory::Notifications),
                    _ => None,
                };
                if let Some(cat) = target_cat {
                    self.select_settings_category(cat, window, cx);
                    cx.stop_propagation();
                    return;
                }
            }
            return;
        }
        // Recover from orphaned focus (e.g. after switching tabs, closing an overlay, or
        // hiding a native WKWebView) when a Terminal or Agent pane is active so typing works
        // immediately without an extra click.
        if self.overlay == ActiveOverlay::None
            && self.rename_tab.tab_id.is_none()
            && self.pane_menu.is_none()
            && self.tab_menu.is_none()
            && (window.focused(cx).is_none() || self.focus_handle.is_focused(window))
            && let Some(pid) = self.workspace.focused_pane_id()
        {
            if let Some(agent) = self.agent_panes.get(&pid).cloned() {
                if agent.update(cx, |v, cx| v.try_type_into_composer(event, window, cx)) {
                    cx.stop_propagation();
                }
            } else if let Some(term) = self.panes.get(&pid).cloned() {
                if !ks.modifiers.platform {
                    crate::browser_pane::ensure_gpui_first_responder(window, true);
                    let handle = term.read(cx).focus_handle.clone();
                    window.focus(&handle, cx);
                    term.update(cx, |p, cx| p.handle_key_down(event, window, cx));
                    cx.stop_propagation();
                }
            }
        }
    }

    // ── Calm Pane Chrome & Split Tree ────────────────────────────────────

    fn render_pane_header(
        &self,
        pane_id: PaneId,
        is_focused: bool,
        is_maximized: bool,
        tall_top_row: bool,
        traffic_light_inset: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let done_col = tokens.success;
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;
        let pane_title: SharedString = self.pane_title(pane_id).into();
        let pane_title_lbl = pane_title.clone();
        let (hdr_icon, hdr_icon_color, editor_meta) = match self.pane_kind(pane_id) {
            PaneKind::FilePreview { path } => {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let (ico, col) = if path.is_dir() {
                    (IconName::Folder, tokens.ansi_palette[3])
                } else {
                    language_icon_and_color(name, &tokens)
                };
                let rel_parent = path
                    .parent()
                    .map(|parent| {
                        parent
                            .strip_prefix(&self.files.root_dir)
                            .ok()
                            .and_then(|r| {
                                let s = r.to_string_lossy();
                                (!s.is_empty()).then(|| s.into_owned())
                            })
                            .or_else(|| {
                                parent
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                            })
                    })
                    .flatten();
                let (is_dirty, can_edit, copied) = self
                    .preview_panes
                    .get(&pane_id)
                    .map(|e| {
                        let v = e.read(cx);
                        (v.is_dirty, v.can_edit(), v.copied_feedback)
                    })
                    .unwrap_or((false, false, false));
                (ico, col, Some((rel_parent, path, is_dirty, can_edit, copied)))
            }
            PaneKind::Terminal => (
                IconName::Terminal,
                if is_focused {
                    tokens.text_muted
                } else {
                    tokens.text_faint
                },
                None,
            ),
            PaneKind::Settings => (IconName::Settings, tokens.accent, None),
            PaneKind::UsageInsights => (IconName::ChartSpline, tokens.accent, None),
            PaneKind::Automations => (IconName::Workflow, tokens.accent, None),
            PaneKind::Agent { .. } => (IconName::Sparkles, tokens.accent, None),
            PaneKind::Browser { .. } => (IconName::Globe, tokens.accent, None),
            PaneKind::SecretsVault => (IconName::ShieldCheck, tokens.accent, None),
            PaneKind::Memory => (IconName::Brain, tokens.accent, None),
            PaneKind::DiffReview { .. } => (IconName::FileDiff, tokens.accent, None),
        };
        let hdr_agent_kind = match self.pane_kind(pane_id) {
            PaneKind::Agent { agent, .. } => Some(agent),
            PaneKind::Terminal => detect_agent_name(&pane_title, None)
                .and_then(AgentKind::from_detected_name),
            _ => None,
        };
        let hdr_activity = self.pane_activity(pane_id, cx);
        let reduce_motion = cx.reduce_motion();
        let hdr_icon_el: AnyElement = if let Some(agent) = hdr_agent_kind {
            render_provider_svg(agent.brand_icon_key(), 12.0, rgb_hex(agent.accent_hex()))
                .into_any_element()
        } else {
            Icon::new(hdr_icon)
                .size(px(12.0))
                .flex_none()
                .text_color(hdr_icon_color)
                .into_any_element()
        };

        let rel_dir = editor_meta.as_ref().and_then(|(r, _, _, _, _)| r.clone());
        let is_dirty = editor_meta.as_ref().is_some_and(|(_, _, d, _, _)| *d);
        let can_edit = editor_meta.as_ref().is_some_and(|(_, _, _, c, _)| *c);
        let is_copied = editor_meta.as_ref().is_some_and(|(_, _, _, _, cp)| *cp);
        let is_editor = editor_meta.is_some();

        div()
            .id(SharedString::from(format!("pane-hdr-{}", pane_id.0)))
            .h(if tall_top_row {
                px(row_h + 10.0)
            } else {
                tokens.row_height
            })
            .pl(px(if traffic_light_inset { 78.0 } else { 10.0 }))
            .pr(px(10.0))
            .flex_none()
            .bg(tokens.pane_header_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .cursor(CursorStyle::OpenHand)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                    this.open_pane_context_menu(pane_id, ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(
                DraggedPane { pane_id },
                move |_, _, _, cx| {
                    cx.new(|_| DraggedPaneGhost {
                        label: pane_title.clone(),
                    })
                },
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(hdr_icon_el)
                    .child(
                        div()
                            .flex_none()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(if is_focused || hdr_activity == AgentPaneActivity::Working {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if hdr_activity == AgentPaneActivity::Working {
                                tokens.text_muted
                            } else if is_focused {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(if hdr_activity == AgentPaneActivity::Working {
                                render_vanta_shimmer_text(
                                    pane_title_lbl,
                                    self.sidebar_anim_phase,
                                    tokens.text_muted,
                                    tokens.text,
                                    reduce_motion,
                                )
                            } else {
                                pane_title_lbl.into_any_element()
                            }),
                    )
                    .when(hdr_activity == AgentPaneActivity::NeedsInput, |d| {
                        d.child(
                            div()
                                .px(px(5.5))
                                .h(px(15.0))
                                .flex_none()
                                .rounded_full()
                                .bg(kt.warning.opacity(0.18))
                                .flex()
                                .items_center()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(kt.warning)
                                .child("Needs input"),
                        )
                    })
                    .when(hdr_activity == AgentPaneActivity::Done, |d| {
                        d.child(
                            div()
                                .px(px(5.5))
                                .h(px(15.0))
                                .flex_none()
                                .rounded_full()
                                .bg(done_col.opacity(0.16))
                                .border_1()
                                .border_color(done_col.opacity(0.36))
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(done_col)
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(px(9.0))
                                        .flex_none()
                                        .text_color(done_col),
                                )
                                .child("Done"),
                        )
                    })
                    .when(is_dirty, |d| {
                        d.child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_none()
                                .rounded_full()
                                .bg(kt.warning),
                        )
                    })
                    .when_some(
                        (!is_focused)
                            .then(|| self.notifications.highest_unread_kind_for_pane(pane_id))
                            .flatten(),
                        |d, nkind| {
                            d.child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(kind_color(nkind, &kt, &tokens)),
                            )
                        },
                    )
                    .when_some(rel_dir, |d, dir| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.0))
                                .text_color(tokens.text_muted.opacity(0.75))
                                .child(dir),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(is_editor && can_edit && is_dirty, |d| {
                        d.child(self.pane_hdr_btn(
                            SharedString::from(format!("ph-sv-{}", pane_id.0)),
                            IconName::Save,
                            "Save file (⌘S)",
                            hover_bg,
                            kt.warning,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(ed) = this.preview_panes.get(&pane_id).cloned() {
                                    ed.update(cx, |v, cx| v.save_to_disk(cx));
                                }
                            }),
                        ))
                    })
                    .when(is_editor, |d| {
                        d.child(self.pane_hdr_btn(
                            SharedString::from(format!("ph-cp-{}", pane_id.0)),
                            if is_copied {
                                IconName::Check
                            } else {
                                IconName::Copy
                            },
                            if is_copied {
                                "Copied"
                            } else {
                                "Copy file contents"
                            },
                            hover_bg,
                            if is_copied {
                                kt.success
                            } else {
                                tokens.text_muted
                            },
                            cx.listener(move |this, _, _, cx| {
                                if let Some(ed) = this.preview_panes.get(&pane_id).cloned() {
                                    ed.update(cx, |v, cx| v.copy_contents(cx));
                                }
                            }),
                        ))
                    })
                    .child(self.pane_hdr_btn(
                        SharedString::from(format!("ph-sr-{}", pane_id.0)),
                        IconName::Columns2,
                        "Split right (⌘D)",
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, window, cx| {
                            this.split_pane_by_id(pane_id, SplitAxis::Horizontal, window, cx);
                        }),
                    ))
                    .child(self.pane_hdr_btn(
                        SharedString::from(format!("ph-sd-{}", pane_id.0)),
                        IconName::Rows2,
                        "Split down (⌘⇧D)",
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, window, cx| {
                            this.split_pane_by_id(pane_id, SplitAxis::Vertical, window, cx);
                        }),
                    ))
                    .child(self.pane_hdr_btn(
                        SharedString::from(format!("ph-pip-{}", pane_id.0)),
                        IconName::PictureInPicture2,
                        "Float on top (PiP · ⌥⌘P)",
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, window, cx| {
                            this.pop_out_pane_to_pip(pane_id, window, cx);
                        }),
                    ))
                    .child(self.pane_hdr_btn(
                        SharedString::from(format!("ph-mx-{}", pane_id.0)),
                        if is_maximized {
                            IconName::Minimize2
                        } else {
                            IconName::Maximize2
                        },
                        if is_maximized {
                            "Restore pane"
                        } else {
                            "Maximize pane (⌘⇧↵)"
                        },
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, _, cx| {
                            this.workspace.focus_pane(pane_id);
                            this.workspace.toggle_maximize_focused();
                            cx.notify();
                        }),
                    ))
                    .child(self.pane_hdr_btn(
                        SharedString::from(format!("ph-cl-{}", pane_id.0)),
                        IconName::X,
                        "Close pane (⌘W)",
                        hover_bg,
                        tokens.text_muted,
                        cx.listener(move |this, _, window, cx| {
                            this.close_pane_by_id(pane_id, window, cx);
                        }),
                    )),
            )
            .into_any_element()
    }

    fn pane_hdr_btn(
        &self,
        id: SharedString,
        icon: IconName,
        tip: &'static str,
        hover_bg: gpui_kit::Hsla,
        icon_color: gpui_kit::Hsla,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> AnyElement {
        div()
            .id(id)
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(4.0))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
            .on_click(move |ev, w, cx| {
                on_click(ev, w, cx);
                cx.stop_propagation();
            })
            .child(Icon::new(icon).size(px(11.0)).text_color(icon_color))
            .into_any_element()
    }

    fn render_drop_zone_preview(zone: PaneDropZone, accent: gpui_kit::Hsla) -> AnyElement {
        let mut box_el = div()
            .absolute()
            .bg(accent.opacity(0.16))
            .border_1()
            .border_color(accent.opacity(0.70))
            .rounded(px(8.0));
        box_el = match zone {
            PaneDropZone::Center => box_el.inset(px(6.0)),
            PaneDropZone::Left => box_el.top(px(4.0)).bottom(px(4.0)).left(px(4.0)).w(relative(0.46)),
            PaneDropZone::Right => box_el.top(px(4.0)).bottom(px(4.0)).right(px(4.0)).w(relative(0.46)),
            PaneDropZone::Top => box_el.left(px(4.0)).right(px(4.0)).top(px(4.0)).h(relative(0.46)),
            PaneDropZone::Bottom => box_el.left(px(4.0)).right(px(4.0)).bottom(px(4.0)).h(relative(0.46)),
        };
        box_el.into_any_element()
    }

    fn render_split_node(
        &mut self,
        node: &SplitNode,
        focused_pane: Option<PaneId>,
        pane_count: usize,
        is_maximized: bool,
        show_chrome: bool,
        has_radius: bool,
        has_margin: bool,
        top_row_traffic_lights: bool,
        is_top_left_leaf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let is_carded = has_radius || has_margin;
        match node {
            SplitNode::Leaf { pane_id } => {
                let pane_id = *pane_id;
                let kind = self.pane_kind(pane_id);
                let is_file_preview = matches!(kind, PaneKind::FilePreview { .. });
                let is_settings_pane = matches!(kind, PaneKind::Settings);
                let is_usage_pane = matches!(kind, PaneKind::UsageInsights);
                let is_automations_pane = matches!(kind, PaneKind::Automations);
                let kind_tag = match &kind {
                    PaneKind::Terminal => "term",
                    PaneKind::FilePreview { .. } => "file",
                    PaneKind::Agent { .. } => "agent",
                    PaneKind::Settings => "settings",
                    PaneKind::UsageInsights => "usage",
                    PaneKind::Automations => "automations",
                    PaneKind::Browser { .. } => "browser",
                    PaneKind::SecretsVault => "secrets",
                    PaneKind::Memory => "memory",
                    PaneKind::DiffReview { .. } => "diff",
                };
                let kind_t = sample_enter(
                    SharedString::from(format!("pane-kind-{}-{kind_tag}", pane_id.0)),
                    160,
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                let view_el: AnyElement = match kind {
                    PaneKind::Terminal => {
                        self.ensure_pane_spawned(pane_id, window, cx).into_any_element()
                    }
                    PaneKind::FilePreview { path } => self
                        .ensure_preview_spawned(pane_id, path, window, cx)
                        .into_any_element(),
                    PaneKind::Agent { agent, session_id } => {
                        let cwd = self.pane_cwd(pane_id);
                        self.ensure_agent_spawned(
                            pane_id,
                            agent,
                            cwd,
                            session_id,
                            false,
                            None,
                            window,
                            cx,
                        )
                        .into_any_element()
                    }
                    PaneKind::UsageInsights => self
                        .ensure_usage_spawned(pane_id, window, cx)
                        .into_any_element(),
                    PaneKind::Settings => {
                        let full_page = pane_count == 1 || is_maximized;
                        render_settings_pane(self, pane_id, full_page, window, cx)
                    }
                    PaneKind::Automations => {
                        let cwd = self.pane_cwd(pane_id);
                        self.ensure_automations_spawned(pane_id, cwd, window, cx)
                            .into_any_element()
                    }
                    PaneKind::Browser { url } => self
                        .ensure_browser_spawned(pane_id, url, false, window, cx)
                        .into_any_element(),
                    PaneKind::SecretsVault => self
                        .ensure_secrets_spawned(pane_id, window, cx)
                        .into_any_element(),
                    PaneKind::Memory => {
                        let cwd = self.pane_cwd(pane_id);
                        self.ensure_memory_spawned(pane_id, cwd, window, cx)
                            .into_any_element()
                    }
                    PaneKind::DiffReview {
                        repo_root,
                        focus_path,
                        agent_pane_id,
                    } => {
                        let mode = if let Some(aid) = agent_pane_id {
                            DiffReviewMode::AgentReview { agent_pane_id: aid }
                        } else {
                            DiffReviewMode::Git(GitDiffScope::WorkingTree)
                        };
                        self.ensure_diff_review_spawned(
                            pane_id,
                            repo_root,
                            mode,
                            focus_path,
                            agent_pane_id,
                            window,
                            cx,
                        )
                        .into_any_element()
                    }
                };
                let is_focused = focused_pane == Some(pane_id);
                let peeking_this_pane = is_settings_pane && self.settings_peeking;
                let veil_target = if is_focused || pane_count <= 1 || peeking_this_pane {
                    0.0
                } else {
                    (1.0 - tokens.unfocused_pane_opacity).clamp(0.0, 0.45)
                };
                let veil_alpha = spring_f32(
                    ("pane-focus-veil", pane_id.0.as_u128() as u64),
                    veil_target,
                    nav_spring(),
                    window,
                    cx,
                )
                .clamp(0.0, 0.45);
                let show_hdr = !is_settings_pane
                    && !is_usage_pane
                    && !is_automations_pane
                    && (pane_count > 1 || is_maximized || is_file_preview);
                let drop_zone = self
                    .pane_drop_target
                    .filter(|(tid, _)| *tid == pane_id)
                    .map(|(_, z)| z);

                let bounds_cell = Rc::new(Cell::new(Bounds::default()));
                let bounds_writer = Rc::clone(&bounds_cell);
                let bounds_reader = Rc::clone(&bounds_cell);

                let radius = if has_radius {
                    tokens.pane_radius
                } else {
                    px(0.0)
                };
                let paint_card_bg = show_chrome || is_carded;
                let border_color = if peeking_this_pane {
                    tokens.pane_border.opacity(0.25)
                } else if is_focused && pane_count > 1 {
                    tokens.border_strong
                } else {
                    tokens.pane_border
                };
                let veil_color = if tokens.is_dark {
                    gpui_kit::Hsla::black()
                } else {
                    tokens.term_bg
                };

                div()
                    .id(SharedString::from(format!("pane-card-{}", pane_id.0)))
                    .relative()
                    .size_full()
                    .rounded(radius)
                    .when(paint_card_bg && !peeking_this_pane, |d| d.bg(tokens.pane_bg))
                    .when(peeking_this_pane, |d| d.bg(tokens.pane_bg.opacity(0.06)))
                    .when(!paint_card_bg && is_file_preview, |d| {
                        d.bg(tokens.term_bg.opacity(0.20))
                    })
                    .when(is_carded, |d| d.border_1().border_color(border_color))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if is_settings_pane && this.workspace.focus_pane(pane_id) {
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            if !is_automations_pane {
                                this.open_pane_context_menu(pane_id, ev.position, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .on_drag_move::<DraggedPane>(cx.listener(
                        move |this, ev: &DragMoveEvent<DraggedPane>, _, cx| {
                            let src = ev.drag(cx).pane_id;
                            if src == pane_id {
                                return;
                            }
                            let b = bounds_reader.get();
                            if b.contains(&ev.event.position) {
                                let z = compute_drop_zone(
                                    f32::from(ev.event.position.x),
                                    f32::from(ev.event.position.y),
                                    b,
                                );
                                this.update_pane_drop_target(src, Some((pane_id, z)), cx);
                            }
                        },
                    ))
                    .on_drop::<DraggedPane>(cx.listener(
                        move |this, dragged: &DraggedPane, window, cx| {
                            if dragged.pane_id != pane_id {
                                this.finish_pane_drop(dragged.pane_id, pane_id, window, cx);
                            }
                        },
                    ))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_writer.set(bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .when(show_hdr, |d| {
                        d.child(self.render_pane_header(
                            pane_id,
                            is_focused,
                            is_maximized,
                            top_row_traffic_lights,
                            top_row_traffic_lights && is_top_left_leaf,
                            cx,
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .opacity(if peeking_this_pane {
                                0.06
                            } else {
                                (0.35 + 0.65 * kind_t).clamp(0.0, 1.0)
                            })
                            .child(view_el),
                    )
                    // Subtle active split focus accent hairline across top edge of focused pane.
                    .when(is_focused && pane_count > 1 && !peeking_this_pane, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(1.5))
                                .bg(tokens.accent.opacity(0.75)),
                        )
                    })
                    // Contrast-preserving scrim veil on inactive split panes (never leaks desktop alpha).
                    .when(veil_alpha > 0.004 && pane_count > 1 && !peeking_this_pane, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(veil_color.opacity(veil_alpha)),
                        )
                    })
                    // Legible Hold-to-Peek pill stays full opacity while Settings body fades to 6%.
                    .when(peeking_this_pane, |d| {
                        d.child(
                            div()
                                .id("settings-peeking-pill")
                                .absolute()
                                .top(px(14.0))
                                .right(px(16.0))
                                .h(px(28.0))
                                .px(px(11.0))
                                .rounded_full()
                                .bg(tokens.pill_bg)
                                .border_1()
                                .border_color(tokens.accent.opacity(0.65))
                                .shadow(floating_shadows(tokens.is_dark))
                                .cursor(CursorStyle::PointingHand)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.set_settings_peeking(false, cx);
                                    }),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.set_settings_peeking(false, cx);
                                }))
                                .child(
                                    Icon::new(IconName::Eye)
                                        .size(px(12.0))
                                        .text_color(tokens.accent),
                                )
                                .child("Peeking · Release or Esc"),
                        )
                    })
                    .when_some(drop_zone, |d, z| {
                        d.child(Self::render_drop_zone_preview(z, tokens.accent))
                    })
                    .into_any_element()
            }
            SplitNode::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let split_id = *id;
                let axis = *axis;
                let ratio = (*ratio).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                let first_el = self.render_split_node(
                    first,
                    focused_pane,
                    pane_count,
                    is_maximized,
                    show_chrome,
                    has_radius,
                    has_margin,
                    top_row_traffic_lights,
                    is_top_left_leaf,
                    window,
                    cx,
                );
                let second_el = self.render_split_node(
                    second,
                    focused_pane,
                    pane_count,
                    is_maximized,
                    show_chrome,
                    has_radius,
                    has_margin,
                    top_row_traffic_lights && axis == SplitAxis::Horizontal,
                    false,
                    window,
                    cx,
                );
                let split_map = Rc::clone(&self.split_bounds);
                let is_resizing = self.resizing_split.is_some_and(|r| r.split_id == split_id);
                let border_strong = tokens.border_strong;
                let border_subtle = tokens.border_subtle;
                let seamless_div = !has_margin;
                let split_gap = tokens.pane_margin.max(px(2.0));
                let div_group = SharedString::from(format!("split-grp-{}", split_id.0));

                // Visual gap / 1px hairline slot in flex flow.
                let spacer = match axis {
                    SplitAxis::Horizontal => div()
                        .w(if seamless_div { px(1.0) } else { split_gap })
                        .h_full()
                        .flex_none(),
                    SplitAxis::Vertical => div()
                        .h(if seamless_div { px(1.0) } else { split_gap })
                        .w_full()
                        .flex_none(),
                };

                // Generous 8px invisible hit zone centered directly over the split line (top z-order).
                let grab_handle = match axis {
                    SplitAxis::Horizontal => div()
                        .id(SharedString::from(format!("split-div-{}", split_id.0)))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(ratio))
                        .ml(px(-4.0))
                        .w(px(8.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .group(div_group.clone())
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.begin_split_resize(split_id, SplitAxis::Horizontal, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h_full()
                                .when(seamless_div && !is_resizing, |d| d.bg(border_subtle))
                                .when(is_resizing, |d| d.bg(border_strong))
                                .group_hover(div_group, move |s| s.bg(border_strong)),
                        ),
                    SplitAxis::Vertical => div()
                        .id(SharedString::from(format!("split-div-{}", split_id.0)))
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(ratio))
                        .mt(px(-4.0))
                        .h(px(8.0))
                        .cursor(CursorStyle::ResizeUpDown)
                        .group(div_group.clone())
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.begin_split_resize(split_id, SplitAxis::Vertical, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .h(px(1.0))
                                .w_full()
                                .when(seamless_div && !is_resizing, |d| d.bg(border_subtle))
                                .when(is_resizing, |d| d.bg(border_strong))
                                .group_hover(div_group, move |s| s.bg(border_strong)),
                        ),
                };

                div()
                    .relative()
                    .size_full()
                    .flex()
                    .map(|el| match axis {
                        SplitAxis::Horizontal => el.flex_row(),
                        SplitAxis::Vertical => el.flex_col(),
                    })
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                split_map.borrow_mut().insert(split_id, bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(div().min_w_0().min_h_0().style_flex_grow(ratio).child(first_el))
                    .child(spacer)
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .style_flex_grow(1.0 - ratio)
                            .child(second_el),
                    )
                    .child(grab_handle)
                    .into_any_element()
            }
        }
    }

    fn render_terminal_stage(
        &mut self,
        show_chrome: bool,
        top_row_traffic_lights: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(tab) = self.workspace.active_tab().cloned() else {
            return div().flex_1().into_any_element();
        };
        let tab_t = sample_enter(
            SharedString::from(format!("tab-stage-{}", tab.id.0)),
            125,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let stage = self.render_tab_stage(
            &tab,
            true,
            show_chrome,
            top_row_traffic_lights,
            window,
            cx,
        );
        div()
            .size_full()
            .opacity((0.60 + 0.40 * tab_t).clamp(0.0, 1.0))
            .child(stage)
            .into_any_element()
    }

    fn render_tab_stage(
        &mut self,
        tab: &TerminalTab,
        is_active_tab: bool,
        show_chrome: bool,
        top_row_traffic_lights: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &cx.global::<AppThemeState>().settings;
        let has_radius = settings.pane_radius > 0.5;
        let has_margin = settings.pane_margin > 0.5;
        let pane_count = tab.root.pane_count();
        let focused = is_active_tab.then_some(tab.focused_pane);

        if let Some(max_id) = tab.maximized_pane {
            let single = SplitNode::Leaf { pane_id: max_id };
            return self.render_split_node(
                &single,
                focused,
                pane_count,
                true,
                show_chrome,
                has_radius,
                has_margin,
                top_row_traffic_lights,
                true,
                window,
                cx,
            );
        }

        self.render_split_node(
            &tab.root,
            focused,
            pane_count,
            false,
            show_chrome,
            has_radius,
            has_margin,
            top_row_traffic_lights,
            true,
            window,
            cx,
        )
    }

    fn active_tab_has_pane_headers(&self) -> bool {
        let Some(tab) = self.workspace.active_tab() else {
            return false;
        };
        if let Some(max_id) = tab.maximized_pane {
            return !matches!(
                tab.panes.get(&max_id).map(|p| &p.kind),
                Some(PaneKind::Settings | PaneKind::UsageInsights | PaneKind::Automations)
            );
        }
        if tab.root.pane_count() > 1 {
            return true;
        }
        tab.panes
            .get(&tab.focused_pane)
            .is_some_and(|p| matches!(p.kind, PaneKind::FilePreview { .. }))
    }

    // ── Always-docked VS Code-style File Explorer sidebar ────────────────

    fn render_files_sidebar(
        &mut self,
        top_clearance_px: f32,
        rounded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();

        let dragging_explorer = self
            .resizing_side_panel
            .is_some_and(|r| r.target == SidePanelResizeTarget::Explorer);
        let full_files_w = self.live_files_width.unwrap_or(settings.files_panel_width);
        let seamless = !rounded;
        let gap = if seamless { 0.0 } else { 6.0 };
        let target_files_w = if self.files_open {
            full_files_w + gap
        } else {
            0.0
        };

        let anim_files_w = spring_f32(
            "files-drawer-w",
            target_files_w,
            panel_spring(dragging_explorer),
            window,
            cx,
        );

        set_defer_pty_resize((anim_files_w - target_files_w).abs() > 0.7);
        if anim_files_w <= 1.0 {
            return None;
        }

        let panel = render_file_explorer_panel(
            &self.files,
            full_files_w,
            tokens.pane_radius,
            seamless,
            top_clearance_px,
            dragging_explorer,
            |this, dir, cx| {
                let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
                this.files.toggle_dir(&dir, show_hidden);
                cx.notify();
            },
            |this, path, window, cx| {
                this.open_file_in_viewer(path, window, cx);
            },
            |this, cx| this.refresh_files_panel(cx),
            |this, cx| this.toggle_files_panel(cx),
            |this, start_x, cx| {
                this.begin_side_panel_resize(SidePanelResizeTarget::Explorer, start_x, cx);
            },
            cx,
        );

        Some(
            div()
                .w(px(anim_files_w.max(0.0)))
                .h_full()
                .flex_none()
                .overflow_hidden()
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_companion_sidebar(
        &mut self,
        top_clearance_px: f32,
        rounded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();

        let dragging_companion = self
            .resizing_side_panel
            .is_some_and(|r| r.target == SidePanelResizeTarget::Companion);
        let full_w = self
            .live_companion_width
            .unwrap_or(settings.companion_panel_width)
            .clamp(240.0, 560.0);
        let seamless = !rounded;
        let gap = if seamless { 0.0 } else { 6.0 };
        let target_w = if self.companion_open {
            full_w + gap
        } else {
            0.0
        };

        let anim_w = spring_f32(
            "companion-drawer-w",
            target_w,
            panel_spring(dragging_companion),
            window,
            cx,
        );

        if (anim_w - target_w).abs() > 0.7 {
            set_defer_pty_resize(true);
        }
        if anim_w <= 1.0 {
            return None;
        }

        let git_dirty = self.git_panel.read(cx).dirty_count();
        let active_store = self
            .active_agent_pane_id()
            .and_then(|aid| self.agent_panes.get(&aid))
            .map(|ap| ap.read(cx).checkpoints_snapshot());
        let agent_changes_count = active_store
            .as_ref()
            .map(|s| s.total_unreviewed_stats().0)
            .unwrap_or(0);

        let shell_entity = cx.entity().clone();
        let shell_for_tab = shell_entity.clone();
        let shell_for_close = shell_entity.clone();
        let tab_bar = render_companion_tab_bar(
            self.companion_tab,
            git_dirty,
            agent_changes_count,
            &tokens,
            move |tab, _w, cx| {
                shell_for_tab.update(cx, |this, cx| this.set_companion_tab(tab, cx));
            },
            move |_w, cx| {
                shell_for_close.update(cx, |this, cx| this.close_companion_panel(cx));
            },
        );

        let body: AnyElement = match self.companion_tab {
            CompanionPanelTab::Git => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(self.git_panel.clone())
                .into_any_element(),
            CompanionPanelTab::Changes => {
                let shell_for_changes = shell_entity.clone();
                render_agent_changes_body(
                    active_store,
                    &tokens,
                    move |action, window, cx| {
                        shell_for_changes.update(cx, |this, cx| {
                            this.handle_companion_changes_action(action, window, cx);
                        });
                    },
                )
            }
        };

        let border_strong = tokens.border_strong;
        let card = div()
            .w(px(full_w))
            .h_full()
            .flex_none()
            .when(!seamless, |d| d.rounded(tokens.pane_radius))
            .bg(tokens.rail_bg)
            .when(seamless, |d| {
                d.border_l_1().border_color(tokens.border_subtle)
            })
            .when(!seamless, |d| {
                d.border_1().border_color(tokens.border_subtle)
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(top_clearance_px > 0.5, |d| {
                d.child(div().h(px(top_clearance_px)).w_full().flex_none())
            })
            .child(tab_bar)
            .child(body);

        let handle = if seamless {
            div()
                .id("companion-resize-handle")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(6.0))
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .justify_start()
                .group("companion-resize")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                        this.begin_side_panel_resize(
                            SidePanelResizeTarget::Companion,
                            f32::from(ev.position.x),
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .w(px(1.0))
                        .h_full()
                        .when(dragging_companion, |d| d.bg(border_strong))
                        .group_hover("companion-resize", move |s| s.bg(border_strong)),
                )
        } else {
            div()
                .id("companion-resize-handle")
                .w(px(6.0))
                .h_full()
                .flex_none()
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .items_center()
                .justify_center()
                .group("companion-resize")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                        this.begin_side_panel_resize(
                            SidePanelResizeTarget::Companion,
                            f32::from(ev.position.x),
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .w(px(1.0))
                        .h_full()
                        .when(dragging_companion, |d| d.bg(border_strong))
                        .group_hover("companion-resize", move |s| s.bg(border_strong)),
                )
        };

        let panel = if seamless {
            div()
                .relative()
                .h_full()
                .flex_none()
                .flex()
                .flex_row()
                .child(card)
                .child(handle)
        } else {
            div()
                .relative()
                .h_full()
                .flex_none()
                .flex()
                .flex_row()
                .child(handle)
                .child(card)
        };

        Some(
            div()
                .w(px(anim_w.max(0.0)))
                .h_full()
                .flex_none()
                .overflow_hidden()
                .flex()
                .justify_end()
                .child(panel)
                .into_any_element(),
        )
    }

    // ── Shared Chrome Helpers ────────────────────────────────────────────

    fn icon_pill_btn(
        &self,
        id: &'static str,
        icon: IconName,
        tip: &'static str,
        active: bool,
        tokens: &crate::theme::ThemeTokens,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        div()
            .id(id)
            .w(px(24.0))
            .h(px(24.0))
            .rounded(px(6.0))
            .when(active, |d| d.bg(active_bg))
            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
            .on_click(on_click)
            .child(Icon::new(icon).size(px(13.0)).text_color(if active {
                tokens.text
            } else {
                tokens.text_muted
            }))
            .into_any_element()
    }

    fn notif_trigger_btn(
        &self,
        id: &'static str,
        size_px: f32,
        radius_px: f32,
        tokens: &crate::theme::ThemeTokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let active = self.overlay == ActiveOverlay::Notifications;
        let dnd = cx.global::<AppThemeState>().settings.notifications.do_not_disturb;
        let unread = self.notifications.unread_count();
        let kt = cx.theme().clone();
        let dot_color = self
            .notifications
            .highest_unread_kind()
            .map(|k| kind_color(k, &kt, tokens))
            .unwrap_or(tokens.accent);
        let icon = if dnd {
            IconName::BellOff
        } else if unread > 0 {
            IconName::BellDot
        } else {
            IconName::Bell
        };
        let tip: SharedString = if dnd {
            "Notifications muted · Do Not Disturb (⇧⌘N)".into()
        } else if unread > 0 {
            format!("Notifications · {unread} unread (⇧⌘N)").into()
        } else {
            "Notifications (⇧⌘N)".into()
        };

        div()
            .id(id)
            .relative()
            .w(px(size_px))
            .h(px(size_px))
            .rounded(px(radius_px))
            .when(active, |d| d.bg(active_bg))
            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_notifications(window, cx);
                cx.stop_propagation();
            }))
            .child(
                Icon::new(icon)
                    .size(px(if size_px >= 30.0 { 14.0 } else { 13.0 }))
                    .text_color(if active {
                        tokens.text
                    } else if unread > 0 && !dnd {
                        dot_color
                    } else {
                        tokens.text_muted
                    }),
            )
            .when(unread > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(if size_px >= 30.0 { 5.0 } else { 3.0 }))
                        .right(px(if size_px >= 30.0 { 5.0 } else { 3.0 }))
                        .w(px(6.5))
                        .h(px(6.5))
                        .rounded_full()
                        .bg(dot_color),
                )
            })
            .into_any_element()
    }

    // ── Layout 1: Rail (airy frosted glass + soft card depth & seam shadow) ─

    fn tab_agent_kind(tab: &TerminalTab) -> Option<AgentKind> {
        if let Some(p) = tab.panes.get(&tab.focused_pane) {
            match &p.kind {
                PaneKind::Agent { agent, .. } => return Some(*agent),
                PaneKind::Terminal => {
                    if let Some(kind) = p
                        .title
                        .as_deref()
                        .and_then(|t| detect_agent_name(t, None))
                        .and_then(AgentKind::from_detected_name)
                    {
                        return Some(kind);
                    }
                }
                _ => {}
            }
        }
        for p in tab.panes.values() {
            if let PaneKind::Agent { agent, .. } = &p.kind {
                return Some(*agent);
            }
        }
        detect_agent_name(&tab.display_title(), None).and_then(AgentKind::from_detected_name)
    }

    fn tab_icon_element(
        tab: &TerminalTab,
        size_px: f32,
        fallback_color: gpui_kit::Hsla,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        if let Some(agent) = Self::tab_agent_kind(tab) {
            return render_provider_svg(
                agent.brand_icon_key(),
                size_px,
                rgb_hex(agent.accent_hex()),
            )
            .into_any_element();
        }
        let (ico, col) = tab
            .panes
            .get(&tab.focused_pane)
            .map(|p| match &p.kind {
                PaneKind::FilePreview { path } => {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    language_icon_and_color(name, tokens)
                }
                PaneKind::Terminal => (IconName::Terminal, fallback_color),
                PaneKind::Settings => (IconName::Settings, tokens.accent),
                PaneKind::UsageInsights => (IconName::ChartSpline, tokens.accent),
                PaneKind::Automations => (IconName::Workflow, tokens.accent),
                PaneKind::Agent { .. } => (IconName::Sparkles, tokens.accent),
                PaneKind::Browser { .. } => (IconName::Globe, tokens.accent),
                PaneKind::SecretsVault => (IconName::ShieldCheck, tokens.accent),
                PaneKind::Memory => (IconName::Brain, tokens.accent),
                PaneKind::DiffReview { .. } => (IconName::FileDiff, tokens.accent),
            })
            .unwrap_or((IconName::Terminal, fallback_color));
        Icon::new(ico)
            .size(px(size_px))
            .flex_none()
            .text_color(col)
            .into_any_element()
    }

    fn render_rail_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let is_dark = tokens.is_dark;
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let selected_bg = if is_dark {
            gpui_kit::Hsla::white().opacity(0.09)
        } else {
            gpui_kit::Hsla::black().opacity(0.07)
        };

        let settings = cx.global::<AppThemeState>().settings.clone();
        let is_right = settings.rail_side == RailSide::Right;
        let expanded_rail_w = self
            .live_rail_width
            .unwrap_or(settings.rail_width)
            .clamp(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH);
        let dragging_rail = self.resizing_rail.is_some();
        let target_rail_w = if settings.rail_collapsed {
            0.0
        } else if !is_right && self.files_open {
            52.0
        } else {
            expanded_rail_w
        };
        let rail_w = spring_f32(
            "rail-sidebar-w",
            target_rail_w,
            panel_spring(dragging_rail),
            window,
            cx,
        );
        let rail_hidden = settings.rail_collapsed && rail_w <= 1.0;
        let compact_rail = !settings.rail_collapsed && !is_right && rail_w < 130.0;

        let kt = cx.theme().clone();
        let accent = tokens.accent;
        let done_col = tokens.success;
        let sidebar_phase = self.sidebar_anim_phase;
        let reduce_motion = cx.reduce_motion();



        let build_rail_tab_row = |tab_idx: usize, tab: &TerminalTab, cx: &mut Context<Self>| -> AnyElement {
            let tid = tab.id;
            let selected = tid == active_tab_id;
            let pane_ids = tab.root.pane_ids();
            let (tab_unread, tab_unread_kind) = self.notifications.unread_for_tab(tid, &pane_ids);
            let (tab_activity, tab_working_count) = self.tab_activity(&pane_ids, cx);
            let tab_is_working = tab_activity == AgentPaneActivity::Working;
            let tab_needs_input = tab_activity == AgentPaneActivity::NeedsInput;
            let tab_is_done = tab_activity == AgentPaneActivity::Done;
            let multi = pane_ids.len() > 1;
            let expanded = multi && !self.collapsed_pane_groups.contains(&tid);
            let title = tab.display_title();
            let drag_label: SharedString = title.clone().into();
            let subtitle = tab.subtitle();
            let shortcut_hint = (tab_idx < 9).then(|| format!("⌘{}", tab_idx + 1));
            let tab_grp = SharedString::from(format!("rail-tab-{}", tid.0));

            let status_part = if tab_needs_input {
                Some("Needs input".to_string())
            } else if tab_is_done {
                Some("Done".to_string())
            } else if tab_is_working {
                if tab_working_count > 1 {
                    Some(format!("Working ({tab_working_count})"))
                } else {
                    Some("Working".to_string())
                }
            } else {
                None
            };
            let mut tip_parts = vec![title.clone()];
            if let Some(st) = status_part {
                tip_parts.push(st);
            }
            if !subtitle.is_empty() && subtitle != title {
                tip_parts.push(subtitle);
            }
            let row_tooltip: SharedString = tip_parts.join(" · ").into();

            let mut items = vec![
                div()
                    .id(tab_grp.clone())
                    .group(tab_grp.clone())
                    .w_full()
                    .h(tokens.row_height)
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .when(selected, |d| {
                        d.bg(selected_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .tooltip(move |w, cx| Tooltip::new(row_tooltip.clone()).build(w, cx))
                    .on_drag(DraggedTab { tab_id: tid }, move |_, _, _, cx| {
                        cx.new(|_| DraggedTabGhost {
                            label: drag_label.clone(),
                        })
                    })
                    .drag_over::<DraggedTab>(move |s, _, _, _| {
                        s.bg(accent.opacity(0.16))
                            .border_1()
                            .border_color(accent.opacity(0.55))
                    })
                    .on_drop::<DraggedTab>(cx.listener(
                        move |this, dragged: &DraggedTab, _, cx| {
                            if dragged.tab_id != tid {
                                let target_group = this
                                    .workspace
                                    .tabs
                                    .iter()
                                    .find(|t| t.id == tid)
                                    .and_then(|t| t.group.clone());
                                this.workspace.set_tab_group(dragged.tab_id, target_group);
                                this.workspace.reorder_tab(dragged.tab_id, tid);
                                this.schedule_session_save(cx);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_tab_context_menu(tid, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when_some(tab.color_tag, |d, tag| {
                                d.child(
                                    div()
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(tab_color_hsla(tag)),
                                )
                            })
                            .child(
                                div()
                                    .relative()
                                    .w(px(15.0))
                                    .h(px(15.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::tab_icon_element(
                                        tab,
                                        14.0,
                                        if selected {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        },
                                        &tokens,
                                    ))
                                    .when(tab_needs_input || tab_is_done, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top(px(-1.5))
                                                .right(px(-1.5))
                                                .w(px(5.5))
                                                .h(px(5.5))
                                                .rounded_full()
                                                .bg(if tab_needs_input {
                                                    kt.warning
                                                } else {
                                                    done_col
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(
                                        if selected
                                            || tab_is_working
                                            || tab_needs_input
                                            || tab_is_done
                                        {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        },
                                    )
                                    .text_color(if tab_is_working {
                                        tokens.text_muted
                                    } else if selected || tab_needs_input || tab_is_done {
                                        tokens.text
                                    } else {
                                        tokens.text_muted
                                    })
                                    .child(if tab_is_working {
                                        render_vanta_shimmer_text(
                                            title,
                                            sidebar_phase,
                                            tokens.text_muted,
                                            tokens.text,
                                            reduce_motion,
                                        )
                                    } else {
                                        title.into_any_element()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_none()
                            .when(tab_is_done && !tab_is_working && !tab_needs_input, |d| {
                                d.child(
                                    div()
                                        .px(px(5.0))
                                        .h(px(15.0))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(done_col.opacity(0.16))
                                        .border_1()
                                        .border_color(done_col.opacity(0.36))
                                        .flex()
                                        .items_center()
                                        .gap(px(2.5))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(done_col)
                                        .child(
                                            Icon::new(IconName::Check)
                                                .size(px(8.5))
                                                .flex_none()
                                                .text_color(done_col),
                                        )
                                        .child("Done"),
                                )
                            })
                            .when(tab_unread > 0, |d| {
                                let c = kind_color(
                                    tab_unread_kind.unwrap_or(NotificationKind::Info),
                                    &kt,
                                    &tokens,
                                );
                                d.child(
                                    div()
                                        .px(px(5.0))
                                        .h(px(15.0))
                                        .rounded_full()
                                        .bg(c.opacity(0.18))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c)
                                        .child(format!("{tab_unread}")),
                                )
                            })
                            .when(multi, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("rail-exp-{}", tid.0)))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded(px(4.0))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_pane_group_expanded(tid, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            Icon::new(if expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            })
                                            .size(px(10.5))
                                            .text_color(tokens.text_faint),
                                        ),
                                )
                            })
                            .child(if selected {
                                div()
                                    .w(px(20.0))
                                    .h(px(18.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("rail-cls-{}", tid.0)))
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded(px(4.0))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.close_tab_by_id(tid, window, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                Icon::new(IconName::X)
                                                    .size(px(10.5))
                                                    .text_color(tokens.text_faint),
                                            ),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .relative()
                                    .w(px(20.0))
                                    .h(px(18.0))
                                    .flex_none()
                                    .when_some(shortcut_hint, |d, sc| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .opacity(1.0)
                                                .group_hover(tab_grp.clone(), |s| s.opacity(0.0))
                                                .font_family(tokens.ui_sans.clone())
                                                .text_size(px(11.0))
                                                .text_color(tokens.text_faint.opacity(0.65))
                                                .child(sc),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("rail-cls-{}", tid.0)))
                                            .absolute()
                                            .top_0()
                                            .right_0()
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded(px(4.0))
                                            .cursor(CursorStyle::PointingHand)
                                            .opacity(0.0)
                                            .group_hover(tab_grp.clone(), |s| s.opacity(1.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.close_tab_by_id(tid, window, cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(
                                                Icon::new(IconName::X)
                                                    .size(px(10.5))
                                                    .text_color(tokens.text_faint),
                                            ),
                                    )
                                    .into_any_element()
                            }),
                    )
                    .into_any_element(),
            ];

            if expanded {
                for pid in pane_ids {
                    let p_focused = selected && tab.focused_pane == pid;
                    let p_title: SharedString = self.pane_title(pid).into();
                    let p_activity = self.pane_activity(pid, cx);
                    items.push(
                        div()
                            .id(SharedString::from(format!("rail-pane-{}", pid.0)))
                            .w_full()
                            .h(px((row_h - 4.0).max(20.0)))
                            .pl(px(28.0))
                            .pr(px(8.0))
                            .rounded(px(5.0))
                            .cursor(CursorStyle::PointingHand)
                            .when(p_focused, |d| d.bg(selected_bg))
                            .when(!p_focused, |d| d.hover(move |s| s.bg(hover_bg)))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_tab(tid, window, cx);
                                this.workspace.focus_pane(pid);
                                this.focus_active_pane(window, cx);
                                cx.notify();
                            }))
                            .when(p_activity == AgentPaneActivity::NeedsInput, |d| {
                                d.child(
                                    div()
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(kt.warning),
                                )
                            })
                            .when(p_activity == AgentPaneActivity::Done, |d| {
                                d.child(
                                    Icon::new(IconName::Check)
                                        .size(px(10.5))
                                        .flex_none()
                                        .text_color(done_col),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(if p_activity == AgentPaneActivity::Working {
                                        tokens.text_muted
                                    } else if p_focused || p_activity != AgentPaneActivity::Idle {
                                        tokens.text
                                    } else {
                                        tokens.text_faint
                                    })
                                    .child(if p_activity == AgentPaneActivity::Working {
                                        render_vanta_shimmer_text(
                                            p_title,
                                            sidebar_phase,
                                            tokens.text_muted,
                                            tokens.text,
                                            reduce_motion,
                                        )
                                    } else {
                                        p_title.into_any_element()
                                    }),
                            )
                            .when(p_activity == AgentPaneActivity::NeedsInput, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(kt.warning)
                                        .child("Input"),
                                )
                            })
                            .when(p_activity == AgentPaneActivity::Done, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(done_col)
                                        .child("Done"),
                                )
                            })
                            .into_any_element(),
                    );
                }
            }

            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(items)
                .into_any_element()
        };

        let mut tab_rows: Vec<AnyElement> = Vec::new();
        if !compact_rail {
        // 1. Ungrouped tabs appear cleanly at top
        for (tab_idx, tab) in self.workspace.tabs.iter().enumerate() {
            if tab.group.is_none() {
                tab_rows.push(build_rail_tab_row(tab_idx, tab, cx));
            }
        }
        // 2. Named collapsible Rail Tab Groups
        let group_names = self.workspace.existing_tab_groups();
        for (g_idx, group_name) in group_names.into_iter().enumerate() {
            let collapsed = self.collapsed_tab_groups.contains(&group_name);
            let group_tabs: Vec<(usize, &TerminalTab)> = self
                .workspace
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.group.as_deref() == Some(group_name.as_str()))
                .collect();
            let mut group_unread = 0usize;
            let mut group_kind: Option<NotificationKind> = None;
            let mut group_working_tabs = 0usize;
            let mut group_needs_input = false;
            let mut group_has_done = false;
            for (_, t) in &group_tabs {
                let pids = t.root.pane_ids();
                let (u, k) = self.notifications.unread_for_tab(t.id, &pids);
                group_unread += u;
                if group_kind.is_none() && k.is_some() {
                    group_kind = k;
                }
                let (act, working_cnt) = self.tab_activity(&pids, cx);
                if working_cnt > 0 {
                    group_working_tabs += 1;
                }
                if act == AgentPaneActivity::NeedsInput {
                    group_needs_input = true;
                }
                if act == AgentPaneActivity::Done {
                    group_has_done = true;
                }
            }
            let gn_toggle = group_name.clone();
            let gn_drop = group_name.clone();
            let gn_new = group_name.clone();
            let grp_key = SharedString::from(format!("rail-grp-{g_idx}"));
            let show_expanded = !collapsed;
            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .id(SharedString::from(format!("rail-grp-hdr-{g_idx}")))
                        .group(grp_key.clone())
                        .w_full()
                        .h(px(24.0))
                        .px(px(8.0))
                        .mt(px(8.0))
                        .rounded(px(5.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_tab_group_collapsed(gn_toggle.clone(), cx);
                        }))
                        .drag_over::<DraggedTab>(move |s, _, _, _| {
                            s.bg(accent.opacity(0.18))
                                .border_1()
                                .border_color(accent.opacity(0.55))
                        })
                        .on_drop::<DraggedTab>(cx.listener(
                            move |this, dragged: &DraggedTab, _, cx| {
                                this.set_tab_group_name(
                                    dragged.tab_id,
                                    Some(gn_drop.clone()),
                                    cx,
                                );
                                cx.stop_propagation();
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text_muted.opacity(0.85))
                                        .truncate()
                                        .child(if collapsed && group_working_tabs > 0 {
                                            render_vanta_shimmer_text(
                                                group_name.clone(),
                                                sidebar_phase,
                                                tokens.text_muted.opacity(0.85),
                                                tokens.text,
                                                reduce_motion,
                                            )
                                        } else {
                                            group_name.clone().into_any_element()
                                        }),
                                )
                                .when(collapsed && group_working_tabs > 1, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text_muted)
                                            .child(render_vanta_shimmer_text(
                                                format!("{group_working_tabs}"),
                                                sidebar_phase,
                                                tokens.text_muted,
                                                tokens.text,
                                                reduce_motion,
                                            )),
                                    )
                                })
                                .when(collapsed && group_needs_input, |d| {
                                    d.child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(kt.warning),
                                    )
                                })
                                .when(collapsed && group_has_done && !group_needs_input, |d| {
                                    d.child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(done_col),
                                    )
                                })
                                .when(
                                    collapsed
                                        && group_unread > 0
                                        && !group_needs_input
                                        && !group_has_done,
                                    |d| {
                                        let c = kind_color(
                                            group_kind.unwrap_or(NotificationKind::Info),
                                            &kt,
                                            &tokens,
                                        );
                                        d.child(
                                            div()
                                                .w(px(5.5))
                                                .h(px(5.5))
                                                .flex_none()
                                                .rounded_full()
                                                .bg(c),
                                        )
                                    },
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("rail-grp-add-{g_idx}")))
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .flex_none()
                                        .rounded(px(4.0))
                                        .opacity(0.0)
                                        .group_hover(grp_key.clone(), |s| s.opacity(1.0))
                                        .hover(move |s| s.bg(hover_bg))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(|w, cx| {
                                            Tooltip::new("New tab in group").build(w, cx)
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.new_tab_in_group(gn_new.clone(), window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            Icon::new(IconName::Plus)
                                                .size(px(11.0))
                                                .text_color(tokens.text_faint),
                                        ),
                                )
                                .child(
                                    Icon::new(if show_expanded {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    })
                                    .size(px(10.5))
                                    .flex_none()
                                    .text_color(tokens.text_faint),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .min_w(px(12.0))
                                        .text_right()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_faint)
                                        .child(format!("{}", group_tabs.len())),
                                ),
                        ),
                );

            if show_expanded {
                let mut child_rows = Vec::with_capacity(group_tabs.len());
                for (tab_idx, tab) in group_tabs {
                    child_rows.push(build_rail_tab_row(tab_idx, tab, cx));
                }
                section = section.child(
                    div()
                        .pl(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(child_rows),
                );
            }
            tab_rows.push(section.into_any_element());
        }
        }

        let compact_icon_btn = |id: &'static str,
                                icon: IconName,
                                tip: &'static str,
                                active: bool,
                                on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .cursor(CursorStyle::PointingHand)
                .when(active, |d| {
                    d.bg(selected_bg)
                        .border_1()
                        .border_color(tokens.border_subtle)
                })
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
                .child(Icon::new(icon).size(px(14.5)).text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
        };

        let compact_tab_icons: Vec<AnyElement> = if compact_rail {
            self.workspace
                .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let (tab_activity, _) = self.tab_activity(&pane_ids, cx);
                let tab_is_working = tab_activity == AgentPaneActivity::Working;
                let tab_needs_input = tab_activity == AgentPaneActivity::NeedsInput;
                let tab_is_done = tab_activity == AgentPaneActivity::Done;
                let tip: SharedString = match tab_activity {
                    AgentPaneActivity::Working => format!("{} · Working", tab.display_title()).into(),
                    AgentPaneActivity::NeedsInput => {
                        format!("{} · Needs input", tab.display_title()).into()
                    }
                    AgentPaneActivity::Done => format!("{} · Done", tab.display_title()).into(),
                    AgentPaneActivity::Idle => tab.display_title().into(),
                };
                div()
                    .id(SharedString::from(format!("rail-ico-tab-{}", tid.0)))
                    .relative()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .when(selected, |d| {
                        d.bg(selected_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(Self::tab_icon_element(
                        tab,
                        14.5,
                        if tab_is_working {
                            working_phase_text_color(
                                sidebar_phase * std::f32::consts::TAU,
                                &tokens,
                                reduce_motion,
                            )
                        } else if selected {
                            tokens.text
                        } else {
                            tokens.text_muted
                        },
                        &tokens,
                    ))
                    .when(tab_needs_input, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(kt.warning),
                        )
                    })
                    .when(tab_is_done && !tab_needs_input, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(done_col),
                        )
                    })
                    .when(tab_unread > 0 && !tab_needs_input && !tab_is_done, |d| {
                        let c = kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt,
                            &tokens,
                        );
                        d.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .into_any_element()
            })
            .collect()
        } else {
            Vec::new()
        };

        let rail_header_btn = |id: &'static str,
                               icon: IconName,
                               tip: &'static str,
                               active: bool,
                               on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(5.0))
                .cursor(CursorStyle::PointingHand)
                .when(active, |d| d.bg(active_bg))
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
                .child(Icon::new(icon).size(px(13.0)).text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
        };

        let cwd = self.workspace.focused_cwd();
        let workspace_label: SharedString = cwd
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                let full = cwd.to_string_lossy();
                if full == "/" {
                    "/".to_string()
                } else {
                    "Files".to_string()
                }
            })
            .into();

        let rail_header = if compact_rail {
            self.window_drag_zone("rail-title-drag")
                .h(px(46.0))
                .flex_none()
                .into_any_element()
        } else {
            div()
                .w(px(expanded_rail_w))
                .flex_none()
                .flex()
                .flex_col()
                .child(
                    self.window_drag_zone("rail-title-drag")
                        .h(px(if is_right { 6.0 } else { 30.0 }))
                        .w_full(),
                )
                .child(
                    div()
                        .h(px(30.0))
                        .w_full()
                        .px(px(10.0))
                        .mb(px(4.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("rail-top-files-btn")
                                .flex_1()
                                .min_w_0()
                                .h(px(24.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .cursor(CursorStyle::PointingHand)
                                .when(self.files_open, |d| d.bg(active_bg))
                                .when(!self.files_open, |d| d.hover(move |s| s.bg(hover_bg)))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .tooltip(|w, cx| Tooltip::new("Files (⌃⌘E)").build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_files_panel(cx);
                                }))
                                .child(
                                    Icon::new(IconName::PanelLeft)
                                        .size(px(13.0))
                                        .flex_none()
                                        .text_color(if self.files_open {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if self.files_open {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .child(workspace_label),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(rail_header_btn(
                                    "rail-top-new-tab-btn",
                                    IconName::Plus,
                                    "New tab (⌘T)",
                                    false,
                                    Box::new(|this, w, cx| this.new_tab(w, cx)),
                                ))
                                .child(self.notif_trigger_btn(
                                    "rail-top-notif-btn",
                                    24.0,
                                    6.0,
                                    &tokens,
                                    cx,
                                ))
                                .child(rail_header_btn(
                                    "rail-top-settings-btn",
                                    IconName::Settings,
                                    "Settings (⌘,)",
                                    self.is_settings_open(),
                                    Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                                )),
                        ),
                )
                .into_any_element()
        };

        let rail_border = if is_dark {
            gpui_kit::Hsla::white().opacity(0.08)
        } else {
            gpui_kit::Hsla::black().opacity(0.09)
        };
        let border_strong = tokens.border_strong;
        let rail_resize_handle = (!compact_rail && !settings.rail_collapsed).then(|| {
            div()
                .id("rail-resize-handle")
                .group("rail-resize")
                .absolute()
                .top_0()
                .bottom_0()
                .when(!is_right, |d| d.right_0())
                .when(is_right, |d| d.left_0())
                .w(px(4.0))
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .when(!is_right, |d| d.justify_end())
                .when(is_right, |d| d.justify_start())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                        this.begin_rail_resize(f32::from(ev.position.x), is_right, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .w(px(1.5))
                        .h_full()
                        .when(dragging_rail, |d| d.bg(accent.opacity(0.85)))
                        .group_hover("rail-resize", move |s| s.bg(border_strong)),
                )
        });
        let rail = (!rail_hidden).then(|| {
            div()
                .relative()
                .w(px(rail_w.max(0.0)))
                .h_full()
                .flex_none()
                .overflow_hidden()
                .bg(tokens.rail_bg)
                .when(!is_right, |d| d.border_r_1())
                .when(is_right, |d| d.border_l_1())
                .border_color(rail_border)
                .flex()
                .flex_col()
                .child(rail_header)
                .child(if compact_rail {
                    div()
                        .id("rail-icons-col")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .w_full()
                        .pb(px(12.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(5.0))
                        .children(compact_tab_icons)
                        .child(
                            div()
                                .w(px(20.0))
                                .h(px(1.0))
                                .my(px(4.0))
                                .bg(tokens.border_subtle),
                        )
                        .child(compact_icon_btn(
                            "rail-ico-new-tab-btn",
                            IconName::Plus,
                            "New tab (⌘T)",
                            false,
                            Box::new(|this, w, cx| this.new_tab(w, cx)),
                        ))
                        .child(compact_icon_btn(
                            "rail-ico-files-btn",
                            IconName::PanelLeft,
                            "Hide Files (⌃⌘E)",
                            true,
                            Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                        ))
                        .child(self.notif_trigger_btn(
                            "rail-ico-notif-btn",
                            32.0,
                            8.0,
                            &tokens,
                            cx,
                        ))
                        .child(compact_icon_btn(
                            "rail-ico-settings-btn",
                            IconName::Settings,
                            "Settings (⌘,)",
                            self.is_settings_open(),
                            Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                        ))
                        .into_any_element()
                } else {
                    let has_groups = self.workspace.tabs.iter().any(|t| t.group.is_some());
                    let has_ungrouped = self.workspace.tabs.iter().any(|t| t.group.is_none());
                    div()
                        .id("rail-tabs-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .w(px(expanded_rail_w))
                        .px(px(8.0))
                        .pb(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .on_drop::<DraggedTab>(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                            this.set_tab_group_name(dragged.tab_id, None, cx);
                        }))
                        .when(has_groups && !has_ungrouped, |d| {
                            d.child(
                                div()
                                    .id("rail-top-ungroup-zone")
                                    .w_full()
                                    .h(px(12.0))
                                    .rounded(px(6.0))
                                    .drag_over::<DraggedTab>(move |s, _, _, _| {
                                        s.h(px(28.0))
                                            .bg(accent.opacity(0.12))
                                            .border_1()
                                            .border_color(accent.opacity(0.45))
                                    })
                                    .on_drop::<DraggedTab>(cx.listener(
                                        |this, dragged: &DraggedTab, _, cx| {
                                            this.set_tab_group_name(dragged.tab_id, None, cx);
                                            cx.stop_propagation();
                                        },
                                    )),
                            )
                        })
                        .children(tab_rows)
                        .when(has_groups, |d| {
                            d.child(
                                div()
                                    .id("rail-bottom-ungroup-zone")
                                    .flex_1()
                                    .min_h(px(48.0))
                                    .w_full()
                                    .mt(px(6.0))
                                    .rounded(px(8.0))
                                    .drag_over::<DraggedTab>(move |s, _, _, _| {
                                        s.bg(accent.opacity(0.10))
                                            .border_1()
                                            .border_color(accent.opacity(0.40))
                                    })
                                    .on_drop::<DraggedTab>(cx.listener(
                                        |this, dragged: &DraggedTab, _, cx| {
                                            this.set_tab_group_name(dragged.tab_id, None, cx);
                                            cx.stop_propagation();
                                        },
                                    )),
                            )
                        })
                        .into_any_element()
                })
                .when_some(rail_resize_handle, |d, h| d.child(h))
        });

        let has_margin = settings.pane_margin > 0.5;
        let is_carded = has_margin || settings.pane_radius > 0.5;
        let has_headers = self.active_tab_has_pane_headers();
        let left_stage_needs_traffic_lights = (is_right || rail_hidden) && !self.files_open;
        let right_header_traffic_lights = left_stage_needs_traffic_lights && has_headers;
        let needs_top_drag = left_stage_needs_traffic_lights && !has_headers;
        let files_sidebar = self.render_files_sidebar(38.0, is_carded, window, cx);
        let companion_sidebar = self.render_companion_sidebar(38.0, is_carded, window, cx);
        let stage = self.render_terminal_stage(true, right_header_traffic_lights, window, cx);

        let reveal_handle = rail_hidden.then(|| {
            div()
                .id("rail-reveal-handle")
                .absolute()
                .when(!is_right, |d| d.top(px(36.0)).left(px(8.0)))
                .when(is_right, |d| d.top(px(10.0)).right(px(8.0)))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(6.0))
                .bg(tokens.pill_bg)
                .border_1()
                .border_color(tokens.pill_border)
                .shadow(floating_shadows(is_dark))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(active_bg))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(|w, cx| Tooltip::new("Show Rail (⌘B)").build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_rail_collapsed(cx);
                }))
                .child(
                    Icon::new(if is_right {
                        IconName::PanelRight
                    } else {
                        IconName::PanelLeft
                    })
                    .size(px(12.5))
                    .text_color(tokens.text_muted),
                )
        });

        let stage_container = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(has_margin, |d| d.p(tokens.pane_margin))
            .flex()
            .flex_row()
            .when_some(files_sidebar, |d, el| d.child(el))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(stage)
                    .when(needs_top_drag, |d| {
                        d.child(
                            self.window_drag_zone("rail-stage-top-drag")
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(32.0)),
                        )
                    }),
            )
            .when_some(companion_sidebar, |d, el| d.child(el))
            .when_some(reveal_handle, |d, el| d.child(el))
            // Soft edge seam shadow onto the stage (never bleeds behind translucent Rail).
            .when(!is_carded && !rail_hidden && !is_right, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(px(14.0))
                        .flex()
                        .flex_row()
                        .child(div().w(px(1.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.18)))
                        .child(div().w(px(2.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.11)))
                        .child(div().w(px(3.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.06)))
                        .child(div().w(px(4.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.03)))
                        .child(div().w(px(4.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.01))),
                )
            })
            .when(!is_carded && !rail_hidden && is_right, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(14.0))
                        .flex()
                        .flex_row()
                        .child(div().w(px(4.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.01)))
                        .child(div().w(px(4.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.03)))
                        .child(div().w(px(3.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.06)))
                        .child(div().w(px(2.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.11)))
                        .child(div().w(px(1.0)).h_full().bg(gpui_kit::Hsla::black().opacity(0.18))),
                )
            });

        if is_right {
            div()
                .size_full()
                .flex()
                .flex_row()
                .child(stage_container)
                .when_some(rail, |d, r| d.child(r))
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .flex_row()
                .when_some(rail, |d, r| d.child(r))
                .child(stage_container)
                .into_any_element()
        }
    }

    // ── Layout 2: Float (floating top macOS glass island pill) ───────────

    fn render_float_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_float_pill_layout(window, cx)
    }

    // ── Layout 3: Studio (unified top tab bar + inset rounded cards) ─────

    fn render_studio_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let done_col = tokens.success;
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;

        let kt = cx.theme().clone();
        let sidebar_phase = self.sidebar_anim_phase;
        let reduce_motion = cx.reduce_motion();
        let tabs: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let (tab_activity, _) = self.tab_activity(&pane_ids, cx);
                div()
                    .id(SharedString::from(format!("studio-tab-{}", tid.0)))
                    .flex_none()
                    .h(px((row_h - 2.0).max(22.0)))
                    .px(px(11.0))
                    .rounded(px(6.0))
                    .when(selected, |d| {
                        d.bg(active_bg).border_1().border_color(tokens.border_subtle)
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_tab_context_menu(tid, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .when_some(tab.color_tag, |d, tag| {
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(tab_color_hsla(tag)),
                        )
                    })
                    .when(tab_activity == AgentPaneActivity::NeedsInput, |d| {
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(kt.warning),
                        )
                    })
                    .when(tab_activity == AgentPaneActivity::Done, |d| {
                        d.child(
                            div()
                                .w(px(13.0))
                                .h(px(13.0))
                                .flex_none()
                                .rounded_full()
                                .bg(done_col.opacity(0.18))
                                .border_1()
                                .border_color(done_col.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(px(8.5))
                                        .flex_none()
                                        .text_color(done_col),
                                ),
                        )
                    })
                    .when_some(Self::tab_agent_kind(tab), |d2, agent| {
                        d2.child(render_provider_svg(
                            agent.brand_icon_key(),
                            12.0,
                            rgb_hex(agent.accent_hex()),
                        ))
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(
                                if selected
                                    || tab_activity == AgentPaneActivity::Working
                                    || tab_activity == AgentPaneActivity::Done
                                {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                },
                            )
                            .text_color(if tab_activity == AgentPaneActivity::Working {
                                tokens.text_muted
                            } else if selected || tab_activity == AgentPaneActivity::Done {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(if tab_activity == AgentPaneActivity::Working {
                                render_vanta_shimmer_text(
                                    tab.display_title(),
                                    sidebar_phase,
                                    tokens.text_muted,
                                    tokens.text,
                                    reduce_motion,
                                )
                            } else {
                                tab.display_title().into_any_element()
                            }),
                    )
                    .when(tab_unread > 0, |d| {
                        let c = kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt,
                            &tokens,
                        );
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("studio-cls-{}", tid.0)))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_tab_by_id(tid, window, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                Icon::new(IconName::X)
                                    .size(px(10.0))
                                    .text_color(tokens.text_faint),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let studio_scroll = self.horizontal_tab_scroll.clone();
        let top_bar = div()
            .h(px(row_h + 10.0))
            .pl(px(78.0))
            .pr(px(10.0))
            .flex_none()
            .bg(tokens.rail_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id("studio-tabs-scroll")
                    .flex_shrink(1.0)
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.horizontal_tab_scroll)
                    .on_scroll(cx.listener(move |_, ev, _, cx| {
                        Self::handle_horizontal_tab_wheel(&studio_scroll, ev, cx);
                    }))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .children(tabs),
            )
            .child(
                div().flex_none().child(self.icon_pill_btn(
                    "studio-new-tab-btn",
                    IconName::Plus,
                    "New tab (⌘T)",
                    false,
                    &tokens,
                    cx.listener(|this, _, window, cx| this.new_tab(window, cx)),
                )),
            )
            .child(
                self.window_drag_zone("studio-bar-drag")
                    .flex_1()
                    .min_w(px(24.0))
                    .h_full(),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(self.icon_pill_btn(
                        "studio-agent-btn",
                        IconName::Sparkles,
                        "Open OMP Agent (⇧⌘A · ACP/CLI)",
                        self.workspace
                            .focused_pane_id()
                            .is_some_and(|p| matches!(self.pane_kind(p), PaneKind::Agent { .. })),
                        &tokens,
                        cx.listener(|this, _, window, cx| this.open_omp_agent(window, cx)),
                    ))
                    .child(self.icon_pill_btn(
                        "studio-history-btn",
                        IconName::Clock,
                        "Agent session history (⇧⌘H)",
                        false,
                        &tokens,
                        cx.listener(|this, _, window, cx| this.open_agent_history(window, cx)),
                    ))
                    .child(self.icon_pill_btn(
                        "studio-git-btn",
                        IconName::GitBranch,
                        "Toggle Git & Changes (⌃⌘G)",
                        self.companion_open,
                        &tokens,
                        cx.listener(|this, _, _, cx| this.toggle_git_panel(cx)),
                    ))
                    .child(self.icon_pill_btn(
                        "studio-files-btn",
                        IconName::PanelLeft,
                        "Toggle Files & viewer (⌃⌘E)",
                        self.files_open,
                        &tokens,
                        cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(self.notif_trigger_btn("studio-notif-btn", 24.0, 6.0, &tokens, cx))
                    .child(self.icon_pill_btn(
                        "studio-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.is_settings_open(),
                        &tokens,
                        cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
                    )),
            );

        let has_margin = settings.pane_margin > 0.5;
        let is_carded = has_margin || settings.pane_radius > 0.5;
        let files_sidebar = self.render_files_sidebar(0.0, is_carded, window, cx);
        let companion_sidebar = self.render_companion_sidebar(0.0, is_carded, window, cx);
        let stage = self.render_terminal_stage(true, false, window, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(top_bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(has_margin, |d| d.p(tokens.pane_margin))
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(div().flex_1().min_w_0().h_full().child(stage))
                    .when_some(companion_sidebar, |d, el| d.child(el)),
            )
            .into_any_element()
    }

    // ── Layout 4: Dock (LOCKED bottom glass dock + hover `+` launcher) ───

    fn render_pill_inline_actions(
        &self,
        rounded_square: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let expand_t = spring_f32(
            "dock-plus-tray-open",
            if self.dock_plus_menu_open { 1.0 } else { 0.0 },
            tray_spring(),
            window,
            cx,
        );
        if !self.dock_plus_menu_open && expand_t <= 0.015 {
            return None;
        }

        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let hover_bg = tokens.hover_bg;
        let full_w = 126.0;
        let cur_w = (full_w * expand_t).clamp(0.0, full_w + 16.0);
        let btn_radius = if rounded_square { px(6.0) } else { px(999.0) };

        let ico_btn = |id: &'static str,
                       icon: IconName,
                       tip: &'static str,
                       on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .w(px(28.0))
                .h(px(28.0))
                .flex_none()
                .rounded(btn_radius)
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dismiss_dock_plus_menu(cx);
                    on_click(this, window, cx);
                    cx.stop_propagation();
                }))
                .child(Icon::new(icon).size(px(13.0)).text_color(tokens.text_muted))
        };

        Some(
            div()
                .id("dock-inline-actions")
                .w(px(cur_w))
                .h(px(28.0))
                .overflow_hidden()
                .flex_none()
                .opacity(expand_t.clamp(0.0, 1.0))
                .flex()
                .items_center()
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_dock_plus_tray_hover(*hovered, cx);
                }))
                .child(
                    div()
                        .w(px(full_w))
                        .flex_none()
                        .pl(px(2.0))
                        .pr(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(ico_btn(
                            "pill-ext-split-right",
                            IconName::Columns2,
                            "Split right (⌘D)",
                            Box::new(|this, w, cx| this.split_active(SplitAxis::Horizontal, w, cx)),
                        ))
                        .child(ico_btn(
                            "pill-ext-split-down",
                            IconName::Rows2,
                            "Split down (⌘⇧D)",
                            Box::new(|this, w, cx| this.split_active(SplitAxis::Vertical, w, cx)),
                        ))
                        .child(ico_btn(
                            "pill-ext-cycle-layout",
                            IconName::LayoutGrid,
                            "Cycle layout (⌃⌘L)",
                            Box::new(|this, _, cx| this.cycle_layout_mode(cx)),
                        )),
                )
                .into_any_element(),
        )
    }

    // ── Layout 4: Dock (Windows 11-style full-width bottom taskbar) ──────

    fn render_dock_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let done_col = tokens.success;
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let kt = cx.theme().clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let danger = kt.danger;

        let can_close_tab = self.workspace.tabs.len() > 1;
        let task_tabs: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let is_hovered = can_close_tab && self.hovered_dock_tab == Some(tid);
                let dock_fallback_color = tab.color_tag.map(tab_color_hsla).unwrap_or(if selected {
                    tokens.text
                } else {
                    tokens.text_muted
                });
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let (tab_activity, _) = self.tab_activity(&pane_ids, cx);
                let reduce_motion = cx.reduce_motion();
                let dock_tab_icon_el = Self::tab_icon_element(
                    tab,
                    13.5,
                    if tab_activity == AgentPaneActivity::NeedsInput {
                        kt.warning
                    } else if tab_activity == AgentPaneActivity::Done {
                        done_col
                    } else {
                        dock_fallback_color
                    },
                    &tokens,
                );
                let kt_dock = cx.theme().clone();
                let close_t = spring_f32(
                    SharedString::from(format!("dock-tab-cls-{}", tid.0)),
                    if is_hovered { 1.0 } else { 0.0 },
                    tray_spring(),
                    window,
                    cx,
                );
                let show_close = is_hovered || close_t > 0.02;

                div()
                    .id(SharedString::from(format!("win-task-tab-{}", tid.0)))
                    .flex_none()
                    .relative()
                    .h(px(row_h + 6.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .when(selected, |d| {
                        d.bg(active_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                    })
                    .when(!selected, |d| {
                        d.border_1()
                            .border_color(gpui_kit::transparent_black())
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        let next = if *hovered {
                            Some(tid)
                        } else if this.hovered_dock_tab == Some(tid) {
                            None
                        } else {
                            this.hovered_dock_tab
                        };
                        if next != this.hovered_dock_tab {
                            this.hovered_dock_tab = next;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_tab_context_menu(tid, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(dock_tab_icon_el)
                    .child(
                        div()
                            .max_w(px(160.0))
                            .truncate()
                            .text_size(px(12.0))
                            .font_weight(
                                if selected
                                    || tab_activity == AgentPaneActivity::Working
                                    || tab_activity == AgentPaneActivity::Done
                                {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                },
                            )
                            .text_color(if tab_activity == AgentPaneActivity::Working {
                                tokens.text_muted
                            } else if selected || tab_activity == AgentPaneActivity::Done {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(if tab_activity == AgentPaneActivity::Working {
                                render_vanta_shimmer_text(
                                    tab.display_title(),
                                    self.sidebar_anim_phase,
                                    tokens.text_muted,
                                    tokens.text,
                                    reduce_motion,
                                )
                            } else {
                                tab.display_title().into_any_element()
                            }),
                    )
                    .when(tab_activity == AgentPaneActivity::NeedsInput, |d| {
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(kt_dock.warning),
                        )
                    })
                    .when(tab_activity == AgentPaneActivity::Done, |d| {
                        d.child(
                            div()
                                .w(px(13.0))
                                .h(px(13.0))
                                .flex_none()
                                .rounded_full()
                                .bg(done_col.opacity(0.18))
                                .border_1()
                                .border_color(done_col.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(px(8.5))
                                        .flex_none()
                                        .text_color(done_col),
                                ),
                        )
                    })
                    .when(tab_unread > 0, |d| {
                        let c = kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt_dock,
                            &tokens,
                        );
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .when(show_close, |d| {
                        d.child(
                            div()
                                .w(px((18.0 * close_t).max(0.0)))
                                .h(px(16.0))
                                .overflow_hidden()
                                .flex_none()
                                .opacity(close_t.clamp(0.0, 1.0))
                                .flex()
                                .items_center()
                                .justify_end()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("win-task-cls-{}", tid.0)))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .flex_none()
                                        .rounded(px(4.0))
                                        .bg(danger.opacity(0.16))
                                        .hover(move |s| s.bg(danger.opacity(0.30)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(|w, cx| {
                                            Tooltip::new("Close workspace (⌘⇧W)").build(w, cx)
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.close_tab_by_id(tid, window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            Icon::new(IconName::X)
                                                .size(px(10.0))
                                                .text_color(danger),
                                        ),
                                ),
                        )
                    })
                    // Signature Windows 11 active / running underline pill indicator.
                    .child(
                        div()
                            .absolute()
                            .bottom(px(1.5))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(if selected { 16.0 } else { 6.0 }))
                                    .h(px(2.5))
                                    .rounded_full()
                                    .bg(if selected {
                                        tokens.accent
                                    } else {
                                        tokens.text_faint.opacity(0.45)
                                    }),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        let inline_actions = self.render_pill_inline_actions(true, window, cx);

        let plus_button = div()
            .flex()
            .items_center()
            .child(
                div()
                    .id("dock-plus-btn")
                    .w(px(32.0))
                    .h(px(32.0))
                    .flex_none()
                    .rounded(px(7.0))
                    .when(self.dock_plus_menu_open, |d| {
                        d.bg(active_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                    })
                    .when(!self.dock_plus_menu_open, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|w, cx| Tooltip::new("New tab (⌘T) · Hold hover for actions").build(w, cx))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_dock_plus_btn_hover(*hovered, cx);
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_tab(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(Icon::new(IconName::Plus).size(px(14.5)).text_color(
                        if self.dock_plus_menu_open {
                            tokens.text
                        } else {
                            tokens.text_muted
                        },
                    )),
            )
            .when_some(inline_actions, |d, strip| d.child(strip));

        let tray_icon_btn = |id: &'static str,
                             icon: IconName,
                             tip: &'static str,
                             active: bool,
                             on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .relative()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(7.0))
                .when(active, |d| d.bg(active_bg))
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
                .child(Icon::new(icon).size(px(14.0)).text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
                .when(active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(1.5))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(div().w(px(10.0)).h(px(2.0)).rounded_full().bg(tokens.accent)),
                    )
                })
        };

        let dock_scroll = self.horizontal_tab_scroll.clone();
        let taskbar = div()
            .id("win-taskbar")
            .w_full()
            .h(px(row_h + 18.0))
            .px(px(10.0))
            .flex_none()
            .bg(tokens.taskbar_bg)
            .border_t_1()
            .border_color(tokens.taskbar_border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            // Clean left spacer (shrinks down to 0 when many tabs need space).
            .child(div().flex_1().min_w_0())
            // Center strip: horizontally scrollable app tabs + pinned `+`
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .max_w(relative(0.72))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("dock-tabs-scroll")
                            .flex_shrink(1.0)
                            .min_w_0()
                            .h_full()
                            .overflow_x_scroll()
                            .track_scroll(&self.horizontal_tab_scroll)
                            .on_scroll(cx.listener(move |_, ev, _, cx| {
                                Self::handle_horizontal_tab_wheel(&dock_scroll, ev, cx);
                            }))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .children(task_tabs),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(1.0))
                            .h(px(18.0))
                            .mx(px(4.0))
                            .bg(tokens.border_subtle),
                    )
                    .child(div().flex_none().child(plus_button)),
            )
            // Right system tray: pinned Explorer, Search, and Settings buttons.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(2.0))
                    .child(tray_icon_btn(
                        "taskbar-agent-btn",
                        IconName::Sparkles,
                        "Open OMP Agent (⇧⌘A · ACP/CLI)",
                        self.workspace
                            .focused_pane_id()
                            .is_some_and(|p| matches!(self.pane_kind(p), PaneKind::Agent { .. })),
                        Box::new(|this, w, cx| this.open_omp_agent(w, cx)),
                    ))
                    .child(tray_icon_btn(
                        "taskbar-history-btn",
                        IconName::Clock,
                        "Agent session history (⇧⌘H)",
                        false,
                        Box::new(|this, w, cx| this.open_agent_history(w, cx)),
                    ))
                    .child(tray_icon_btn(
                        "taskbar-files-btn",
                        IconName::PanelLeft,
                        "Toggle File Explorer (⌃⌘E)",
                        self.files_open,
                        Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(self.notif_trigger_btn("taskbar-notif-btn", 32.0, 7.0, &tokens, cx))
                    .child(tray_icon_btn(
                        "taskbar-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.is_settings_open(),
                        Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                    )),
            );

        let has_headers = self.active_tab_has_pane_headers();
        let has_margin = settings.pane_margin > 0.5;
        let is_carded = has_margin || settings.pane_radius > 0.5;
        let files_w = self
            .live_files_width
            .unwrap_or(settings.files_panel_width);
        let dock_header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let files_sidebar = self.render_files_sidebar(38.0, is_carded, window, cx);
        let companion_sidebar = self.render_companion_sidebar(38.0, is_carded, window, cx);
        let stage = self.render_terminal_stage(is_carded, dock_header_traffic_lights, window, cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(has_margin, |d| d.p(tokens.pane_margin))
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(!is_carded, |d| d.bg(tokens.pane_bg))
                            .child(
                                div()
                                    .size_full()
                                    .pt(px(stage_top_pad))
                                    .child(stage),
                            ),
                    )
                    .when_some(companion_sidebar, |d, el| d.child(el))
                    // Keep macOS traffic-light corner draggable without blocking header buttons.
                    .child(
                        self.window_drag_zone("dock-top-drag")
                            .absolute()
                            .top_0()
                            .left_0()
                            .when(self.files_open, |d| d.w(px(files_w)))
                            .when(dock_header_traffic_lights, |d| d.w(px(78.0)))
                            .when(!self.files_open && !has_headers, |d| d.right_0())
                            .h(px(if dock_header_traffic_lights || self.files_open {
                                38.0
                            } else {
                                32.0
                            })),
                    ),
            )
            .child(taskbar)
            .into_any_element()
    }

    // ── Float Pill Implementation (centered top macOS glass island) ──────

    fn render_float_pill_layout(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let done_col = tokens.success;
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let can_close_tab = self.workspace.tabs.len() > 1;

        let kt = cx.theme().clone();
        let sidebar_phase = self.sidebar_anim_phase;
        let reduce_motion = cx.reduce_motion();
        let tab_chips: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let (tab_activity, _) = self.tab_activity(&pane_ids, cx);
                let chip_grp = SharedString::from(format!("float-tab-{}", tid.0));
                div()
                    .id(chip_grp.clone())
                    .group(chip_grp.clone())
                    .flex_none()
                    .h(tokens.row_height)
                    .pl(px(11.0))
                    .pr(px(if can_close_tab { 6.0 } else { 11.0 }))
                    .rounded_full()
                    .when(selected, |d| d.bg(active_bg))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_tab_context_menu(tid, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(Self::tab_icon_element(
                        tab,
                        12.5,
                        if tab_activity == AgentPaneActivity::NeedsInput {
                            kt.warning
                        } else if tab_activity == AgentPaneActivity::Done {
                            done_col
                        } else {
                            tab.color_tag.map(tab_color_hsla).unwrap_or(if selected {
                                tokens.text
                            } else {
                                tokens.text_faint
                            })
                        },
                        &tokens,
                    ))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(
                                if selected
                                    || tab_activity == AgentPaneActivity::Working
                                    || tab_activity == AgentPaneActivity::Done
                                {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                },
                            )
                            .text_color(if tab_activity == AgentPaneActivity::Working {
                                tokens.text_muted
                            } else if selected || tab_activity == AgentPaneActivity::Done {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(if tab_activity == AgentPaneActivity::Working {
                                render_vanta_shimmer_text(
                                    tab.display_title(),
                                    sidebar_phase,
                                    tokens.text_muted,
                                    tokens.text,
                                    reduce_motion,
                                )
                            } else {
                                tab.display_title().into_any_element()
                            }),
                    )
                    .when(tab_activity == AgentPaneActivity::NeedsInput, |d| {
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(kt.warning),
                        )
                    })
                    .when(tab_activity == AgentPaneActivity::Done, |d| {
                        d.child(
                            div()
                                .w(px(13.0))
                                .h(px(13.0))
                                .flex_none()
                                .rounded_full()
                                .bg(done_col.opacity(0.18))
                                .border_1()
                                .border_color(done_col.opacity(0.45))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(px(8.5))
                                        .flex_none()
                                        .text_color(done_col),
                                ),
                        )
                    })
                    .when(tab_unread > 0, |d| {
                        let c = kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt,
                            &tokens,
                        );
                        d.child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .when(can_close_tab, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("float-cls-{}", tid.0)))
                                .w(px(16.0))
                                .h(px(16.0))
                                .flex_none()
                                .rounded_full()
                                .cursor(CursorStyle::PointingHand)
                                .when(!selected, |c| {
                                    c.opacity(0.0)
                                        .group_hover(chip_grp.clone(), |s| s.opacity(1.0))
                                })
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("Close tab (⌘⇧W)").build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_tab_by_id(tid, window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(10.0))
                                        .text_color(tokens.text_faint),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let inline_actions = self.render_pill_inline_actions(false, window, cx);

        // Quick click creates a new tab immediately; long hover (~260ms) extends the pill horizontally with icons.
        let plus_button = div()
            .flex()
            .items_center()
            .child(
                div()
                    .id("float-plus-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .flex_none()
                    .rounded_full()
                    .when(self.dock_plus_menu_open, |d| d.bg(active_bg))
                    .when(!self.dock_plus_menu_open, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_dock_plus_btn_hover(*hovered, cx);
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_tab(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(Icon::new(IconName::Plus).size(px(14.0)).text_color(
                        if self.dock_plus_menu_open {
                            tokens.text
                        } else {
                            tokens.text_muted
                        },
                    )),
            )
            .when_some(inline_actions, |d, strip| d.child(strip));

        let float_scroll = self.horizontal_tab_scroll.clone();
        // True floating glass island pill hovering over a full-bleed canvas.
        let pill_bar = div()
            .id("float-fixed-bar")
            .h(px(row_h + 10.0))
            .max_w(relative(0.92))
            .px(px(6.0))
            .rounded_full()
            .bg(tokens.pill_bg)
            .border_1()
            .border_color(tokens.pill_border)
            .shadow(floating_shadows(tokens.is_dark))
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .id("float-tabs-scroll")
                    .flex_shrink(1.0)
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.horizontal_tab_scroll)
                    .on_scroll(cx.listener(move |_, ev, _, cx| {
                        Self::handle_horizontal_tab_wheel(&float_scroll, ev, cx);
                    }))
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .children(tab_chips),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(1.0))
                    .h(px(16.0))
                    .mx(px(3.0))
                    .bg(tokens.border_subtle),
            )
            .child(div().flex_none().child(plus_button))
            .child(self.icon_pill_btn(
                "float-git-btn",
                IconName::GitBranch,
                "Toggle Git & Changes (⌃⌘G)",
                self.companion_open,
                &tokens,
                cx.listener(|this, _, _, cx| this.toggle_git_panel(cx)),
            ))
            .child(self.icon_pill_btn(
                "float-files-btn",
                IconName::PanelLeft,
                "Toggle Files & viewer (⌃⌘E)",
                self.files_open,
                &tokens,
                cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
            ))
            .child(self.notif_trigger_btn("float-notif-btn", 24.0, 12.0, &tokens, cx))
            .child(self.icon_pill_btn(
                "float-settings-btn",
                IconName::Settings,
                "Settings (⌘,)",
                self.is_settings_open(),
                &tokens,
                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
            ));

        let has_headers = self.active_tab_has_pane_headers();
        let has_margin = settings.pane_margin > 0.5;
        let is_carded = has_margin || settings.pane_radius > 0.5;
        let single_self_clearing_float = self.workspace.active_tab().is_some_and(|tab| {
            let single_pid = tab.maximized_pane.or_else(|| {
                (tab.root.pane_count() == 1)
                    .then(|| tab.root.pane_ids().into_iter().next())
                    .flatten()
            });
            single_pid.is_some_and(|pid| {
                matches!(
                    self.pane_kind(pid),
                    PaneKind::Agent { .. }
                        | PaneKind::Settings
                        | PaneKind::UsageInsights
                        | PaneKind::Automations
                )
            })
        });
        // Zoom-scaled top clearance matching pill height + drop shadow so row 0 is never clipped
        // at high app_zoom (>= 1.20) or Spacious density.
        let float_clearance_px = (row_h + 28.0).max(56.0);
        let stage_top_pad = if has_headers || !single_self_clearing_float {
            float_clearance_px
        } else {
            0.0
        };
        let explorer_top = float_clearance_px;
        let files_sidebar = self.render_files_sidebar(explorer_top, is_carded, window, cx);
        let companion_sidebar = self.render_companion_sidebar(explorer_top, is_carded, window, cx);
        let stage = self.render_terminal_stage(is_carded, false, window, cx);

        div()
            .relative()
            .size_full()
            .when(has_margin, |d| d.p(tokens.pane_margin))
            .flex()
            .flex_row()
            .when_some(files_sidebar, |d, el| d.child(el))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(!is_carded, |d| d.bg(tokens.pane_bg))
                    .child(div().size_full().pt(px(stage_top_pad)).child(stage)),
            )
            .when_some(companion_sidebar, |d, el| d.child(el))
            .child(
                self.window_drag_zone("float-top-drag")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(float_clearance_px - 6.0)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(pill_bar),
            )
            .into_any_element()
    }

    // ── Layout 7: Focus (Razor-thin 26px tmux-style bottom statusline) ───

    fn render_focus_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let row_h = (f32::from(tokens.row_height) / app_zoom().max(0.5)).clamp(22.0, 36.0);
        let kt = cx.theme().clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let dnd = cx.global::<AppThemeState>().settings.notifications.do_not_disturb;
        let total_unread = self.notifications.unread_count();
        let unread_color = self
            .notifications
            .highest_unread_kind()
            .map(|k| kind_color(k, &kt, &tokens))
            .unwrap_or(tokens.accent);

        let cwd_short: SharedString = {
            let cwd = self.workspace.focused_cwd();
            if let Some(home) = dirs::home_dir()
                && let Ok(rel) = cwd.strip_prefix(&home)
            {
                if rel.as_os_str().is_empty() {
                    "~".into()
                } else {
                    format!("~/{}", rel.display()).into()
                }
            } else {
                cwd.display().to_string().into()
            }
        };

        let tab_segments: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let num = idx + 1;

                div()
                    .id(SharedString::from(format!("focus-tab-{}", tid.0)))
                    .flex_none()
                    .relative()
                    .h_full()
                    .px(px(9.0))
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .when(selected, |d| d.bg(active_bg))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                            this.open_tab_context_menu(tid, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .when(selected, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(1.5))
                                .bg(tokens.accent),
                        )
                    })
                    .when_some(tab.color_tag, |d, tag| {
                        d.child(
                            div()
                                .w(px(5.0))
                                .h(px(5.0))
                                .flex_none()
                                .rounded_full()
                                .bg(tab_color_hsla(tag)),
                        )
                    })
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(if selected {
                                tokens.accent
                            } else {
                                tokens.text_faint
                            })
                            .child(format!("{num}:")),
                    )
                    .when_some(Self::tab_agent_kind(tab), |d, agent| {
                        d.child(render_provider_svg(
                            agent.brand_icon_key(),
                            11.5,
                            rgb_hex(agent.accent_hex()),
                        ))
                    })
                    .child(
                        div()
                            .max_w(px(130.0))
                            .truncate()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(if selected {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(tab.display_title()),
                    )
                    .when(tab_unread > 0, |d| {
                        let c = kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt,
                            &tokens,
                        );
                        d.child(
                            div()
                                .w(px(5.5))
                                .h(px(5.5))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let status_btn = |id: &'static str,
                          label: &'static str,
                          active: bool,
                          on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .h_full()
                .px(px(8.0))
                .border_l_1()
                .border_color(tokens.border_subtle)
                .when(active, |d| d.bg(active_bg))
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.5))
                .text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
                .child(label)
        };

        let focus_scroll = self.horizontal_tab_scroll.clone();
        let status_bar = div()
            .id("focus-statusbar")
            .w_full()
            .h(px((row_h - 2.0).max(22.0)))
            .flex_none()
            .bg(tokens.taskbar_bg)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .max_w(relative(0.68))
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("focus-tabs-scroll")
                            .flex_shrink(1.0)
                            .min_w_0()
                            .h_full()
                            .overflow_x_scroll()
                            .track_scroll(&self.horizontal_tab_scroll)
                            .on_scroll(cx.listener(move |_, ev, _, cx| {
                                Self::handle_horizontal_tab_wheel(&focus_scroll, ev, cx);
                            }))
                            .flex()
                            .items_center()
                            .children(tab_segments),
                    )
                    .child(
                        div()
                            .id("focus-new-tab-btn")
                            .flex_none()
                            .h_full()
                            .px(px(8.0))
                            .border_r_1()
                            .border_color(tokens.border_subtle)
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .tooltip(|w, cx| Tooltip::new("New tab (⌘T)").build(w, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx)))
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(px(11.0))
                                    .text_color(tokens.text_faint),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(12.0))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.5))
                    .text_color(tokens.text_faint)
                    .truncate()
                    .child(cwd_short),
            )
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("focus-notif-btn")
                            .h_full()
                            .px(px(9.0))
                            .border_l_1()
                            .border_color(tokens.border_subtle)
                            .when(self.overlay == ActiveOverlay::Notifications, |d| {
                                d.bg(active_bg)
                            })
                            .when(self.overlay != ActiveOverlay::Notifications, |d| {
                                d.hover(move |s| s.bg(hover_bg))
                            })
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_notifications(window, cx);
                            }))
                            .when(total_unread > 0, |d| {
                                d.child(
                                    div()
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .rounded_full()
                                        .bg(unread_color),
                                )
                            })
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .font_weight(if total_unread > 0 {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if total_unread > 0 && !dnd {
                                        unread_color
                                    } else {
                                        tokens.text_muted
                                    })
                                    .child(if dnd {
                                        "dnd".to_string()
                                    } else if total_unread > 0 {
                                        format!(
                                            "{total_unread} {}",
                                            if total_unread == 1 { "alert" } else { "alerts" }
                                        )
                                    } else {
                                        "alerts".to_string()
                                    }),
                            ),
                    )
                    .child(status_btn(
                        "focus-files-btn",
                        "files",
                        self.files_open,
                        Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(status_btn(
                        "focus-settings-btn",
                        "⌘,",
                        self.is_settings_open(),
                        Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                    )),
            );

        let has_headers = self.active_tab_has_pane_headers();
        let has_margin = settings.pane_margin > 0.5;
        let is_carded = has_margin || settings.pane_radius > 0.5;
        let header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let files_sidebar = self.render_files_sidebar(38.0, is_carded, window, cx);
        let companion_sidebar = self.render_companion_sidebar(38.0, is_carded, window, cx);
        let stage = self.render_terminal_stage(is_carded, header_traffic_lights, window, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(has_margin, |d| d.p(tokens.pane_margin))
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(!is_carded, |d| d.bg(tokens.pane_bg))
                            .child(div().size_full().pt(px(stage_top_pad)).child(stage)),
                    )
                    .when_some(companion_sidebar, |d, el| d.child(el))
                    .when(!has_headers, |d| {
                        d.child(
                            self.window_drag_zone("focus-top-drag")
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(32.0)),
                        )
                    }),
            )
            .child(status_bar)
            .into_any_element()
    }

}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab_id = self.workspace.active_tab_id;
        if self.last_rendered_tab_id != Some(active_tab_id) {
            let switched = self.last_rendered_tab_id.is_some();
            self.last_rendered_tab_id = Some(active_tab_id);
            if switched {
                self.notify_active_tab_agents(cx);
                self.pending_focus_active_pane = true;
            }
        }
        if !self.pending_drop_wallpapers.is_empty() {
            for old_img in self.pending_drop_wallpapers.drain(..) {
                let _ = window.drop_image(old_img);
            }
        }
        let settings = cx.global::<AppThemeState>().settings.clone();
        let next_bg = crate::startup::effective_window_background(&settings);
        if self.last_window_background != next_bg {
            self.last_window_background = next_bg;
            cx.defer_in(window, move |_this, window, _cx| {
                window.set_background_appearance(next_bg);
            });
        }
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let active_wallpaper = if !settings.background_image.path.trim().is_empty() {
            self.wallpaper_image.clone()
        } else {
            None
        };
        let root_bg = if active_wallpaper.is_some()
            && settings.window_material == term_core::WindowMaterial::Solid
        {
            tokens.term_bg
        } else {
            tokens.window_bg
        };
        let wallpaper_fit = match settings.background_image.fit {
            BackgroundFit::Cover => ObjectFit::Cover,
            BackgroundFit::Contain => ObjectFit::Contain,
        };
        let wallpaper_opacity = settings.background_image.opacity.clamp(0.0, 1.0);
        let wallpaper_scrim = settings.background_image.scrim.clamp(0.0, 0.95);

        let body = match settings.layout {
            LayoutMode::Rail => self.render_rail_layout(window, cx),
            LayoutMode::Float => self.render_float_layout(window, cx),
            LayoutMode::Studio => self.render_studio_layout(window, cx),
            LayoutMode::Dock => self.render_dock_layout(window, cx),
            LayoutMode::Focus => self.render_focus_layout(window, cx),
        };
        let pip_overlay = self.render_pip_overlay(&settings, &tokens, window, cx);
        self.sync_browser_webview_visibility(cx);
        let modal_open = self.overlay != ActiveOverlay::None
            || self.pane_menu.is_some()
            || self.tab_menu.is_some()
            || self.rename_tab.tab_id.is_some();
        if modal_open {
            crate::browser_pane::ensure_gpui_first_responder(window, true);
        } else if self.pending_focus_active_pane {
            self.pending_focus_active_pane = false;
            self.focus_active_pane(window, cx);
        }
        let right_inset_px = self.effective_right_rail_inset_px(&settings);

        let palette_overlay =
            render_command_palette(self, self.overlay == ActiveOverlay::CommandPalette, window, cx);
        let skills_marketplace_overlay = render_skills_marketplace(
            self,
            self.overlay == ActiveOverlay::SkillsMarketplace,
            window,
            cx,
        );
        let mcp_marketplace_overlay = render_mcp_marketplace(
            self,
            self.overlay == ActiveOverlay::McpMarketplace,
            window,
            cx,
        );
        let notif_center_overlay = render_notification_center(
            self,
            self.overlay == ActiveOverlay::Notifications,
            window,
            cx,
        );
        let notif_toasts = if matches!(
            self.overlay,
            ActiveOverlay::Notifications
                | ActiveOverlay::CommandPalette
                | ActiveOverlay::SkillsMarketplace
                | ActiveOverlay::McpMarketplace
        ) {
            None
        } else {
            render_notification_toasts(self, window, cx)
        };
        let pane_menu_overlay = render_pane_context_menu(self, window, cx);
        let tab_menu_overlay = render_tab_context_menu(self, window, cx);
        let rename_overlay = render_rename_tab_modal(self, window, cx);
        let toast_text = self
            .layout_toast
            .as_ref()
            .filter(|(_, exp)| Instant::now() < *exp)
            .map(|(msg, _)| msg.clone());
        let toast_pres = sample_presence(
            "shell-layout-toast-pres",
            toast_text.is_some(),
            popover_transition(),
            window,
            cx,
        );
        let toast_display_msg = toast_text.clone().or_else(|| {
            toast_pres
                .should_render()
                .then(|| self.layout_toast.as_ref().map(|(m, _)| m.clone()))
                .flatten()
        });

        div()
            .id("termemu-root")
            .key_context("Shell")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(root_bg)
            .font_family(tokens.ui_sans.clone())
            .text_color(tokens.text)
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &RenameTab, w, cx| {
                let tid = this.workspace.active_tab_id;
                this.begin_rename_tab(tid, w, cx);
            }))
            .on_action(cx.listener(|this, _: &ChangeFolder, w, cx| {
                let tid = this.workspace.active_tab_id;
                this.prompt_change_tab_folder(tid, w, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id() {
                    this.close_pane_by_id(pid, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                let tid = this.workspace.active_tab_id;
                this.close_tab_by_id(tid, w, cx);
            }))
            .on_action(
                cx.listener(|this, _: &SplitRight, w, cx| {
                    this.split_active(SplitAxis::Horizontal, w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SplitDown, w, cx| {
                    this.split_active(SplitAxis::Vertical, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleMaximizePane, _, cx| {
                this.workspace.toggle_maximize_focused();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, w, cx| {
                if this.workspace.focus_direction(Direction::Left).is_some() {
                    this.focus_active_pane(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPaneRight, w, cx| {
                if this.workspace.focus_direction(Direction::Right).is_some() {
                    this.focus_active_pane(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, w, cx| {
                if this.workspace.focus_direction(Direction::Up).is_some() {
                    this.focus_active_pane(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPaneDown, w, cx| {
                if this.workspace.focus_direction(Direction::Down).is_some() {
                    this.focus_active_pane(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &MovePaneLeft, _, cx| {
                if this.workspace.swap_focused_with_neighbor(Direction::Left) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &MovePaneRight, _, cx| {
                if this.workspace.swap_focused_with_neighbor(Direction::Right) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &MovePaneUp, _, cx| {
                if this.workspace.swap_focused_with_neighbor(Direction::Up) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &MovePaneDown, _, cx| {
                if this.workspace.swap_focused_with_neighbor(Direction::Down) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &RebalancePanes, _, cx| {
                if this.workspace.rebalance_active_tab() {
                    this.show_toast("Splits rebalanced".into(), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| {
                this.workspace.cycle_tab(1);
                this.sync_files_root_to_active_pane(cx);
                this.focus_active_pane(w, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| {
                this.workspace.cycle_tab(-1);
                this.sync_files_root_to_active_pane(cx);
                this.focus_active_pane(w, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.select_tab_index(0, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.select_tab_index(1, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.select_tab_index(2, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.select_tab_index(3, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.select_tab_index(4, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.select_tab_index(5, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.select_tab_index(6, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.select_tab_index(7, w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab9, w, cx| this.select_tab_index(8, w, cx)))
            .on_action(cx.listener(|this, _: &CycleLayout, _, cx| this.cycle_layout_mode(cx)))
            .on_action(cx.listener(|this, _: &ToggleRail, _, cx| this.toggle_rail_collapsed(cx)))
            .on_action(
                cx.listener(|this, _: &OpenThemePicker, w, cx| this.open_theme_picker(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleFilesPanel, _, cx| this.toggle_files_panel(cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleGitPanel, _, cx| this.toggle_git_panel(cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleCommandPalette, w, cx| this.toggle_palette(w, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenAgent, w, cx| this.open_omp_agent(w, cx)))
            .on_action(
                cx.listener(|this, _: &OpenAgentHistory, w, cx| this.open_agent_history(w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleFoldWork, w, cx| this.toggle_agent_fold_work(w, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenBrowser, w, cx| {
                this.open_browser_pane(String::new(), BrowserPlacement::Pane, w, cx);
            }))
            .on_action(cx.listener(|this, _: &PopOutPaneToPip, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id() {
                    this.pop_out_pane_to_pip(pid, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSecretsVault, w, cx| {
                this.toggle_secrets_vault(w, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleMemory, w, cx| {
                this.toggle_memory(w, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleAgentInterface, w, cx| {
                    this.toggle_agent_interface(w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleSkillsMarketplace, w, cx| {
                    this.toggle_skills_marketplace(w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleMcpMarketplace, w, cx| {
                    this.toggle_mcp_marketplace(w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleAutomations, w, cx| {
                    this.toggle_automations(w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleUsageInsights, w, cx| {
                    this.toggle_usage_insights(w, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleNotifications, w, cx| {
                    this.toggle_notifications(w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &JumpToLatestNotification, w, cx| {
                this.jump_to_latest_notification(w, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDoNotDisturb, _, cx| {
                this.toggle_do_not_disturb(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSettings, w, cx| this.toggle_settings(w, cx)))
            .on_action(cx.listener(|this, _: &CheckForUpdates, w, cx| {
                this.settings_category = SettingsCategory::SessionsAndPerf;
                this.open_settings_pane(w, cx);
                this.check_for_updates(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFind, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id() {
                    if let Some(pane) = this.panes.get(&pid).cloned() {
                        pane.update(cx, |p, cx| p.toggle_find(cx));
                    } else if let Some(ed) = this.preview_panes.get(&pid).cloned() {
                        ed.update(cx, |e, cx| e.open_search(w, cx));
                    } else if let Some(ap) = this.agent_panes.get(&pid).cloned() {
                        ap.update(cx, |a, cx| a.open_transcript_search(w, cx));
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &SaveFile, _, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(editor) = this.preview_panes.get(&pid).cloned()
                {
                    editor.update(cx, |v, cx| v.save_to_disk(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ClearTerminal, _, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(pane) = this.panes.get(&pid)
                {
                    pane.read(cx).engine.write_bytes(b"\x0c");
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(br) = this.browser_panes.get(&pid).cloned()
                {
                    br.update(cx, |v, cx| v.adjust_zoom(0.1, cx));
                    return;
                }
                this.mutate_settings(|s| s.app_zoom += 0.08, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
                this.show_toast(format!("Zoom {:.0}%", next.app_zoom * 100.0), cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(br) = this.browser_panes.get(&pid).cloned()
                {
                    br.update(cx, |v, cx| v.adjust_zoom(-0.1, cx));
                    return;
                }
                this.mutate_settings(|s| s.app_zoom -= 0.08, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
                this.show_toast(format!("Zoom {:.0}%", next.app_zoom * 100.0), cx);
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(br) = this.browser_panes.get(&pid).cloned()
                {
                    br.update(cx, |v, cx| v.reset_zoom(cx));
                    return;
                }
                this.mutate_settings(|s| s.app_zoom = term_core::DEFAULT_APP_ZOOM, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
                this.show_toast("Zoom 100%".to_string(), cx);
            }))
            .capture_any_mouse_down(|_, window, _| {
                // Any click routed to GPUI (clicks inside a visible WKWebView bypass GPUI)
                // should ensure GPUIView owns AppKit firstResponder so keystrokes never
                // fall through to NSWindow::keyDown: (macOS beep).
                crate::browser_pane::ensure_gpui_first_responder(window, true);
            })
            .capture_key_down(cx.listener(Self::capture_palette_key_down))
            .on_key_down(cx.listener(Self::handle_shell_key_down))
            .on_mouse_move(cx.listener(Self::handle_root_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_mouse_resizes(cx)),
            )
            .when_some(active_wallpaper, |d, img_arc| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .child(
                            img(img_arc)
                                .size_full()
                                .object_fit(wallpaper_fit)
                                .opacity(wallpaper_opacity),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(tokens.term_bg.opacity(wallpaper_scrim)),
                )
            })
            .child(body)
            .when_some(
                if toast_text.is_none() {
                    match &self.update_state {
                        UpdateState::Available(rel) => Some((
                            format!("Update v{} available · Install", rel.version),
                            true,
                        )),
                        UpdateState::ReadyToRelaunch { version, .. } => {
                            Some((format!("v{version} installed · Relaunch"), false))
                        }
                        _ => None,
                    }
                } else {
                    None
                },
                |d, (label, is_install)| {
                    let accent = tokens.accent;
                    d.child(
                        div()
                            .id("update-available-pill")
                            .absolute()
                            .bottom(px(match settings.layout {
                                LayoutMode::Dock => 58.0,
                                LayoutMode::Focus => 38.0,
                                _ => 16.0,
                            }))
                            .right(px(right_inset_px))
                            .px(px(12.0))
                            .h(px(30.0))
                            .rounded_full()
                            .bg(tokens.pill_bg)
                            .border_1()
                            .border_color(accent.opacity(0.60))
                            .shadow(floating_shadows(tokens.is_dark))
                            .hover(move |s| s.border_color(accent))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if is_install {
                                    this.install_available_update(cx);
                                } else {
                                    this.relaunch_installed_update(cx);
                                }
                            }))
                            .child(
                                Icon::new(IconName::Download)
                                    .size(px(12.0))
                                    .text_color(accent),
                            )
                            .child(label),
                    )
                },
            )
            .when_some(toast_display_msg, |d, msg| {
                let t = toast_pres.progress.clamp(0.0, 1.0);
                let base_bottom = match settings.layout {
                    LayoutMode::Dock => 58.0,
                    LayoutMode::Focus => 38.0,
                    _ => 16.0,
                };
                d.child(
                    div()
                        .absolute()
                        .bottom(px(base_bottom - (1.0 - t) * 8.0))
                        .right(px(right_inset_px))
                        .opacity(t)
                        .px(px(11.0))
                        .h(px(28.0))
                        .rounded_full()
                        .bg(tokens.pill_bg)
                        .border_1()
                        .border_color(tokens.pill_border)
                        .shadow(floating_shadows(tokens.is_dark))
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(msg),
                )
            })
            .when_some(pip_overlay, |d, el| d.child(el))
            .when_some(palette_overlay, |d, el| d.child(el))
            .when_some(skills_marketplace_overlay, |d, el| d.child(el))
            .when_some(mcp_marketplace_overlay, |d, el| d.child(el))
            .when_some(notif_center_overlay, |d, el| d.child(el))
            .when_some(notif_toasts, |d, el| d.child(el))
            .when_some(pane_menu_overlay, |d, el| d.child(el))
            .when_some(tab_menu_overlay, |d, el| d.child(el))
            .when_some(rename_overlay, |d, el| d.child(el))
    }
}

fn working_phase_alpha(phase: f32, is_dark: bool, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 1.0;
    }
    let wave = 0.5 - 0.5 * phase.cos();
    if is_dark {
        0.34 + 0.66 * wave
    } else {
        0.38 + 0.62 * wave
    }
}

/// Computes a smooth breathing text color for actively working sidebar/tab/pane labels
/// so tabs indicate live work cleanly by phasing the text instead of spinning a circle icon.
fn working_phase_text_color(phase: f32, tokens: &ThemeTokens, reduce_motion: bool) -> gpui_kit::Hsla {
    tokens
        .text
        .opacity(working_phase_alpha(phase, tokens.is_dark, reduce_motion))
}

fn aggregate_tab_activity(
    states: impl IntoIterator<Item = AgentPaneActivity>,
) -> (AgentPaneActivity, usize) {
    let mut needs_input = false;
    let mut has_done = false;
    let mut working_count = 0usize;
    for st in states {
        match st {
            AgentPaneActivity::NeedsInput => needs_input = true,
            AgentPaneActivity::Done => has_done = true,
            AgentPaneActivity::Working => working_count += 1,
            AgentPaneActivity::Idle => {}
        }
    }
    let state = if needs_input {
        AgentPaneActivity::NeedsInput
    } else if has_done {
        AgentPaneActivity::Done
    } else if working_count > 0 {
        AgentPaneActivity::Working
    } else {
        AgentPaneActivity::Idle
    };
    (state, working_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_activity_aggregates_priority_and_working_count() {
        assert_eq!(
            aggregate_tab_activity([AgentPaneActivity::Idle, AgentPaneActivity::Idle]),
            (AgentPaneActivity::Idle, 0)
        );
        assert_eq!(
            aggregate_tab_activity([AgentPaneActivity::Idle, AgentPaneActivity::Working]),
            (AgentPaneActivity::Working, 1)
        );
        assert_eq!(
            aggregate_tab_activity([
                AgentPaneActivity::Working,
                AgentPaneActivity::Working,
                AgentPaneActivity::Idle
            ]),
            (AgentPaneActivity::Working, 2)
        );
        assert_eq!(
            aggregate_tab_activity([
                AgentPaneActivity::Working,
                AgentPaneActivity::Done,
                AgentPaneActivity::Idle
            ]),
            (AgentPaneActivity::Done, 1)
        );
        assert_eq!(
            aggregate_tab_activity([
                AgentPaneActivity::Working,
                AgentPaneActivity::Done,
                AgentPaneActivity::NeedsInput,
                AgentPaneActivity::Working
            ]),
            (AgentPaneActivity::NeedsInput, 2)
        );
    }

    #[test]
    fn working_phase_text_color_oscillates_smoothly_and_respects_reduce_motion() {
        let trough = working_phase_alpha(0.0, true, false);
        let crest = working_phase_alpha(std::f32::consts::PI, true, false);
        assert!(trough < 0.40, "trough should be clearly dimmed: {trough}");
        assert!(crest > 0.99, "crest should reach full brightness: {crest}");
        assert!((working_phase_alpha(0.0, true, true) - 1.0).abs() < 0.001);
        assert!((working_phase_alpha(0.0, false, false) - 0.38).abs() < 0.001);
    }
}
