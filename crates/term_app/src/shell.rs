use crate::actions::{
    ClearTerminal, ClosePane, CloseTab, CycleLayout, FocusPaneDown, FocusPaneLeft, FocusPaneRight,
    FocusPaneUp, MovePaneDown, MovePaneLeft, MovePaneRight, MovePaneUp, NewTab, NextTab, PrevTab,
    RebalancePanes, ResetZoom, SaveFile, SelectTab1, SelectTab2, SelectTab3, SelectTab4, SelectTab5,
    SelectTab6, SelectTab7, SelectTab8, SelectTab9, SplitDown, SplitRight, ToggleCommandPalette,
    CheckForUpdates, ToggleFilesPanel, ToggleFind, ToggleMaximizePane, ToggleSettings, ZoomIn,
    ZoomOut,
};
use crate::command_palette::{
    CommandPaletteState, PaletteAction, PaletteFilter, build_palette_items,
    render_command_palette, visual_index_for_selection,
};
use crate::file_preview_pane::{FilePreviewEvent, FilePreviewPaneView, language_icon_and_color};
use crate::files_panel::{
    FilesAndViewerState, SidePanelResizeTarget, render_file_explorer_panel,
};
use crate::motion::{panel_spring, spring_f32, tray_spring};
use crate::settings_view::{
    SettingsCategory, SettingsControls, ThemeFilter, render_settings_modal,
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
    MouseButton, MouseMoveEvent, ParentElement, Pixels, Render, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowControlArea,
    canvas, div, relative,
};
use term_core::{
    AppSettings, CURRENT_VERSION, CloseOnExit, Direction, LayoutMode, MAX_SPLIT_RATIO,
    MIN_SPLIT_RATIO, PaneDropZone, PaneId, PaneKind, ReleaseInfo, SplitAxis, SplitId, SplitNode,
    TabId, WorkspaceState, check_for_update, default_settings_path, download_and_install_update,
    save_settings, schedule_relaunch,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveOverlay {
    None,
    Settings,
    CommandPalette,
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
    hovered_dock_tab: Option<TabId>,
    /// Dock `+` long-hover launcher tray state (quick click = new tab, long hover = more views/settings).
    dock_plus_menu_open: bool,
    dock_plus_hovering_btn: bool,
    dock_plus_hovering_tray: bool,
    _dock_plus_task: Option<Task<()>>,
    layout_toast: Option<(String, Instant)>,
    overlay: ActiveOverlay,
    pub command_palette: CommandPaletteState,
    pub recently_closed: Vec<RecentlyClosedItem>,
    pub settings_category: SettingsCategory,
    pub settings_theme_filter: ThemeFilter,
    pub settings_search_query: String,
    pub settings_preview_peek: bool,
    pub settings_controls: SettingsControls,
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
        let workspace = WorkspaceState::new(initial_cwd.clone());
        let files = FilesAndViewerState::new(initial_cwd, settings.show_hidden_files);
        let settings_controls = SettingsControls::new(&settings, window, cx);
        let command_palette = CommandPaletteState::new(window, cx);
        let focus_handle = cx.focus_handle();

        let mut view = Self {
            workspace,
            panes: HashMap::new(),
            pane_subs: HashMap::new(),
            preview_panes: HashMap::new(),
            preview_subs: HashMap::new(),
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
            hovered_dock_tab: None,
            dock_plus_menu_open: false,
            dock_plus_hovering_btn: false,
            dock_plus_hovering_tray: false,
            _dock_plus_task: None,
            layout_toast: None,
            overlay: ActiveOverlay::None,
            command_palette,
            recently_closed: Vec::new(),
            settings_category: SettingsCategory::Appearance,
            settings_theme_filter: ThemeFilter::All,
            settings_search_query: String::new(),
            settings_preview_peek: false,
            settings_controls,
            update_state: UpdateState::Idle,
            _update_task: None,
            focus_handle,
            last_window_material: settings.window_material,
            _toast_task: None,
        };

        if let Some(pid) = view.workspace.focused_pane_id() {
            view.ensure_pane_spawned(pid, window, cx);
            view.focus_active_pane(window, cx);
        }
        if settings.auto_check_updates {
            view.schedule_startup_update_check(cx);
        }
        view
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

    fn pane_kind(&self, pane_id: PaneId) -> PaneKind {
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
        let sub = cx.subscribe(&entity, |this, _, ev: &FilePreviewEvent, cx| match ev {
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
        });
        self.preview_subs.insert(pane_id, sub);
        self.preview_panes.insert(pane_id, entity.clone());
        entity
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
        let entity = cx.new(|cx| TerminalPaneView::new(pane_id, cwd, window, cx));
        let sub = cx.subscribe_in(&entity, window, Self::on_terminal_event);
        self.pane_subs.insert(pane_id, sub);
        self.panes.insert(pane_id, entity.clone());
        entity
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
                if self.workspace.focus_pane(pane_id) {
                    self.sync_files_root_to_active_pane(cx);
                    cx.notify();
                }
            }
            TerminalPaneEvent::CwdChanged { pane_id, cwd } => {
                self.workspace.update_pane_cwd(pane_id, cwd);
                if self.workspace.focused_pane_id() == Some(pane_id) {
                    self.sync_files_root_to_active_pane(cx);
                }
                cx.notify();
            }
            TerminalPaneEvent::TitleChanged { pane_id, title } => {
                self.workspace.update_pane_title(pane_id, title);
                cx.notify();
            }
            TerminalPaneEvent::Exited { pane_id, exit_code } => {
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
        }
    }

    fn focus_active_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pid) = self.workspace.focused_pane_id() {
            if let Some(pane) = self.panes.get(&pid) {
                let handle = pane.read(cx).focus_handle.clone();
                window.focus(&handle, cx);
            } else if let Some(prev) = self.preview_panes.get(&pid) {
                let handle = prev.read(cx).focus_handle.clone();
                window.focus(&handle, cx);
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
        }
        cx.notify();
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
        if persist && let Some(path) = default_settings_path() {
            let _ = save_settings(&path, &next);
        }
        cx.notify();
    }

    pub fn reset_settings_to_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        self.mutate_settings(|s| *s = defaults.clone(), cx);
        self.settings_controls
            .sync_from_settings(&defaults, window, cx);
        self.show_toast("Settings reset to defaults".into(), cx);
    }

    pub fn set_layout_mode(&mut self, mode: LayoutMode, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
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
            self.show_toast(format!("Schema · {}", schema.name), cx);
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

    fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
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

    pub fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        self.settings_preview_peek = false;
        self.dock_plus_menu_open = false;
        self.command_palette.reset(window, cx);
        self.focus_active_pane(window, cx);
        cx.notify();
    }

    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock_plus_menu_open = false;
        if self.overlay == ActiveOverlay::Settings {
            self.close_overlays(window, cx);
        } else {
            self.overlay = ActiveOverlay::Settings;
            self.settings_preview_peek = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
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

    fn close_pane_by_id(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.record_recently_closed(pane_id);
        let (removed, spawned) = self.workspace.close_pane(pane_id);
        for pid in removed {
            self.panes.remove(&pid);
            self.pane_subs.remove(&pid);
            self.preview_panes.remove(&pid);
            self.preview_subs.remove(&pid);
        }
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        self.focus_active_pane(window, cx);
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
        }
        self.collapsed_pane_groups.remove(&tab_id);
        if let Some(pid) = spawned {
            self.ensure_pane_spawned(pid, window, cx);
        }
        self.focus_active_pane(window, cx);
        cx.notify();
    }

    fn select_tab(&mut self, tab_id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.select_tab(tab_id) {
            self.sync_files_root_to_active_pane(cx);
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    fn select_tab_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::Settings {
            if let Some(&cat) = SettingsCategory::ALL.get(idx) {
                self.settings_category = cat;
                self.settings_search_query.clear();
                self.settings_controls.search_input.update(cx, |inp, cx| {
                    inp.set_value("", window, cx);
                });
                cx.notify();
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
                if let Some(tab) = self.workspace.active_tab_mut() {
                    tab.root.set_ratio(drag.split_id, ratio);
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
            PaletteAction::NewTab => self.new_tab(window, cx),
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
                if let Some(pid) = self.workspace.focused_pane_id()
                    && let Some(pane) = self.panes.get(&pid).cloned()
                {
                    pane.update(cx, |p, cx| p.toggle_find(cx));
                }
            }
            PaletteAction::OpenSettings => self.toggle_settings(window, cx),
            PaletteAction::CheckForUpdates => {
                self.settings_category = SettingsCategory::Sessions;
                self.overlay = ActiveOverlay::Settings;
                self.settings_preview_peek = false;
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
        if self.overlay != ActiveOverlay::CommandPalette {
            return;
        }
        let ks = &event.keystroke;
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
        if self.overlay == ActiveOverlay::Settings {
            if ks.key == "escape" {
                if self.settings_preview_peek {
                    self.settings_preview_peek = false;
                    cx.notify();
                } else {
                    self.close_overlays(window, cx);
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
                    "3" => Some(SettingsCategory::FilesAndViewer),
                    "4" => Some(SettingsCategory::Keyboard),
                    "5" => Some(SettingsCategory::Sessions),
                    _ => None,
                };
                if let Some(cat) = target_cat {
                    self.settings_category = cat;
                    self.settings_search_query.clear();
                    self.settings_controls.search_input.update(cx, |inp, cx| {
                        inp.set_value("", window, cx);
                    });
                    cx.notify();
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
                let (ico, col) = language_icon_and_color(name, &tokens);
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
                let view_el: AnyElement = match kind {
                    PaneKind::Terminal => {
                        self.ensure_pane_spawned(pane_id, window, cx).into_any_element()
                    }
                    PaneKind::FilePreview { path } => self
                        .ensure_preview_spawned(pane_id, path, window, cx)
                        .into_any_element(),
                };
                let is_focused = focused_pane == Some(pane_id);
                let show_hdr = pane_count > 1 || is_maximized || is_file_preview;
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
                    .when(!is_focused && pane_count > 1, |d| {
                        d.opacity(tokens.unfocused_pane_opacity)
                    })
                    .overflow_hidden()
                    .flex()
                    .flex_col()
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
                    .child(div().flex_1().min_h_0().w_full().child(view_el))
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

                let divider = match axis {
                    SplitAxis::Horizontal => div()
                        .id(SharedString::from(format!("split-div-{}", split_id.0)))
                        .w(px(if seamless_div { 1.0 } else { 6.0 }))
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
                        .h(px(if seamless_div { 1.0 } else { 6.0 }))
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
        let rounded_cards = cx.global::<AppThemeState>().settings.rounded_panes;
        let pane_count = tab.root.pane_count();
        let focused = Some(tab.focused_pane);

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
        if tab.root.pane_count() > 1 || tab.maximized_pane.is_some() {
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

        let tab_rows: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .enumerate()
            .map(|(tab_idx, tab)| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
                let pane_ids = tab.root.pane_ids();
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
                        .on_drop::<DraggedTab>(cx.listener(
                            move |this, dragged: &DraggedTab, _, cx| {
                                if dragged.tab_id != tid {
                                    this.workspace.reorder_tab(dragged.tab_id, tid);
                                    cx.notify();
                                }
                            },
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_tab(tid, window, cx);
                        }))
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
            })
            .collect();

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
                let tip: SharedString = tab.display_title().into();
                div()
                    .id(SharedString::from(format!("rail-ico-tab-{}", tid.0)))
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
                    .into_any_element()
            })
            .collect();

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
            .child(self.window_drag_zone("rail-title-drag").h(px(46.0)).flex_none())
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
                    .child(compact_icon_btn(
                        "rail-ico-palette-btn",
                        IconName::Command,
                        "Command palette (⌘K)",
                        false,
                        Box::new(|this, w, cx| this.toggle_palette(w, cx)),
                    ))
                    .child(compact_icon_btn(
                        "rail-ico-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.overlay == ActiveOverlay::Settings,
                        Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                    ))
                    .into_any_element()
            } else {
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
                            ))
                            .child(rail_action(
                                "rail-files-btn",
                                IconName::PanelLeft,
                                "Files",
                                "⌃⌘E",
                                self.files_open,
                                Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                            ))
                            .child(rail_action(
                                "rail-palette-btn",
                                IconName::Command,
                                "Commands",
                                "⌘K",
                                false,
                                Box::new(|this, w, cx| this.toggle_palette(w, cx)),
                            ))
                            .child(rail_action(
                                "rail-settings-btn",
                                IconName::Settings,
                                "Settings",
                                "⌘,",
                                self.overlay == ActiveOverlay::Settings,
                                Box::new(|this, w, cx| this.toggle_settings(w, cx)),
                            )),
                    )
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
                    .when(rounded_panes, |d| d.p(px(6.0)))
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

        let tabs: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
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
                        "studio-files-btn",
                        IconName::PanelLeft,
                        "Toggle Files & viewer (⌃⌘E)",
                        self.files_open,
                        &tokens,
                        cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(self.icon_pill_btn(
                        "studio-palette-btn",
                        IconName::Command,
                        "Command palette (⌘K)",
                        false,
                        &tokens,
                        cx.listener(|this, _, window, cx| this.toggle_palette(window, cx)),
                    ))
                    .child(self.icon_pill_btn(
                        "studio-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.overlay == ActiveOverlay::Settings,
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
                    .when(rounded_panes, |d| d.p(px(6.0)))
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
                        ))
                        .child(ico_btn(
                            "pill-ext-palette",
                            IconName::Command,
                            "Command palette (⌘K)",
                            Box::new(|this, w, cx| this.toggle_palette(w, cx)),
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
                    })
                    .unwrap_or((IconName::Terminal, tokens.text_muted));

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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(
                        Icon::new(tab_icon)
                            .size(px(13.5))
                            .flex_none()
                            .text_color(tab_icon_color),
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
                        "taskbar-files-btn",
                        IconName::PanelLeft,
                        "Toggle File Explorer (⌃⌘E)",
                        self.files_open,
                        Box::new(|this, _, cx| this.toggle_files_panel(cx)),
                    ))
                    .child(tray_icon_btn(
                        "taskbar-search-btn",
                        IconName::Search,
                        "Command palette (⌘K)",
                        self.overlay == ActiveOverlay::CommandPalette,
                        Box::new(|this, w, cx| this.toggle_palette(w, cx)),
                    ))
                    .child(tray_icon_btn(
                        "taskbar-settings-btn",
                        IconName::Settings,
                        "Settings (⌘,)",
                        self.overlay == ActiveOverlay::Settings,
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

        let tab_chips: Vec<AnyElement> = self
            .workspace
            .tabs
            .iter()
            .map(|tab| {
                let tid = tab.id;
                let selected = tid == active_tab_id;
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid, window, cx);
                    }))
                    .child(
                        Icon::new(IconName::Terminal)
                            .size(px(12.0))
                            .text_color(if selected {
                                tokens.text
                            } else {
                                tokens.text_faint
                            }),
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
                "float-files-btn",
                IconName::PanelLeft,
                "Toggle Files & viewer (⌃⌘E)",
                self.files_open,
                &tokens,
                cx.listener(|this, _, _, cx| this.toggle_files_panel(cx)),
            ))
            .child(self.icon_pill_btn(
                "float-settings-btn",
                IconName::Settings,
                "Settings (⌘,)",
                self.overlay == ActiveOverlay::Settings,
                &tokens,
                cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)),
            ));

        let has_headers = self.active_tab_has_pane_headers();
        let stage_top_pad = if has_headers { 54.0 } else { 0.0 };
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
        };

        let settings_overlay =
            render_settings_modal(self, self.overlay == ActiveOverlay::Settings, window, cx);
        let palette_overlay =
            render_command_palette(self, self.overlay == ActiveOverlay::CommandPalette, window, cx);
        let toast_text = self
            .layout_toast
            .as_ref()
            .filter(|(_, exp)| Instant::now() < *exp)
            .map(|(msg, _)| msg.clone());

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
            .on_action(
                cx.listener(|this, _: &ToggleFilesPanel, _, cx| this.toggle_files_panel(cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleCommandPalette, w, cx| this.toggle_palette(w, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleSettings, w, cx| this.toggle_settings(w, cx)))
            .on_action(cx.listener(|this, _: &CheckForUpdates, _, cx| {
                this.settings_category = SettingsCategory::Sessions;
                this.overlay = ActiveOverlay::Settings;
                this.settings_preview_peek = false;
                this.check_for_updates(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFind, _, cx| {
                if let Some(pid) = this.workspace.focused_pane_id()
                    && let Some(pane) = this.panes.get(&pid).cloned()
                {
                    pane.update(cx, |p, cx| p.toggle_find(cx));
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
                            .bottom(px(if settings.layout == LayoutMode::Dock {
                                58.0
                            } else {
                                16.0
                            }))
                            .right(px(16.0))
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
            .when_some(toast_text, |d, msg| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(if settings.layout == LayoutMode::Dock {
                            58.0
                        } else {
                            16.0
                        }))
                        .right(px(16.0))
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
            .when_some(settings_overlay, |d, el| d.child(el))
            .when_some(palette_overlay, |d, el| d.child(el))
    }
}
