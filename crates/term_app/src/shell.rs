use crate::actions::{
    ChangeFolder, CheckForUpdates, ClearTerminal, ClosePane, CloseTab, CycleLayout, FocusPaneDown,
    FocusPaneLeft, FocusPaneRight, FocusPaneUp, JumpToLatestNotification, MovePaneDown,
    MovePaneLeft, MovePaneRight, MovePaneUp, NewTab, NextTab, OpenAgent, PrevTab, RebalancePanes,
    RenameTab, ResetZoom, SHORTCUT_DEFS, SaveFile, SelectTab1, SelectTab2, SelectTab3, SelectTab4,
    SelectTab5, SelectTab6, SelectTab7, SelectTab8, SelectTab9, SplitDown, SplitRight,
    ToggleAgentInterface, ToggleCommandPalette, ToggleDoNotDisturb, ToggleFilesPanel, ToggleFind,
    ToggleMaximizePane, ToggleNotifications, ToggleSettings, ZoomIn, ZoomOut,
    format_keystroke_display, keystroke_to_binding_spec, register_keybindings_with_overrides,
};
use crate::agent_pane::{AgentPaneEvent, AgentPaneView};
use crate::command_palette::{
    CommandPaletteState, PaletteAction, PaletteFilter, build_palette_items,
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
    kind_color, kind_icon, render_notification_center, render_notification_toasts,
};
use crate::pane_context_menu::{
    PaneContextMenu, RenameTabState, TabContextMenu, TabModalMode, render_pane_context_menu,
    render_rename_tab_modal, render_tab_context_menu, tab_color_hsla,
};
use crate::settings_view::{
    AgentSettingsTab, SettingsCategory, SettingsControls, ThemeFilter, render_settings_pane,
};
use crate::terminal_element::set_defer_pty_resize;
use crate::terminal_pane::{TerminalPaneEvent, TerminalPaneView};
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, ThemeTokens, app_zoom, floating_shadows, px, rail_card_shadows,
    sync_kit_theme, theme_pack_by_id, window_background_for_material,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, DragMoveEvent, Entity,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseMoveEvent, ParentElement, PathPromptOptions, Pixels, Render, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowControlArea,
    canvas, div, relative,
};
use term_core::{
    AgentHookKind, AgentHookStatus, AgentInterfaceMode, AgentOpenPlacement, AppSettings,
    AppearanceMode, BellBehavior,
    CURRENT_VERSION, CloseOnExit, DEFAULT_TOAST_DURATION_MS, Direction, IncomingHookPayload,
    IsolationInfraStatus, LayoutMode, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, NotificationCenter,
    NotificationFilter, NotificationId, NotificationKind, NotificationOrigin, NotifySocketGuard,
    OmpLiveConfig, OscUrgency, PaneDropZone, PaneId, PaneKind, ReleaseInfo, SplitAxis, SplitId,
    SplitNode, TabId, TerminalTab, WorkspaceState, build_omp_cli_command, check_for_update,
    classify_notification_kind, default_notify_socket_path, default_session_path,
    default_settings_path, deliver_os_notification, detect_agent_name, detect_all_agent_hooks,
    detect_isolation_infra, download_and_install_update, format_relative_time, install_agent_hook,
    load_omp_live_config, load_session, now_unix_ms, play_notification_sound,
    resolve_notify_binary_path, resolve_omp_binary, save_session, save_settings, schedule_relaunch,
    set_omp_config_value, start_notify_listener, truncate_chars, uninstall_agent_hook,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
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
            .shadow(floating_shadows())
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
            .shadow(floating_shadows())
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
    pub files: FilesAndViewerState,
    pub files_open: bool,
    live_files_width: Option<f32>,
    resizing_side_panel: Option<ActiveSidePanelResize>,
    resizing_split: Option<ActiveSplitResize>,
    split_bounds: Rc<RefCell<HashMap<SplitId, Bounds<Pixels>>>>,
    dragging_pane: Option<PaneId>,
    pane_drop_target: Option<(PaneId, PaneDropZone)>,
    window_drag_armed: Rc<Cell<bool>>,
    collapsed_pane_groups: HashSet<TabId>,
    collapsed_tab_groups: HashSet<String>,
    hovered_dock_tab: Option<TabId>,
    /// Dock `+` long-hover launcher tray state (quick click = new tab, long hover = more views/settings).
    dock_plus_menu_open: bool,
    dock_plus_hovering_btn: bool,
    dock_plus_hovering_tray: bool,
    _dock_plus_task: Option<Task<()>>,
    /// Zen top-edge hover-reveal ribbon state.
    pub zen_bar_open: bool,
    zen_hovering_trigger: bool,
    zen_hovering_bar: bool,
    _zen_bar_task: Option<Task<()>>,
    /// Deck zoomed workspace tile (`None` = show live bento grid of all workspaces).
    deck_zoomed_tab: Option<TabId>,
    layout_toast: Option<(String, Instant)>,
    overlay: ActiveOverlay,
    pub command_palette: CommandPaletteState,
    pub pane_menu: Option<PaneContextMenu>,
    pub tab_menu: Option<TabContextMenu>,
    pub rename_tab: RenameTabState,
    pub recently_closed: Vec<RecentlyClosedItem>,
    pub settings_category: SettingsCategory,
    pub agent_settings_tab: AgentSettingsTab,
    pub settings_theme_filter: ThemeFilter,
    pub settings_search_query: String,
    pub settings_controls: SettingsControls,
    pub omp_live_config: OmpLiveConfig,
    pub omp_config_loading: bool,
    pub omp_config_status: Option<(String, bool)>,
    omp_config_write_seq: u64,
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
    last_window_material: term_core::WindowMaterial,
    _toast_task: Option<Task<()>>,
}

impl Focusable for ShellView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ShellView {
    pub fn new(initial_cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
        let rename_tab = RenameTabState::new(window, cx);
        let focus_handle = cx.focus_handle();
        let agent_hook_statuses = detect_all_agent_hooks();

        let (hook_tx, hook_rx) = smol::channel::unbounded::<IncomingHookPayload>();
        let notify_socket = default_notify_socket_path().and_then(|sock_path| {
            let tx = hook_tx.clone();
            match start_notify_listener(sock_path, move |payload| {
                let _ = tx.try_send(payload);
            }) {
                Ok(guard) => Some(guard),
                Err(err) => {
                    tracing::warn!("Could not start agent notify socket: {err}");
                    None
                }
            }
        });
        let notify_socket_path = notify_socket.as_ref().map(|g| g.path().to_path_buf());
        let notify_listener_task = if notify_socket.is_some() {
            Some(cx.spawn_in(window, async move |this, cx| {
                while let Ok(payload) = hook_rx.recv().await {
                    let res = this.update_in(cx, |view, window, cx| {
                        view.handle_incoming_hook_payload(payload, window, cx);
                    });
                    if res.is_err() {
                        break;
                    }
                }
            }))
        } else {
            None
        };

        let mut view = Self {
            workspace,
            panes: HashMap::new(),
            pane_subs: HashMap::new(),
            preview_panes: HashMap::new(),
            preview_subs: HashMap::new(),
            agent_panes: HashMap::new(),
            agent_subs: HashMap::new(),
            files,
            files_open: false,
            live_files_width: None,
            resizing_side_panel: None,
            resizing_split: None,
            split_bounds: Rc::new(RefCell::new(HashMap::new())),
            dragging_pane: None,
            pane_drop_target: None,
            window_drag_armed: Rc::new(Cell::new(false)),
            collapsed_pane_groups: HashSet::new(),
            collapsed_tab_groups: HashSet::new(),
            hovered_dock_tab: None,
            dock_plus_menu_open: false,
            dock_plus_hovering_btn: false,
            dock_plus_hovering_tray: false,
            _dock_plus_task: None,
            zen_bar_open: false,
            zen_hovering_trigger: false,
            zen_hovering_bar: false,
            _zen_bar_task: None,
            deck_zoomed_tab: None,
            layout_toast: None,
            overlay: ActiveOverlay::None,
            command_palette,
            pane_menu: None,
            tab_menu: None,
            rename_tab,
            recently_closed: Vec::new(),
            settings_category: SettingsCategory::Appearance,
            agent_settings_tab: AgentSettingsTab::Chat,
            settings_theme_filter: ThemeFilter::All,
            settings_search_query: String::new(),
            settings_controls,
            omp_live_config: OmpLiveConfig::default(),
            omp_config_loading: false,
            omp_config_status: None,
            omp_config_write_seq: 0,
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
            last_window_material: settings.window_material,
            _toast_task: None,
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
                    PaneKind::Agent { session_id } => {
                        let cwd = view.pane_cwd(pid);
                        view.ensure_agent_spawned(pid, cwd, session_id, None, window, cx);
                    }
                    PaneKind::Settings => {}
                }
            }
            view.focus_active_pane(window, cx);
        }
        if settings.auto_check_updates && !is_driver {
            view.schedule_startup_update_check(cx);
        }
        view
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

    fn ensure_agent_spawned(
        &mut self,
        pane_id: PaneId,
        cwd: PathBuf,
        session_id: Option<String>,
        initial_prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<AgentPaneView> {
        if let Some(existing) = self.agent_panes.get(&pane_id) {
            return existing.clone();
        }
        let entity =
            cx.new(|cx| AgentPaneView::new(pane_id, cwd, session_id, initial_prompt, window, cx));
        let sub = cx.subscribe_in(&entity, window, |this, _, ev: &AgentPaneEvent, window, cx| {
            match ev {
                AgentPaneEvent::Focused(pid) => {
                    if this.workspace.focus_pane(*pid) {
                        this.notifications.mark_pane_read(*pid);
                        cx.notify();
                    }
                }
                AgentPaneEvent::ReturnToTerminal { pane_id } => {
                    this.return_agent_pane_to_terminal(*pane_id, window, cx);
                }
                AgentPaneEvent::SwitchToCli {
                    pane_id,
                    session_id,
                } => {
                    this.switch_agent_pane_to_cli(*pane_id, session_id.clone(), window, cx);
                }
                AgentPaneEvent::SessionIdChanged {
                    pane_id,
                    session_id,
                } => {
                    this.workspace
                        .update_agent_session_id(*pane_id, session_id.clone());
                    this.schedule_session_save(cx);
                }
                AgentPaneEvent::OpenFile { path } => {
                    if path.is_file() || path.is_dir() {
                        this.open_file_in_viewer(path.clone(), window, cx);
                    }
                }
                AgentPaneEvent::OpenAgentSettings => {
                    this.open_agent_settings(window, cx);
                }
                AgentPaneEvent::RunInTerminal { command } => {
                    this.run_command_in_terminal(command.clone(), window, cx);
                }
                AgentPaneEvent::Alert { pane_id, alert } => {
                    let kind = if alert.needs_input {
                        NotificationKind::NeedsInput
                    } else {
                        NotificationKind::Completed
                    };
                    let cwd = Some(this.pane_cwd(*pane_id).to_string_lossy().into_owned());
                    this.ingest_notification(
                        Some(*pane_id),
                        None,
                        Some("OMP".to_string()),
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
                            if !enabled_v {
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
            }
        });
        self.agent_subs.insert(pane_id, sub);
        self.agent_panes.insert(pane_id, entity.clone());
        entity
    }

    pub fn open_omp_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = cx.global::<AppThemeState>().settings.agent_interface_mode;
        match mode {
            AgentInterfaceMode::AcpFrontend => self.open_agent_acp_pane(None, window, cx),
            AgentInterfaceMode::CliTerminal => self.open_agent_cli_pane(None, window, cx),
        }
    }

    pub fn open_agent_acp_pane(
        &mut self,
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
                .convert_pane_to_agent(old_id, session_id.clone())
            {
                self.ensure_agent_spawned(new_id, agent_cwd, session_id, None, window, cx);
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
                .convert_pane_to_agent(old_id, session_id.clone())
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            self.ensure_agent_spawned(new_id, cwd, session_id, None, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

        if let Some((pid, cwd)) = self
            .workspace
            .open_agent_pane(SplitAxis::Horizontal, session_id.clone())
        {
            self.ensure_agent_spawned(pid, cwd, session_id, None, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn open_agent_cli_pane(
        &mut self,
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let omp_bin = resolve_omp_binary(settings.agent_omp_binary.as_deref());
        let cmd = build_omp_cli_command(omp_bin.as_deref(), session_id.as_deref());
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
        session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        let omp_bin = resolve_omp_binary(omp_override.as_deref());
        let cmd = build_omp_cli_command(omp_bin.as_deref(), session_id.as_deref());

        if let Some((new_pid, _cwd)) = self.workspace.convert_pane_to_terminal(pane_id) {
            self.agent_panes.remove(&pane_id);
            self.agent_subs.remove(&pane_id);
            let pane = self.ensure_pane_spawned(new_pid, window, cx);
            let line = format!("{cmd}\r");
            pane.read(cx).engine.write_bytes(line.as_bytes());
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            self.show_toast("Switched pane to OMP CLI".into(), cx);
            cx.notify();
        }
    }

    pub fn launch_omp_visual_from_terminal(
        &mut self,
        pane_id: PaneId,
        initial_prompt: Option<String>,
        resume_session_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((new_pid, cwd)) = self
            .workspace
            .convert_pane_to_agent(pane_id, resume_session_id.clone())
        {
            self.panes.remove(&pane_id);
            self.pane_subs.remove(&pane_id);
            self.ensure_agent_spawned(new_pid, cwd, resume_session_id, initial_prompt, window, cx);
            self.focus_active_pane(window, cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn toggle_agent_interface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            match self.pane_kind(pid) {
                PaneKind::Agent { .. } => {
                    let sid = self
                        .agent_panes
                        .get(&pid)
                        .and_then(|ap| ap.read(cx).session_id());
                    self.switch_agent_pane_to_cli(pid, sid, window, cx);
                    return;
                }
                PaneKind::Terminal => {
                    if let Some((new_pid, cwd)) = self.workspace.convert_pane_to_agent(pid, None) {
                        self.panes.remove(&pid);
                        self.pane_subs.remove(&pid);
                        self.mutate_settings(
                            |s| s.agent_interface_mode = AgentInterfaceMode::AcpFrontend,
                            cx,
                        );
                        self.ensure_agent_spawned(new_pid, cwd, None, None, window, cx);
                        self.focus_active_pane(window, cx);
                        self.schedule_session_save(cx);
                        self.show_toast("Switched to OMP ACP + MCP Frontend".into(), cx);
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
            TerminalPaneEvent::LaunchOmpVisual {
                pane_id,
                initial_prompt,
                resume_session_id,
            } => {
                self.launch_omp_visual_from_terminal(
                    pane_id,
                    initial_prompt,
                    resume_session_id,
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
                deliver_os_notification(title, subtitle, body);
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
        self.settings_category = SettingsCategory::Agent;
        self.refresh_agent_config_async(cx);
        self.open_settings_pane(window, cx);
    }

    pub fn refresh_agent_config_async(&mut self, cx: &mut Context<Self>) {
        if self.omp_config_loading {
            return;
        }
        let omp_override = cx
            .global::<AppThemeState>()
            .settings
            .agent_omp_binary
            .clone();
        self.omp_config_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (cfg, infra) = cx
                .background_executor()
                .spawn(async move {
                    (
                        load_omp_live_config(omp_override.as_deref()),
                        detect_isolation_infra(),
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.omp_live_config = cfg;
                view.isolation_infra = infra;
                view.omp_config_loading = false;
                cx.notify();
            });
        })
        .detach();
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
        if key == "defaultThinkingLevel" {
            self.omp_live_config.default_thinking_level = value.clone();
        }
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
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let _ = this.update(cx, |view, cx| {
                    view.set_tab_base_folder(tab_id, dir, cx);
                });
            }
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
            if let Ok(Ok(Some(paths))) = rx.await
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
                let _ = this.update_in(cx, |view, window, cx| {
                    view.mutate_settings(|s| s.startup_directory = formatted.clone(), cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    view.settings_controls
                        .sync_from_settings(&next, window, cx);
                });
            }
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

    fn focus_active_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            if let Some(pane) = self.panes.get(&pid) {
                let handle = pane.read(cx).focus_handle.clone();
                window.focus(&handle, cx);
            } else if let Some(prev) = self.preview_panes.get(&pid) {
                let handle = prev.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            } else if let Some(agent) = self.agent_panes.get(&pid) {
                let handle = agent.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
            } else if matches!(self.pane_kind(pid), PaneKind::Settings) {
                window.focus(&self.focus_handle, cx);
            }
        }
    }

    fn sync_files_root_to_active_pane(&mut self, cx: &mut Context<Self>) {
        let cwd = self.workspace.focused_cwd();
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.files.set_root(cwd, show_hidden);
    }

    pub fn refresh_files_panel(&mut self, cx: &mut Context<Self>) {
        let show_hidden = cx.global::<AppThemeState>().settings.show_hidden_files;
        self.files.refresh(show_hidden);
        cx.notify();
    }

    pub fn toggle_files_panel(&mut self, cx: &mut Context<Self>) {
        self.files_open = !self.files_open;
        if self.files_open {
            self.sync_files_root_to_active_pane(cx);
            self.refresh_files_panel(cx);
        }
        cx.notify();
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

    pub fn mutate_settings(&mut self, f: impl FnOnce(&mut AppSettings), cx: &mut Context<Self>) {
        self.mutate_settings_ex(true, f, cx);
    }

    pub fn mutate_settings_ex(
        &mut self,
        persist: bool,
        f: impl FnOnce(&mut AppSettings),
        cx: &mut Context<Self>,
    ) {
        let mut next = cx.global::<AppThemeState>().settings.clone();
        f(&mut next);
        next.clamp();
        sync_kit_theme(&next, cx);
        let tokens = ThemeTokens::from_settings(&next, cx);
        cx.global_mut::<AppThemeState>().set_state(next.clone(), tokens);
        for pane in self.panes.values() {
            pane.read(cx).engine.update_runtime_options(
                next.cursor_shape,
                next.cursor_blink,
                next.scrollback_lines,
                &next.semantic_escape_chars,
            );
        }
        if persist && let Some(path) = default_settings_path() {
            let _ = save_settings(&path, &next);
        }
        cx.notify();
    }

    pub fn set_appearance_mode(&mut self, mode: AppearanceMode, cx: &mut Context<Self>) {
        self.mutate_settings(
            |s| {
                s.appearance_mode = mode;
                let current_pack = theme_pack_by_id(&s.theme_id);
                if current_pack.appearance != mode {
                    s.theme_id = match mode {
                        AppearanceMode::Dark => "obsidian-liquid".to_string(),
                        AppearanceMode::Light => "alabaster-paper".to_string(),
                    };
                }
                s.design_schema_id.clear();
            },
            cx,
        );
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
        self.mutate_settings(|s| *s = defaults.clone(), cx);
        register_keybindings_with_overrides(&defaults.keybinding_overrides, cx);
        self.settings_controls
            .sync_from_settings(&defaults, window, cx);
        self.show_toast("Settings reset to defaults".into(), cx);
    }

    pub fn set_layout_mode(&mut self, mode: LayoutMode, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        self.zen_bar_open = false;
        self.deck_zoomed_tab = None;
        self.mutate_settings(
            |s| {
                s.layout = mode;
                s.design_schema_id.clear();
            },
            cx,
        );
        self.show_toast(format!("Layout · {}", mode.label()), cx);
    }

    pub fn apply_design_schema(
        &mut self,
        schema_id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = DESIGN_SCHEMAS.iter().find(|s| s.id == schema_id) {
            self.mutate_settings(|s| schema.apply_to(s), cx);
            let next = cx.global::<AppThemeState>().settings.clone();
            self.settings_controls.sync_from_settings(&next, window, cx);
            self.show_toast(format!("Preset · {}", schema.name), cx);
        }
    }

    pub fn apply_theme_pack(&mut self, theme_id: &'static str, cx: &mut Context<Self>) {
        let pack = theme_pack_by_id(theme_id);
        self.mutate_settings(
            |s| {
                s.theme_id = pack.id.to_string();
                s.appearance_mode = pack.appearance;
                s.design_schema_id.clear();
            },
            cx,
        );
        self.show_toast(format!("Theme · {}", pack.name), cx);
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
        if !self.omp_live_config.loaded || self.settings_category == SettingsCategory::Agent {
            self.refresh_agent_config_async(cx);
        }

        if let Some((tab_id, existing_id)) = self.workspace.find_settings_pane() {
            self.workspace.select_tab(tab_id);
            self.workspace.focus_pane(existing_id);
            window.focus(&self.focus_handle, cx);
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
            && let Some((old_id, _new_id)) = self.workspace.replace_single_pane_with_settings()
        {
            self.panes.remove(&old_id);
            self.pane_subs.remove(&old_id);
            window.focus(&self.focus_handle, cx);
            self.schedule_session_save(cx);
            cx.notify();
            return;
        }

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
            PaneKind::Settings | PaneKind::Agent { .. } => return,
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
        }
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    fn close_tab_by_id(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.hovered_dock_tab == Some(tab_id) {
            self.hovered_dock_tab = None;
        }
        if self.deck_zoomed_tab == Some(tab_id) {
            self.deck_zoomed_tab = None;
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
        }
        self.collapsed_pane_groups.remove(&tab_id);
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        self.focus_active_pane(window, cx);
        self.schedule_session_save(cx);
        cx.notify();
    }

    fn select_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.select_tab(tab_id) {
            if let Some(pid) = self.workspace.focused_pane_id() {
                self.notifications.mark_pane_read(pid);
            }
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
        if cat == SettingsCategory::Agent {
            self.refresh_agent_config_async(cx);
        }
        cx.notify();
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
        };
        self.resizing_side_panel = Some(ActiveSidePanelResize {
            target,
            start_x,
            start_width,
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

        if let Some(drag) = self.resizing_side_panel {
            let dx = (f32::from(ev.position.x) - drag.start_x) / app_zoom().max(0.5);
            match drag.target {
                SidePanelResizeTarget::Explorer => {
                    self.live_files_width = Some((drag.start_width + dx).clamp(170.0, 420.0));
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
            }
            dirty = true;
        }
        if self.dragging_pane.take().is_some() {
            self.pane_drop_target = None;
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
        self.close_overlays(window, cx);
        match action {
            PaletteAction::SetLayout(mode) => self.set_layout_mode(mode, cx),
            PaletteAction::ApplyDesignSchema(id) => self.apply_design_schema(id, window, cx),
            PaletteAction::ApplyTheme(id) => self.apply_theme_pack(id, cx),
            PaletteAction::OpenFile(path) => self.open_file_in_viewer(path, window, cx),
            PaletteAction::SaveFile => {
                if let Some(pid) = self.workspace.focused_pane_id()
                    && let Some(editor) = self.preview_panes.get(&pid).cloned()
                {
                    editor.update(cx, |v, cx| v.save_to_disk(cx));
                }
            }
            PaletteAction::OpenAgent => self.open_omp_agent(window, cx),
            PaletteAction::ToggleAgentInterface => self.toggle_agent_interface(window, cx),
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
                self.settings_category = SettingsCategory::Sessions;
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
        if self.zen_bar_open && ks.key == "escape" {
            self.dismiss_zen_bar(cx);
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
                    "3" => Some(SettingsCategory::Agent),
                    "4" => Some(SettingsCategory::FilesAndViewer),
                    "5" => Some(SettingsCategory::Notifications),
                    "6" => Some(SettingsCategory::Keyboard),
                    "7" => Some(SettingsCategory::Sessions),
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
            PaneKind::Agent { .. } => (IconName::Sparkles, tokens.accent, None),
        };

        let rel_dir = editor_meta.as_ref().and_then(|(r, _, _, _, _)| r.clone());
        let is_dirty = editor_meta.as_ref().is_some_and(|(_, _, d, _, _)| *d);
        let can_edit = editor_meta.as_ref().is_some_and(|(_, _, _, c, _)| *c);
        let is_copied = editor_meta.as_ref().is_some_and(|(_, _, _, _, cp)| *cp);
        let is_editor = editor_meta.is_some();

        div()
            .id(SharedString::from(format!("pane-hdr-{}", pane_id.0)))
            .h(px(if tall_top_row { 38.0 } else { 28.0 }))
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
                    .child(
                        Icon::new(hdr_icon)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(hdr_icon_color),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(if is_focused {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_focused {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .child(pane_title_lbl),
                    )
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
        rounded_cards: bool,
        top_row_traffic_lights: bool,
        is_top_left_leaf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        match node {
            SplitNode::Leaf { pane_id } => {
                let pane_id = *pane_id;
                let kind = self.pane_kind(pane_id);
                let is_file_preview = matches!(kind, PaneKind::FilePreview { .. });
                let is_settings_pane = matches!(kind, PaneKind::Settings);
                let kind_tag = match &kind {
                    PaneKind::Terminal => "term",
                    PaneKind::FilePreview { .. } => "file",
                    PaneKind::Agent { .. } => "agent",
                    PaneKind::Settings => "settings",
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
                    PaneKind::Agent { session_id } => {
                        let cwd = self.pane_cwd(pane_id);
                        self.ensure_agent_spawned(pane_id, cwd, session_id, None, window, cx)
                            .into_any_element()
                    }
                    PaneKind::Settings => {
                        let full_page = pane_count == 1 || is_maximized;
                        render_settings_pane(self, pane_id, full_page, window, cx)
                    }
                };
                let is_focused = focused_pane == Some(pane_id);
                let focus_opacity = spring_f32(
                    ("pane-focus-op", pane_id.0.as_u128() as u64),
                    if is_focused || pane_count <= 1 {
                        1.0
                    } else {
                        tokens.unfocused_pane_opacity
                    },
                    nav_spring(),
                    window,
                    cx,
                )
                .clamp(0.0, 1.0);
                let show_hdr =
                    !is_settings_pane && (pane_count > 1 || is_maximized || is_file_preview);
                let drop_zone = self
                    .pane_drop_target
                    .filter(|(tid, _)| *tid == pane_id)
                    .map(|(_, z)| z);

                let bounds_cell = Rc::new(Cell::new(Bounds::default()));
                let bounds_writer = Rc::clone(&bounds_cell);
                let bounds_reader = Rc::clone(&bounds_cell);

                let radius = if show_chrome && rounded_cards {
                    tokens.pane_radius
                } else {
                    px(0.0)
                };
                let border_color = if is_focused && pane_count > 1 {
                    tokens.border_strong
                } else {
                    tokens.pane_border
                };

                div()
                    .id(SharedString::from(format!("pane-card-{}", pane_id.0)))
                    .relative()
                    .size_full()
                    .rounded(radius)
                    // In Float/Dock full-bleed mode the canvas itself paints `pane_bg`
                    // edge-to-edge; give code editor panes a quiet tint to distinguish them.
                    .when(show_chrome, |d| d.bg(tokens.pane_bg))
                    .when(!show_chrome && is_file_preview, |d| {
                        d.bg(tokens.term_bg.opacity(0.20))
                    })
                    .when(show_chrome && rounded_cards, |d| {
                        d.border_1().border_color(border_color)
                    })
                    .when(focus_opacity < 0.999, |d| d.opacity(focus_opacity))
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
                            if is_file_preview {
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
                            .opacity((0.35 + 0.65 * kind_t).clamp(0.0, 1.0))
                            .child(view_el),
                    )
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
                    rounded_cards,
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
                    rounded_cards,
                    top_row_traffic_lights && axis == SplitAxis::Horizontal,
                    false,
                    window,
                    cx,
                );
                let split_map = Rc::clone(&self.split_bounds);
                let is_resizing = self.resizing_split.is_some_and(|r| r.split_id == split_id);
                let border_strong = tokens.border_strong;
                let border_subtle = tokens.border_subtle;
                let seamless_div = !show_chrome || !rounded_cards;
                let split_gap = tokens.pane_margin.max(px(2.0));

                let divider = match axis {
                    SplitAxis::Horizontal => div()
                        .id(SharedString::from(format!("split-div-{}", split_id.0)))
                        .w(if seamless_div { px(1.0) } else { split_gap })
                        .h_full()
                        .flex_none()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .group("split-h")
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
                                .group_hover("split-h", move |s| s.bg(border_strong)),
                        ),
                    SplitAxis::Vertical => div()
                        .id(SharedString::from(format!("split-div-{}", split_id.0)))
                        .h(if seamless_div { px(1.0) } else { split_gap })
                        .w_full()
                        .flex_none()
                        .cursor(CursorStyle::ResizeUpDown)
                        .group("split-v")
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
                                .group_hover("split-v", move |s| s.bg(border_strong)),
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
                    .child(divider)
                    .child(
                        div()
                            .min_w_0()
                            .min_h_0()
                            .style_flex_grow(1.0 - ratio)
                            .child(second_el),
                    )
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
        let rounded_cards = cx.global::<AppThemeState>().settings.rounded_panes;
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
                rounded_cards,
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
            rounded_cards,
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
            return !matches!(tab.panes.get(&max_id).map(|p| &p.kind), Some(PaneKind::Settings));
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

    fn render_rail_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let is_dark = matches!(
            cx.global::<AppThemeState>().settings.appearance_mode,
            term_core::AppearanceMode::Dark
        );
        let card_fill = if is_dark {
            gpui_kit::Hsla::white().opacity(0.115)
        } else {
            gpui_kit::Hsla::white().opacity(0.68)
        };
        let card_rim = if is_dark {
            gpui_kit::Hsla::white().opacity(0.11)
        } else {
            gpui_kit::Hsla::black().opacity(0.08)
        };
        let badge_bg = if is_dark {
            gpui_kit::Hsla::black().opacity(0.45)
        } else {
            gpui_kit::Hsla::black().opacity(0.08)
        };

        let rail_w = spring_f32(
            "rail-sidebar-w",
            if self.files_open { 52.0 } else { 220.0 },
            panel_spring(false),
            window,
            cx,
        );
        let compact_rail = rail_w < 130.0;

        let kt = cx.theme().clone();
        let accent = tokens.accent;
        let build_rail_tab_row = |tab_idx: usize, tab: &TerminalTab, cx: &mut Context<Self>| -> AnyElement {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) = self.notifications.unread_for_tab(tid, &pane_ids);
                let multi = pane_ids.len() > 1;
                let expanded = multi && !self.collapsed_pane_groups.contains(&tid);
                let drag_label: SharedString = tab.display_title().into();
                let subtitle = tab.subtitle();
                let shortcut_hint = (tab_idx < 9).then(|| format!("⌘{}", tab_idx + 1));

                let mut items = vec![
                    div()
                        .id(SharedString::from(format!("rail-tab-{}", tid.0)))
                        .w_full()
                        .h(px(if selected { 48.0 } else { 42.0 }))
                        .px(px(10.0))
                        .rounded(px(10.0))
                        .when(selected, |d| {
                            d.bg(card_fill)
                                .border_1()
                                .border_color(card_rim)
                                .shadow(rail_card_shadows())
                        })
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(9.0))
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
                        .when_some(tab.color_tag, |d, tag| {
                            d.child(
                                div()
                                    .w(px(7.0))
                                    .h(px(7.0))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(tab_color_hsla(tag)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(
                                    div()
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .flex_none()
                                        .rounded(px(7.0))
                                        .bg(badge_bg)
                                        .border_1()
                                        .border_color(if selected {
                                            card_rim
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::new(IconName::Terminal)
                                                .size(px(13.0))
                                                .text_color(if selected {
                                                    tokens.text
                                                } else {
                                                    tokens.text_muted
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(if selected {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if selected {
                                                    tokens.text
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .truncate()
                                                .child(tab.display_title()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(tokens.text_faint)
                                                .truncate()
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .flex_none()
                                .when(tab_unread > 0, |d| {
                                    let c = kind_color(
                                        tab_unread_kind.unwrap_or(NotificationKind::Info),
                                        &kt,
                                        &tokens,
                                    );
                                    d.child(
                                        div()
                                            .px(px(5.5))
                                            .h(px(16.0))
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
                                .when_some(shortcut_hint, |d, sc| {
                                    d.child(
                                        div()
                                            .font_family(tokens.ui_sans.clone())
                                            .text_size(px(11.0))
                                            .text_color(tokens.text_faint.opacity(0.75))
                                            .child(sc),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("rail-cls-{}", tid.0)))
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .rounded(px(5.0))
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
                                                .size(px(10.5))
                                                .text_color(tokens.text_faint),
                                        ),
                                ),
                        )
                        .into_any_element(),
                ];

                if expanded {
                    for pid in pane_ids {
                        let p_focused = selected && tab.focused_pane == pid;
                        let p_title: SharedString = self.pane_title(pid).into();
                        items.push(
                            div()
                                .id(SharedString::from(format!("rail-pane-{}", pid.0)))
                                .w_full()
                                .h(px(26.0))
                                .pl(px(45.0))
                                .pr(px(10.0))
                                .rounded(px(7.0))
                                .when(p_focused, |d| d.bg(active_bg.opacity(0.70)))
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
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(if p_focused {
                                            tokens.text
                                        } else {
                                            tokens.text_faint
                                        })
                                        .child(p_title),
                                )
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
            for (_, t) in &group_tabs {
                let pids = t.root.pane_ids();
                let (u, k) = self.notifications.unread_for_tab(t.id, &pids);
                group_unread += u;
                if group_kind.is_none() && k.is_some() {
                    group_kind = k;
                }
            }
            let gn_toggle = group_name.clone();
            let gn_drop = group_name.clone();
            let gn_new = group_name.clone();
            let mut section = div()
                .mt(px(8.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .id(SharedString::from(format!("rail-grp-hdr-{g_idx}")))
                        .w_full()
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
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
                                    Icon::new(if collapsed {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(px(11.0))
                                    .flex_none()
                                    .text_color(tokens.text_faint),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text_muted)
                                        .truncate()
                                        .child(group_name.clone()),
                                )
                                .when(collapsed && group_unread > 0, |d| {
                                    let c = kind_color(
                                        group_kind.unwrap_or(NotificationKind::Info),
                                        &kt,
                                        &tokens,
                                    );
                                    d.child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(c),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rail-grp-add-{g_idx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .flex_none()
                                .rounded(px(5.0))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("New tab in group").build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.new_tab_in_group(gn_new.clone(), window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::Plus)
                                        .size(px(11.5))
                                        .text_color(tokens.text_faint),
                                ),
                        ),
                );

            if !collapsed {
                let mut child_rows = Vec::with_capacity(group_tabs.len());
                for (tab_idx, tab) in group_tabs {
                    child_rows.push(build_rail_tab_row(tab_idx, tab, cx));
                }
                section = section.child(
                    div()
                        .ml(px(6.0))
                        .pl(px(8.0))
                        .border_l_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .children(child_rows),
                );
            }
            tab_rows.push(section.into_any_element());
        }

        let rail_action = |id: &'static str,
                           icon: IconName,
                           label: &'static str,
                           shortcut: &'static str,
                           active: bool,
                           on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .when(active, |d| d.bg(active_bg))
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            Icon::new(icon)
                                .size(px(14.0))
                                .text_color(if active {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                })
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint.opacity(0.70))
                        .child(shortcut),
                )
        };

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
                .when(active, |d| {
                    d.bg(card_fill)
                        .border_1()
                        .border_color(card_rim)
                        .shadow(rail_card_shadows())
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

        let compact_tab_icons: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let tip: SharedString = tab.display_title().into();
                div()
                    .id(SharedString::from(format!("rail-ico-tab-{}", tid.0)))
                    .relative()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .when(selected, |d| {
                        d.bg(card_fill)
                            .border_1()
                            .border_color(card_rim)
                            .shadow(rail_card_shadows())
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(
                        Icon::new(IconName::Terminal)
                            .size(px(14.0))
                            .text_color(if selected {
                                tokens.text
                            } else {
                                tokens.text_muted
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
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .w(px(6.5))
                                .h(px(6.5))
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let rail_header_btn = |id: &'static str,
                               icon: IconName,
                               tip: &'static str,
                               active: bool,
                               on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
            div()
                .id(id)
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.5))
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
                .child(Icon::new(icon).size(px(13.5)).text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
        };

        let rail_header = if compact_rail {
            self.window_drag_zone("rail-title-drag")
                .h(px(46.0))
                .flex_none()
                .into_any_element()
        } else {
            div()
                .h(px(38.0))
                .mb(px(6.0))
                .w_full()
                .flex_none()
                .pr(px(10.0))
                .flex()
                .items_center()
                .child(
                    self.window_drag_zone("rail-title-drag")
                        .flex_1()
                        .h_full(),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(rail_header_btn(
                            "rail-top-files-btn",
                            IconName::PanelLeft,
                            "Files (⌃⌘E)",
                            self.files_open,
                            Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                        ))
                        .child(self.notif_trigger_btn(
                            "rail-top-notif-btn",
                            26.0,
                            6.5,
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
                )
                .into_any_element()
        };

        let rail = div()
            .relative()
            .w(px(rail_w))
            .h_full()
            .flex_none()
            .overflow_hidden()
            .bg(tokens.rail_bg)
            .border_r_1()
            .border_color(if is_dark {
                gpui_kit::Hsla::white().opacity(0.08)
            } else {
                gpui_kit::Hsla::black().opacity(0.09)
            })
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
                    .child(self.notif_trigger_btn("rail-ico-notif-btn", 32.0, 8.0, &tokens, cx))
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
                    .w(px(220.0))
                    .px(px(10.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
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
                    .child(
                        div()
                            .mt(px(8.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(rail_action(
                                "rail-new-tab-btn",
                                IconName::Plus,
                                "New tab",
                                "⌘T",
                                false,
                                Box::new(|this, w, cx| this.new_tab(w, cx)),
                            )),
                    )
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
            });

        let rounded_panes = cx.global::<AppThemeState>().settings.rounded_panes;
        let files_sidebar = self.render_files_sidebar(38.0, rounded_panes, window, cx);
        let stage = self.render_terminal_stage(true, false, window, cx);

        div()
            .size_full()
            .flex()
            .flex_row()
            .child(rail)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(rounded_panes, |d| d.p(tokens.pane_margin))
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(div().flex_1().min_w_0().h_full().child(stage))
                    // Soft right-edge-only seam shadow onto the stage (never bleeds behind translucent Rail).
                    .when(!rounded_panes, |d| {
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
                    }),
            )
            .into_any_element()
    }

    // ── Layout 2: Float (floating top macOS glass island pill) ───────────

    fn render_float_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_float_pill_layout(window, cx)
    }

    // ── Layout 3: Studio (unified top tab bar + inset rounded cards) ─────

    fn render_studio_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;

        let kt = cx.theme().clone();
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
                div()
                    .id(SharedString::from(format!("studio-tab-{}", tid.0)))
                    .h(px(26.0))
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
                    .child(
                        div()
                            .text_size(px(12.0))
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

        let top_bar = div()
            .h(px(38.0))
            .pl(px(78.0))
            .pr(px(10.0))
            .flex_none()
            .bg(tokens.rail_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().flex().items_center().gap(px(3.0)).children(tabs))
            .child(self.icon_pill_btn(
                "studio-new-tab-btn",
                IconName::Plus,
                "New tab (⌘T)",
                false,
                &tokens,
                cx.listener(|this, _, window, cx| this.new_tab(window, cx)),
            ))
            .child(self.window_drag_zone("studio-bar-drag").flex_1().h_full())
            .child(
                div()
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

        let rounded_panes = cx.global::<AppThemeState>().settings.rounded_panes;
        let files_sidebar = self.render_files_sidebar(0.0, rounded_panes, window, cx);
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
                    .when(rounded_panes, |d| d.p(tokens.pane_margin))
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(div().flex_1().min_w_0().h_full().child(stage)),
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
                let (tab_icon, tab_icon_color) = tab
                    .panes
                    .get(&tab.focused_pane)
                    .map(|p| match &p.kind {
                        PaneKind::FilePreview { path } => {
                            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                            language_icon_and_color(name, &tokens)
                        }
                        PaneKind::Terminal => (
                            IconName::Terminal,
                            if selected {
                                tokens.text
                            } else {
                                tokens.text_muted
                            },
                        ),
                        PaneKind::Settings => (IconName::Settings, tokens.accent),
                        PaneKind::Agent { .. } => (IconName::Sparkles, tokens.accent),
                    })
                    .unwrap_or((IconName::Terminal, tokens.text_muted));

                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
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
                    .relative()
                    .h(px(34.0))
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
                    .child(
                        Icon::new(tab_icon)
                            .size(px(13.5))
                            .flex_none()
                            .text_color(tab.color_tag.map(tab_color_hsla).unwrap_or(tab_icon_color)),
                    )
                    .child(
                        div()
                            .max_w(px(160.0))
                            .truncate()
                            .text_size(px(12.0))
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

        let taskbar = div()
            .id("win-taskbar")
            .w_full()
            .h(px(46.0))
            .px(px(10.0))
            .flex_none()
            .bg(tokens.taskbar_bg)
            .border_t_1()
            .border_color(tokens.taskbar_border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            // Clean left spacer so taskbar tabs remain centered.
            .child(div().flex_1().min_w_0())
            // Center strip: Windows 11 centered app tabs + expanding `+`
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .children(task_tabs)
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(18.0))
                            .mx(px(4.0))
                            .bg(tokens.border_subtle),
                    )
                    .child(plus_button),
            )
            // Right system tray: clean Explorer, Search, and Settings buttons.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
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
        let files_w = self
            .live_files_width
            .unwrap_or(settings.files_panel_width);
        let dock_header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let files_sidebar = self.render_files_sidebar(38.0, false, window, cx);
        let stage = self.render_terminal_stage(false, dock_header_traffic_lights, window, cx);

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
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(tokens.pane_bg)
                            .child(
                                div()
                                    .size_full()
                                    .pt(px(stage_top_pad))
                                    .child(stage),
                            ),
                    )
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
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;

        let kt = cx.theme().clone();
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
                div()
                    .id(SharedString::from(format!("float-tab-{}", tid.0)))
                    .h(px(28.0))
                    .px(px(11.0))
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
                    .child(
                        Icon::new(IconName::Terminal)
                            .size(px(12.0))
                            .text_color(tab.color_tag.map(tab_color_hsla).unwrap_or(if selected {
                                tokens.text
                            } else {
                                tokens.text_faint
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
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
                                .w(px(6.5))
                                .h(px(6.5))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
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

        // Fixed, non-movable floating glass pill at the top.
        let pill_bar = div()
            .id("float-fixed-bar")
            .h(px(40.0))
            .px(px(6.0))
            .rounded_full()
            .bg(tokens.pill_bg)
            .border_1()
            .border_color(tokens.pill_border)
            .shadow(floating_shadows())
            .flex()
            .items_center()
            .gap(px(3.0))
            .children(tab_chips)
            .child(div().w(px(1.0)).h(px(16.0)).mx(px(3.0)).bg(tokens.border_subtle))
            .child(plus_button)
            .child(self.icon_pill_btn(
                "float-agent-btn",
                IconName::Sparkles,
                "Open OMP Agent (⇧⌘A · ACP/CLI)",
                self.workspace
                    .focused_pane_id()
                    .is_some_and(|p| matches!(self.pane_kind(p), PaneKind::Agent { .. })),
                &tokens,
                cx.listener(|this, _, window, cx| this.open_omp_agent(window, cx)),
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
        let stage_top_pad = 54.0;
        let explorer_top = if has_headers { 54.0 } else { 38.0 };
        let files_sidebar = self.render_files_sidebar(explorer_top, false, window, cx);
        let stage = self.render_terminal_stage(false, false, window, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .when_some(files_sidebar, |d, el| d.child(el))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(tokens.pane_bg)
                    .child(div().size_full().pt(px(stage_top_pad)).child(stage)),
            )
            .child(
                self.window_drag_zone("float-top-drag")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(48.0)),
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

    // ── Zen Top-Edge Hover Ribbon State ──────────────────────────────────

    fn set_zen_trigger_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.zen_hovering_trigger = hovered;
        if hovered {
            self._zen_bar_task = None;
            if !self.zen_bar_open {
                self.zen_bar_open = true;
                cx.notify();
            }
        } else {
            self.schedule_zen_bar_close(cx);
        }
    }

    fn set_zen_bar_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.zen_hovering_bar = hovered;
        if hovered {
            self._zen_bar_task = None;
        } else {
            self.schedule_zen_bar_close(cx);
        }
    }

    fn schedule_zen_bar_close(&mut self, cx: &mut Context<Self>) {
        self._zen_bar_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |v, cx| {
                if !v.zen_hovering_trigger && !v.zen_hovering_bar && v.zen_bar_open {
                    v.zen_bar_open = false;
                    cx.notify();
                }
            });
        }));
    }

    fn dismiss_zen_bar(&mut self, cx: &mut Context<Self>) {
        self.zen_bar_open = false;
        self.zen_hovering_trigger = false;
        self.zen_hovering_bar = false;
        self._zen_bar_task = None;
        cx.notify();
    }

    // ── Layout 5: Zen (Zero-chrome pure canvas + spring top-edge ribbon) ─

    fn render_zen_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let total_unread = self.notifications.unread_count();
        let unread_color = self
            .notifications
            .highest_unread_kind()
            .map(|k| kind_color(k, &kt, &tokens))
            .unwrap_or(tokens.accent);

        let ribbon_t = spring_f32(
            "zen-ribbon-t",
            if self.zen_bar_open { 1.0 } else { 0.0 },
            tray_spring(),
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let show_ribbon = self.zen_bar_open || ribbon_t > 0.02;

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
                div()
                    .id(SharedString::from(format!("zen-tab-{}", tid.0)))
                    .h(px(26.0))
                    .px(px(10.0))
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
                    .when_some(tab.color_tag, |d, tag| {
                        d.child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_none()
                                .rounded_full()
                                .bg(tab_color_hsla(tag)),
                        )
                    })
                    .child(
                        div()
                            .max_w(px(140.0))
                            .truncate()
                            .text_size(px(12.0))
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
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_none()
                                .rounded_full()
                                .bg(c),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let has_headers = self.active_tab_has_pane_headers();
        let header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let files_sidebar = self.render_files_sidebar(38.0, false, window, cx);
        let stage = self.render_terminal_stage(false, header_traffic_lights, window, cx);

        div()
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .when_some(files_sidebar, |d, el| d.child(el))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(tokens.pane_bg)
                    .child(div().size_full().pt(px(stage_top_pad)).child(stage)),
            )
            // Transparent top titlebar drag zone + invisible 18px hover band that springs the ribbon down
            .child(
                self.window_drag_zone("zen-top-drag")
                    .absolute()
                    .top_0()
                    .left(px(76.0))
                    .right_0()
                    .h(px(18.0))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_zen_trigger_hover(*hovered, cx);
                    })),
            )
            // Whisper corner status indicator when ribbon is hidden (shows unread dot or subtle peek pill)
            .when(!show_ribbon && total_unread > 0, |d| {
                d.child(
                    div()
                        .id("zen-whisper-alert")
                        .absolute()
                        .top(px(10.0))
                        .right(px(12.0))
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded_full()
                        .bg(tokens.pill_bg)
                        .border_1()
                        .border_color(unread_color.opacity(0.45))
                        .shadow(floating_shadows())
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .tooltip(|w, cx| Tooltip::new("Unread agent alerts (⇧⌘N)").build(w, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_notifications(window, cx);
                        }))
                        .child(
                            div()
                                .w(px(6.5))
                                .h(px(6.5))
                                .rounded_full()
                                .bg(unread_color),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(unread_color)
                                .child(format!("{total_unread}")),
                        ),
                )
            })
            // Spring-animated floating glass ribbon on top-edge hover
            .when(show_ribbon, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-44.0 + ribbon_t * 52.0))
                        .left_0()
                        .right_0()
                        .opacity(ribbon_t)
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("zen-hover-ribbon")
                                .h(px(36.0))
                                .px(px(6.0))
                                .rounded_full()
                                .bg(tokens.pill_bg)
                                .border_1()
                                .border_color(tokens.pill_border)
                                .shadow(floating_shadows())
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    this.set_zen_bar_hover(*hovered, cx);
                                }))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .children(tab_chips)
                                .child(self.icon_pill_btn(
                                    "zen-new-tab-btn",
                                    IconName::Plus,
                                    "New tab (⌘T)",
                                    false,
                                    &tokens,
                                    cx.listener(|this, _, window, cx| this.new_tab(window, cx)),
                                ))
                                .child(
                                    div()
                                        .w(px(1.0))
                                        .h(px(15.0))
                                        .mx(px(3.0))
                                        .bg(tokens.border_subtle),
                                )
                                .child(self.icon_pill_btn(
                                    "zen-files-btn",
                                    IconName::PanelLeft,
                                    "Toggle Files (⌃⌘E)",
                                    self.files_open,
                                    &tokens,
                                    cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
                                ))
                                .child(self.notif_trigger_btn(
                                    "zen-notif-btn",
                                    24.0,
                                    12.0,
                                    &tokens,
                                    cx,
                                ))
                                .child(self.icon_pill_btn(
                                    "zen-settings-btn",
                                    IconName::Settings,
                                    "Settings (⌘,)",
                                    self.is_settings_open(),
                                    &tokens,
                                    cx.listener(|this, _, window, cx| {
                                        this.toggle_settings(window, cx)
                                    }),
                                )),
                        ),
                )
            })
            .into_any_element()
    }

    // ── Layout 6: Deck (Live multi-workspace bento grid for agents) ──────

    fn render_deck_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let tabs_snapshot = self.workspace.tabs.clone();
        let tab_count = tabs_snapshot.len();

        let zoomed_tab = self
            .deck_zoomed_tab
            .and_then(|zid| tabs_snapshot.iter().find(|t| t.id == zid).cloned());
        let is_zoomed = zoomed_tab.is_some();

        let top_bar = div()
            .h(px(36.0))
            .pl(px(78.0))
            .pr(px(10.0))
            .flex_none()
            .bg(tokens.rail_bg)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(if let Some(zt) = &zoomed_tab {
                let ztitle = zt.display_title();
                div()
                    .id("deck-unzoom-btn")
                    .h(px(24.0))
                    .px(px(9.0))
                    .rounded(px(6.0))
                    .bg(tokens.active_bg)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.deck_zoomed_tab = None;
                        cx.notify();
                    }))
                    .child(
                        Icon::new(IconName::LayoutGrid)
                            .size(px(12.0))
                            .text_color(tokens.accent),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child(format!("Back to Deck · {ztitle}")),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(IconName::LayoutGrid)
                            .size(px(13.0))
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Deck"),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .h(px(18.0))
                            .rounded_full()
                            .bg(tokens.hover_bg)
                            .flex()
                            .items_center()
                            .text_size(px(10.5))
                            .text_color(tokens.text_muted)
                            .child(format!(
                                "{tab_count} {}",
                                if tab_count == 1 { "workspace" } else { "workspaces" }
                            )),
                    )
                    .into_any_element()
            })
            .child(self.icon_pill_btn(
                "deck-new-tab-btn",
                IconName::Plus,
                "New workspace tile (⌘T)",
                false,
                &tokens,
                cx.listener(|this, _, window, cx| {
                    this.deck_zoomed_tab = None;
                    this.new_tab(window, cx);
                }),
            ))
            .child(self.window_drag_zone("deck-bar-drag").flex_1().h_full())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(self.icon_pill_btn(
                        "deck-files-btn",
                        IconName::PanelLeft,
                        "Toggle Files & viewer (⌃⌘E)",
                        self.files_open,
                        &tokens,
                        cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(self.notif_trigger_btn("deck-notif-btn", 24.0, 6.0, &tokens, cx))
                    .child(self.icon_pill_btn(
                        "deck-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.is_settings_open(),
                        &tokens,
                        cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
                    )),
            );

        let deck_body: AnyElement = if let Some(zt) = zoomed_tab {
            let is_active = zt.id == active_tab_id;
            self.render_tab_stage(&zt, is_active, true, false, window, cx)
        } else if tab_count <= 1 {
            self.render_terminal_stage(true, false, window, cx)
        } else {
            let cols = if tab_count <= 4 { 2 } else { 3 };
            let scrollable = tab_count > 6;
            let mut rows: Vec<AnyElement> = Vec::new();
            for (row_idx, chunk) in tabs_snapshot.chunks(cols).enumerate() {
                let mut tile_els: Vec<AnyElement> = Vec::new();
                for tab in chunk {
                    let tid = tab.id;
                    let is_active = tid == active_tab_id;
                    let pane_ids = tab.root.pane_ids();
                    let (tab_unread, tab_unread_kind) =
                        self.notifications.unread_for_tab(tid, &pane_ids);
                    let title: SharedString = tab.display_title().into();
                    let subtitle: SharedString = tab.subtitle().into();
                    let is_agent = tab
                        .panes
                        .get(&tab.focused_pane)
                        .and_then(|p| p.title.as_deref())
                        .and_then(|t| detect_agent_name(t, None))
                        .is_some();
                    let inner_stage = self.render_tab_stage(tab, is_active, false, false, window, cx);

                    let tile_header = div()
                        .id(SharedString::from(format!("deck-tile-hdr-{}", tid.0)))
                        .h(px(30.0))
                        .px(px(10.0))
                        .flex_none()
                        .bg(tokens.pane_header_bg)
                        .border_b_1()
                        .border_color(tokens.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &gpui_kit::MouseDownEvent, _, cx| {
                                this.open_tab_context_menu(tid, ev.position, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, click: &gpui_kit::ClickEvent, window, cx| {
                            this.select_tab(tid, window, cx);
                            if click.click_count() == 2 {
                                this.deck_zoomed_tab = Some(tid);
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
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
                                .child(
                                    Icon::new(if is_agent {
                                        IconName::Bot
                                    } else {
                                        IconName::Terminal
                                    })
                                    .size(px(12.5))
                                    .flex_none()
                                    .text_color(if is_active {
                                        tokens.accent
                                    } else {
                                        tokens.text_muted
                                    }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if is_active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if is_active {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .truncate()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .truncate()
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .flex_none()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .when(tab_unread > 0, |d| {
                                    let c = kind_color(
                                        tab_unread_kind.unwrap_or(NotificationKind::Info),
                                        &kt,
                                        &tokens,
                                    );
                                    d.child(
                                        div()
                                            .px(px(5.5))
                                            .h(px(16.0))
                                            .rounded_full()
                                            .bg(c.opacity(0.18))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c)
                                            .child(format!("{tab_unread}")),
                                    )
                                })
                                .child(self.pane_hdr_btn(
                                    SharedString::from(format!("deck-zoom-{}", tid.0)),
                                    IconName::Maximize2,
                                    "Zoom workspace (⌘⇧↵)",
                                    hover_bg,
                                    tokens.text_muted,
                                    cx.listener(move |this, _, window, cx| {
                                        this.select_tab(tid, window, cx);
                                        this.deck_zoomed_tab = Some(tid);
                                        cx.notify();
                                    }),
                                ))
                                .child(self.pane_hdr_btn(
                                    SharedString::from(format!("deck-cls-{}", tid.0)),
                                    IconName::X,
                                    "Close workspace (⌘⇧W)",
                                    hover_bg,
                                    tokens.text_muted,
                                    cx.listener(move |this, _, window, cx| {
                                        this.close_tab_by_id(tid, window, cx);
                                    }),
                                )),
                        );

                    let border_col = if is_active {
                        tokens.accent.opacity(0.65)
                    } else if tab_unread > 0 {
                        kind_color(
                            tab_unread_kind.unwrap_or(NotificationKind::Info),
                            &kt,
                            &tokens,
                        )
                        .opacity(0.55)
                    } else {
                        tokens.border_subtle
                    };

                    tile_els.push(
                        div()
                            .id(SharedString::from(format!("deck-tile-{}", tid.0)))
                            .style_flex_grow(1.0)
                            .min_w_0()
                            .h_full()
                            .when(scrollable, |d| d.min_h(px(250.0)))
                            .rounded(px(10.0))
                            .overflow_hidden()
                            .bg(tokens.pane_bg)
                            .border_1()
                            .border_color(border_col)
                            .flex()
                            .flex_col()
                            .child(tile_header)
                            .child(div().flex_1().min_h_0().w_full().child(inner_stage))
                            .into_any_element(),
                    );
                }

                rows.push(
                    div()
                        .id(SharedString::from(format!("deck-row-{row_idx}")))
                        .w_full()
                        .when(!scrollable, |d| d.style_flex_grow(1.0).min_h_0())
                        .when(scrollable, |d| d.h(px(270.0)).flex_none())
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .children(tile_els)
                        .into_any_element(),
                );
            }

            let grid = div()
                .id("deck-bento-grid")
                .size_full()
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(rows);
            if scrollable {
                grid.overflow_y_scrollbar().into_any_element()
            } else {
                grid.into_any_element()
            }
        };

        let files_sidebar = self.render_files_sidebar(0.0, false, window, cx);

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
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(div().flex_1().min_w_0().h_full().child(deck_body)),
            )
            .when(is_zoomed, |d| d)
            .into_any_element()
    }

    // ── Layout 7: Focus (Razor-thin 26px tmux-style bottom statusline) ───

    fn render_focus_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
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

        let status_bar = div()
            .id("focus-statusbar")
            .w_full()
            .h(px(26.0))
            .flex_none()
            .bg(tokens.taskbar_bg)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .children(tab_segments)
                    .child(
                        div()
                            .id("focus-new-tab-btn")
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
        let header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let files_sidebar = self.render_files_sidebar(38.0, false, window, cx);
        let stage = self.render_terminal_stage(false, header_traffic_lights, window, cx);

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
                    .flex()
                    .flex_row()
                    .when_some(files_sidebar, |d, el| d.child(el))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .bg(tokens.pane_bg)
                            .child(div().size_full().pt(px(stage_top_pad)).child(stage)),
                    )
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

    // ── Layout 8: Edge (Right-anchored workspace & live-alerts sidebar) ──

    fn render_edge_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let is_dark = matches!(settings.appearance_mode, term_core::AppearanceMode::Dark);
        let active_tab_id = self.workspace.active_tab_id;
        let hover_bg = tokens.hover_bg;
        let active_bg = tokens.active_bg;
        let card_fill = if is_dark {
            gpui_kit::Hsla::white().opacity(0.085)
        } else {
            gpui_kit::Hsla::white().opacity(0.76)
        };
        let card_rim = if is_dark {
            gpui_kit::Hsla::white().opacity(0.11)
        } else {
            gpui_kit::Hsla::black().opacity(0.08)
        };
        let badge_bg = if is_dark {
            gpui_kit::Hsla::white().opacity(0.07)
        } else {
            gpui_kit::Hsla::black().opacity(0.055)
        };

        let tab_rows: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .map(|(tab_idx, tab)| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
                let (tab_unread, tab_unread_kind) =
                    self.notifications.unread_for_tab(tid, &pane_ids);
                let drag_label: SharedString = tab.display_title().into();
                let subtitle = tab.subtitle();
                let shortcut_hint = (tab_idx < 9).then(|| format!("⌘{}", tab_idx + 1));

                div()
                    .id(SharedString::from(format!("edge-tab-{}", tid.0)))
                    .w_full()
                    .h(px(if selected { 46.0 } else { 40.0 }))
                    .px(px(10.0))
                    .rounded(px(9.0))
                    .when(selected, |d| {
                        d.bg(card_fill)
                            .border_1()
                            .border_color(card_rim)
                            .shadow(rail_card_shadows())
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_drag(DraggedTab { tab_id: tid }, move |_, _, _, cx| {
                        cx.new(|_| DraggedTabGhost {
                            label: drag_label.clone(),
                        })
                    })
                    .on_drop::<DraggedTab>(cx.listener(
                        move |this, dragged: &DraggedTab, _, cx| {
                            if dragged.tab_id != tid {
                                this.workspace.reorder_tab(dragged.tab_id, tid);
                                this.schedule_session_save(cx);
                                cx.notify();
                            }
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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .flex_none()
                                    .rounded(px(6.5))
                                    .bg(badge_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::Terminal)
                                            .size(px(12.5))
                                            .text_color(if selected {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(if selected {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(if selected {
                                                tokens.text
                                            } else {
                                                tokens.text_muted
                                            })
                                            .truncate()
                                            .child(tab.display_title()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .truncate()
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_none()
                            .when(tab_unread > 0, |d| {
                                let c = kind_color(
                                    tab_unread_kind.unwrap_or(NotificationKind::Info),
                                    &kt,
                                    &tokens,
                                );
                                d.child(
                                    div()
                                        .px(px(5.5))
                                        .h(px(16.0))
                                        .rounded_full()
                                        .bg(c.opacity(0.18))
                                        .flex()
                                        .items_center()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c)
                                        .child(format!("{tab_unread}")),
                                )
                            })
                            .when_some(shortcut_hint, |d, sc| {
                                d.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint.opacity(0.75))
                                        .child(sc),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("edge-cls-{}", tid.0)))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(5.0))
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
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        // Pinned live Agent Alerts mini-feed at the bottom of the Edge sidebar
        let total_unread = self.notifications.unread_count();
        let dnd = settings.notifications.do_not_disturb;
        let now = now_unix_ms();
        let recent_alerts: Vec<AnyElement> = self
            .notifications
            .items()
            .iter()
            .take(3)
            .map(|n| {
                let nid = n.id;
                let c = kind_color(n.kind, &kt, &tokens);
                let ico = kind_icon(n.kind, n.agent.is_some());
                let unread = !n.read;
                let title: SharedString = n.title.clone().into();
                let rel: SharedString = format_relative_time(n.created_at_ms, now).into();
                div()
                    .id(SharedString::from(format!("edge-alert-{}", nid.0)))
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.5))
                    .rounded(px(7.5))
                    .when(unread, |d| d.bg(c.opacity(if is_dark { 0.12 } else { 0.09 })))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_start()
                    .gap(px(7.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.activate_notification(nid, window, cx);
                    }))
                    .child(
                        Icon::new(ico)
                            .size(px(12.5))
                            .flex_none()
                            .mt(px(1.5))
                            .text_color(c),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(if unread {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(tokens.text)
                                    .truncate()
                                    .child(title),
                            )
                            .when(!n.body.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_muted)
                                        .truncate()
                                        .child(n.body.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .flex_none()
                            .text_color(tokens.text_faint)
                            .child(rel),
                    )
                    .into_any_element()
            })
            .collect();

        let edge_sidebar = div()
            .id("edge-right-sidebar")
            .w(px(228.0))
            .h_full()
            .flex_none()
            .bg(tokens.rail_bg)
            .border_l_1()
            .border_color(if is_dark {
                gpui_kit::Hsla::white().opacity(0.08)
            } else {
                gpui_kit::Hsla::black().opacity(0.09)
            })
            .flex()
            .flex_col()
            // Top utility bar (traffic lights are on the left, so right sidebar starts cleanly at top)
            .child(
                div()
                    .h(px(38.0))
                    .px(px(10.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_muted)
                            .child("Workspaces"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(self.icon_pill_btn(
                                "edge-new-tab-btn",
                                IconName::Plus,
                                "New tab (⌘T)",
                                false,
                                &tokens,
                                cx.listener(|this, _, window, cx| this.new_tab(window, cx)),
                            ))
                            .child(self.icon_pill_btn(
                                "edge-files-btn",
                                IconName::PanelLeft,
                                "Toggle Files (⌃⌘E)",
                                self.files_open,
                                &tokens,
                                cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
                            ))
                            .child(self.icon_pill_btn(
                                "edge-settings-btn",
                                IconName::Settings,
                                "Settings (⌘,)",
                                self.is_settings_open(),
                                &tokens,
                                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
                            )),
                    ),
            )
            // Scrollable workspace tab list
            .child(
                div()
                    .id("edge-tabs-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(tab_rows),
            )
            // Pinned bottom Agent Alerts mini-panel
            .child(
                div()
                    .id("edge-alerts-panel")
                    .flex_none()
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("edge-alerts-hdr")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_notifications(window, cx);
                                    }))
                                    .child(
                                        Icon::new(if dnd {
                                            IconName::BellOff
                                        } else if total_unread > 0 {
                                            IconName::BellDot
                                        } else {
                                            IconName::Bell
                                        })
                                        .size(px(12.0))
                                        .text_color(if total_unread > 0 && !dnd {
                                            self.notifications
                                                .highest_unread_kind()
                                                .map(|k| kind_color(k, &kt, &tokens))
                                                .unwrap_or(tokens.accent)
                                        } else {
                                            tokens.text_muted
                                        }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_muted)
                                            .child(if total_unread > 0 {
                                                format!("Agent Alerts ({total_unread})")
                                            } else {
                                                "Agent Alerts".to_string()
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .id("edge-dnd-btn")
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded(px(5.0))
                                            .when(dnd, |d| d.bg(active_bg))
                                            .when(!dnd, |d| d.hover(move |s| s.bg(hover_bg)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(move |w, cx| {
                                                Tooltip::new(if dnd {
                                                    "Unmute alerts"
                                                } else {
                                                    "Mute alerts (DND)"
                                                })
                                                .build(w, cx)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_do_not_disturb(cx);
                                            }))
                                            .child(
                                                Icon::new(if dnd {
                                                    IconName::BellOff
                                                } else {
                                                    IconName::Bell
                                                })
                                                .size(px(11.0))
                                                .text_color(if dnd {
                                                    kt.warning
                                                } else {
                                                    tokens.text_faint
                                                }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("edge-open-inbox-btn")
                                            .px(px(5.0))
                                            .h(px(20.0))
                                            .rounded(px(5.0))
                                            .hover(move |s| s.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_notifications(window, cx);
                                            }))
                                            .child("All"),
                                    ),
                            ),
                    )
                    .when(recent_alerts.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(6.0))
                                .py(px(4.0))
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child("No active alerts · OSC & hooks ready"),
                        )
                    })
                    .when(!recent_alerts.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .children(recent_alerts),
                        )
                    }),
            );

        let has_headers = self.active_tab_has_pane_headers();
        let header_traffic_lights = !self.files_open && has_headers;
        let stage_top_pad = if self.files_open || has_headers {
            0.0
        } else {
            32.0
        };
        let rounded_panes = cx.global::<AppThemeState>().settings.rounded_panes;
        let files_sidebar = self.render_files_sidebar(38.0, rounded_panes, window, cx);
        let stage = self.render_terminal_stage(rounded_panes, header_traffic_lights, window, cx);

        div()
            .size_full()
            .flex()
            .flex_row()
            .when_some(files_sidebar, |d, el| d.child(el))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(tokens.pane_bg)
                    .child(div().size_full().pt(px(stage_top_pad)).child(stage))
                    .when(!has_headers, |d| {
                        d.child(
                            self.window_drag_zone("edge-top-drag")
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(32.0)),
                        )
                    }),
            )
            .child(edge_sidebar)
            .into_any_element()
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = cx.global::<AppThemeState>().settings.clone();
        if self.last_window_material != settings.window_material {
            self.last_window_material = settings.window_material;
            window.set_background_appearance(window_background_for_material(
                settings.window_material,
            ));
        }
        let tokens = cx.global::<AppThemeState>().tokens.clone();

        let body = match settings.layout {
            LayoutMode::Rail => self.render_rail_layout(window, cx),
            LayoutMode::Float => self.render_float_layout(window, cx),
            LayoutMode::Studio => self.render_studio_layout(window, cx),
            LayoutMode::Dock => self.render_dock_layout(window, cx),
            LayoutMode::Zen => self.render_zen_layout(window, cx),
            LayoutMode::Deck => self.render_deck_layout(window, cx),
            LayoutMode::Focus => self.render_focus_layout(window, cx),
            LayoutMode::Edge => self.render_edge_layout(window, cx),
        };

        let palette_overlay =
            render_command_palette(self, self.overlay == ActiveOverlay::CommandPalette, window, cx);
        let notif_center_overlay = render_notification_center(
            self,
            self.overlay == ActiveOverlay::Notifications,
            window,
            cx,
        );
        let notif_toasts = if matches!(
            self.overlay,
            ActiveOverlay::Notifications | ActiveOverlay::CommandPalette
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
            .bg(tokens.window_bg)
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
                let in_deck = cx.global::<AppThemeState>().settings.layout == LayoutMode::Deck;
                let single_pane = this
                    .workspace
                    .active_tab()
                    .is_some_and(|t| t.root.pane_count() <= 1);
                if in_deck && single_pane && this.workspace.tabs.len() > 1 {
                    let tid = this.workspace.active_tab_id;
                    this.deck_zoomed_tab = if this.deck_zoomed_tab == Some(tid) {
                        None
                    } else {
                        Some(tid)
                    };
                } else {
                    this.workspace.toggle_maximize_focused();
                }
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
            .on_action(
                cx.listener(|this, _: &ToggleFilesPanel, _, cx| this.toggle_files_panel(cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleCommandPalette, w, cx| this.toggle_palette(w, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenAgent, w, cx| this.open_omp_agent(w, cx)))
            .on_action(
                cx.listener(|this, _: &ToggleAgentInterface, w, cx| {
                    this.toggle_agent_interface(w, cx)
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
                this.settings_category = SettingsCategory::Sessions;
                this.open_settings_pane(w, cx);
                this.check_for_updates(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFind, w, cx| {
                if let Some(pid) = this.workspace.focused_pane_id() {
                    if let Some(pane) = this.panes.get(&pid).cloned() {
                        pane.update(cx, |p, cx| p.toggle_find(cx));
                    } else if let Some(ed) = this.preview_panes.get(&pid).cloned() {
                        ed.update(cx, |e, cx| e.open_search(w, cx));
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
                this.mutate_settings(|s| s.font_size += 1.0, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, w, cx| {
                this.mutate_settings(|s| s.font_size -= 1.0, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
            }))
            .on_action(cx.listener(|this, _: &ResetZoom, w, cx| {
                this.mutate_settings(|s| s.font_size = 13.0, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, w, cx);
            }))
            .capture_key_down(cx.listener(Self::capture_palette_key_down))
            .on_key_down(cx.listener(Self::handle_shell_key_down))
            .on_mouse_move(cx.listener(Self::handle_root_mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_mouse_resizes(cx)),
            )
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
                            .right(px(if settings.layout == LayoutMode::Edge {
                                244.0
                            } else {
                                16.0
                            }))
                            .px(px(12.0))
                            .h(px(30.0))
                            .rounded_full()
                            .bg(tokens.pill_bg)
                            .border_1()
                            .border_color(accent.opacity(0.60))
                            .shadow(floating_shadows())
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
                        .right(px(if settings.layout == LayoutMode::Edge {
                            244.0
                        } else {
                            16.0
                        }))
                        .opacity(t)
                        .px(px(11.0))
                        .h(px(28.0))
                        .rounded_full()
                        .bg(tokens.pill_bg)
                        .border_1()
                        .border_color(tokens.pill_border)
                        .shadow(floating_shadows())
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(msg),
                )
            })
            .when_some(palette_overlay, |d, el| d.child(el))
            .when_some(notif_center_overlay, |d, el| d.child(el))
            .when_some(notif_toasts, |d, el| d.child(el))
            .when_some(pane_menu_overlay, |d, el| d.child(el))
            .when_some(tab_menu_overlay, |d, el| d.child(el))
            .when_some(rename_overlay, |d, el| d.child(el))
    }
}
