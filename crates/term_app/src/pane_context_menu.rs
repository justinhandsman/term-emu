use crate::motion::sample_enter;
use crate::shell::ShellView;
use crate::theme::{AppThemeState, app_zoom, mix_hsla, popover_shadows, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use term_core::{AppearanceMode, Direction, PaneId, PaneKind, SplitAxis, TabId, WindowMaterial};

/// Curated 8-dot tab color palette matching our tab right-click menu.
pub const TAB_TAG_COLORS: [u32; 8] = [
    0xE57A74, // coral
    0xE6954F, // orange
    0xC7BD4B, // yellow-olive
    0x61C688, // green
    0x59B0DB, // sky
    0x729BF5, // blue
    0xA98BEF, // lavender
    0xDA83CF, // pink
];

#[inline]
pub fn tab_color_hsla(tag: u8) -> Hsla {
    rgb_hex(TAB_TAG_COLORS[(tag as usize) % TAB_TAG_COLORS.len()])
}

#[derive(Debug, Clone)]
pub struct PaneContextMenu {
    pub pane_id: PaneId,
    pub position: Point<Pixels>,
    pub move_submenu_open: bool,
}

#[derive(Debug, Clone)]
pub struct TabContextMenu {
    pub tab_id: TabId,
    pub position: Point<Pixels>,
    pub move_submenu_open: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabModalMode {
    #[default]
    Rename,
    Group,
}

pub struct RenameTabState {
    pub tab_id: Option<TabId>,
    pub mode: TabModalMode,
    pub input: Entity<InputState>,
    _sub: Subscription,
}

impl RenameTabState {
    pub fn new(window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Group name…"));
        let sub = cx.subscribe_in(&input, window, |shell, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                shell.commit_rename_tab(Some(window), cx);
            }
        });
        Self {
            tab_id: None,
            mode: TabModalMode::Rename,
            input,
            _sub: sub,
        }
    }

    pub fn open_for(
        &mut self,
        tab_id: TabId,
        current: &str,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.tab_id = Some(tab_id);
        self.mode = TabModalMode::Rename;
        let initial = current.to_string();
        self.input.update(cx, |inp, cx| {
            inp.set_placeholder("Rename tab…", window, cx);
            inp.set_value(initial, window, cx);
            inp.select_all(window, cx);
        });
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    pub fn open_for_group(
        &mut self,
        tab_id: TabId,
        current: &str,
        window: &mut Window,
        cx: &mut Context<ShellView>,
    ) {
        self.tab_id = Some(tab_id);
        self.mode = TabModalMode::Group;
        let initial = current.to_string();
        self.input.update(cx, |inp, cx| {
            inp.set_placeholder("Group name…", window, cx);
            inp.set_value(initial, window, cx);
            inp.select_all(window, cx);
        });
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    pub fn close(&mut self) {
        self.tab_id = None;
    }
}

const MENU_W: f32 = 228.0;
const SUBMENU_W: f32 = 164.0;

/// Computes exact raw window-pixel `(menu_x, menu_y, flip_submenu_left)` for a right-click
/// context menu given raw cursor coordinates (`raw_x`, `raw_y`), viewport size (`vp_w`, `vp_h`),
/// logical pre-zoom dimensions (`menu_w`, `submenu_w`, `menu_h`), and the current UI `zoom`.
///
/// Anchors the menu corner directly at the cursor: opens below-right by default, flips left
/// when overflowing the right edge, and flips upward when overflowing the bottom edge.
fn compute_context_menu_placement(
    raw_x: f32,
    raw_y: f32,
    vp_w: f32,
    vp_h: f32,
    menu_w: f32,
    submenu_w: f32,
    menu_h: f32,
    zoom: f32,
) -> (f32, f32, bool) {
    let z = zoom.max(0.5);
    let pad = 8.0 * z;
    let w_px = menu_w * z;
    let sub_px = submenu_w * z;
    let h_px = menu_h * z;

    let max_x = (vp_w - w_px - pad).max(pad);
    let menu_x = if raw_x + w_px + pad > vp_w && raw_x - w_px >= pad {
        raw_x - w_px
    } else {
        raw_x.clamp(pad, max_x)
    };

    let max_y = (vp_h - h_px - pad).max(pad);
    let menu_y = if raw_y + h_px + pad > vp_h && raw_y - h_px >= pad {
        raw_y - h_px
    } else {
        raw_y.clamp(pad, max_y)
    };

    let flip_submenu_left = menu_x + w_px + sub_px + (12.0 * z) > vp_w;
    (menu_x, menu_y, flip_submenu_left)
}

pub fn render_pane_context_menu(
    shell: &ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let menu = shell.pane_menu.as_ref()?.clone();
    let open_t = sample_enter(
        SharedString::from(format!("pane-ctx-menu-{}", menu.pane_id.0)),
        150,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let settings = &cx.global::<AppThemeState>().settings;
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();

    let pane_kind = shell.pane_kind(menu.pane_id);
    let is_file = matches!(pane_kind, PaneKind::FilePreview { .. });
    let is_agent = matches!(pane_kind, PaneKind::Agent { .. });
    let is_dirty_file = shell.is_preview_pane_dirty(menu.pane_id, cx);
    let pane_count = shell
        .workspace
        .active_tab()
        .map(|t| t.root.pane_count())
        .unwrap_or(1);
    let is_maximized = shell
        .workspace
        .active_tab()
        .is_some_and(|t| t.maximized_pane == Some(menu.pane_id));

    let zoom = app_zoom();
    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width).max(320.0);
    let vp_h = f32::from(vp.height).max(240.0);

    // Exact logical height from the rows/dividers that will be rendered below.
    let (row_count, divider_count) = if is_agent {
        let mut r = 10usize;
        if pane_count > 1 || is_maximized {
            r += 1;
        }
        if pane_count > 1 {
            r += 1;
        }
        (r, 2usize)
    } else if is_file {
        let mut r = 6usize + usize::from(is_dirty_file);
        if pane_count > 1 || is_maximized {
            r += 1;
        }
        if pane_count > 1 {
            r += 1;
        }
        (r, 2usize)
    } else {
        let mut r = 11usize;
        if pane_count > 1 || is_maximized {
            r += 1;
        }
        if pane_count > 1 {
            r += 1;
        }
        (r, 2usize)
    };
    let total_children = row_count + divider_count;
    let est_h = (row_count as f32) * 31.0
        + (divider_count as f32) * 9.0
        + (total_children.saturating_sub(1) as f32)
        + 12.0;

    let raw_x = f32::from(menu.position.x);
    let raw_y = f32::from(menu.position.y);
    let (menu_x, menu_y, flip_submenu_left) = compute_context_menu_placement(
        raw_x,
        raw_y,
        vp_w,
        vp_h,
        MENU_W,
        SUBMENU_W,
        est_h,
        zoom,
    );

    let card_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0D1014), 0.30)
            .opacity(if is_solid { 1.0 } else { 0.94 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.12)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.065)
    };

    let divider = || {
        div()
            .w_full()
            .h(px(1.0))
            .my(px(4.0))
            .bg(hairline)
            .into_any_element()
    };

    let row = |id: &'static str,
               icon: IconName,
               icon_color: Hsla,
               label: &'static str,
               shortcut: Option<&'static str>,
               on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
        div()
            .id(id)
            .w_full()
            .h(px(31.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_pane_context_menu(cx);
                on_click(this, window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Icon::new(icon)
                            .size(px(14.5))
                            .flex_none()
                            .text_color(icon_color),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(tokens.text.opacity(0.95))
                            .child(label),
                    ),
            )
            .when_some(shortcut, |d, sc| {
                d.child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(11.5))
                        .text_color(tokens.text_faint)
                        .child(sc),
                )
            })
            .into_any_element()
    };

    let pid = menu.pane_id;
    let mut items: Vec<AnyElement> = Vec::new();

    if !is_agent {
        // Group 1: Clipboard & identifiers (Terminal / FilePreview)
        items.push(row(
            "pctx-copy",
            IconName::Copy,
            tokens.text_muted,
            "Copy",
            if is_file { None } else { Some("⌘C") },
            Box::new(move |this, _, cx| {
                this.ctx_copy_pane(pid, cx);
            }),
        ));
        if !is_file {
            items.push(row(
                "pctx-paste",
                IconName::ClipboardPaste,
                tokens.text_muted,
                "Paste",
                Some("⌘V"),
                Box::new(move |this, _, cx| {
                    this.ctx_paste_pane(pid, cx);
                }),
            ));
        } else if is_dirty_file {
            items.push(row(
                "pctx-save",
                IconName::Save,
                kt.warning,
                "Save",
                Some("⌘S"),
                Box::new(move |this, _, cx| {
                    this.ctx_save_pane(pid, cx);
                }),
            ));
        }
        items.push(row(
            "pctx-copy-id",
            IconName::Copy,
            tokens.text_muted,
            "Copy pane ID",
            None,
            Box::new(move |this, _, cx| {
                this.ctx_copy_pane_id(pid, cx);
            }),
        ));
        if !is_file {
            items.push(row(
                "pctx-change-folder",
                IconName::FolderOpen,
                tokens.text_muted,
                "Change folder…",
                Some("⇧⌘O"),
                Box::new(move |this, window, cx| {
                    if let Some(tid) = this.tab_id_for_pane_pub(pid) {
                        this.prompt_change_tab_folder(tid, window, cx);
                    }
                }),
            ));
        }

        items.push(divider());
    }

    // Group 2: Clear separate Split right / Split down buttons + Move submenu + Maximize + Rebalance
    items.push(row(
        "pctx-split-r",
        IconName::Columns2,
        tokens.text_muted,
        "Split right",
        Some("⌘D"),
        Box::new(move |this, window, cx| {
            this.ctx_split_pane(pid, SplitAxis::Horizontal, window, cx);
        }),
    ));
    items.push(row(
        "pctx-split-d",
        IconName::Rows2,
        tokens.text_muted,
        "Split down",
        Some("⇧⌘D"),
        Box::new(move |this, window, cx| {
            this.ctx_split_pane(pid, SplitAxis::Vertical, window, cx);
        }),
    ));
    if is_agent {
        items.push(row(
            "pctx-split-agent-r",
            IconName::Sparkles,
            tokens.accent,
            "Split right with Agent",
            None,
            Box::new(move |this, window, cx| {
                this.ctx_split_pane_with_agent(pid, SplitAxis::Horizontal, window, cx);
            }),
        ));
    }

    let submenu_open = menu.move_submenu_open;
    items.push(
        div()
            .id("pctx-move-row")
            .relative()
            .w_full()
            .h(px(31.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .when(submenu_open, |d| d.bg(hover_bg))
            .when(!submenu_open, |d| d.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.set_pane_menu_move_hover(*hovered, cx);
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Icon::new(IconName::ArrowRight)
                            .size(px(14.5))
                            .flex_none()
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(tokens.text.opacity(0.95))
                            .child("Move"),
                    ),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(12.5))
                    .text_color(tokens.text_faint),
            )
            .when(submenu_open, |d| {
                let dirs = [
                    ("pctx-mv-l", IconName::ArrowLeft, "Left", "⌃⌥⌘←", Direction::Left),
                    ("pctx-mv-r", IconName::ArrowRight, "Right", "⌃⌥⌘→", Direction::Right),
                    ("pctx-mv-u", IconName::ArrowUp, "Up", "⌃⌥⌘↑", Direction::Up),
                    ("pctx-mv-d", IconName::ArrowDown, "Down", "⌃⌥⌘↓", Direction::Down),
                ];
                d.child(
                    div()
                        .id("pctx-move-submenu")
                        .absolute()
                        .top(px(-5.0))
                        .when(flip_submenu_left, |el| el.right(px(MENU_W - 6.0)))
                        .when(!flip_submenu_left, |el| el.left(px(MENU_W - 6.0)))
                        .w(px(SUBMENU_W))
                        .p(px(5.0))
                        .rounded(px(11.0))
                        .bg(card_bg)
                        .border_1()
                        .border_color(card_rim)
                        .shadow(popover_shadows(is_dark))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.set_pane_menu_move_hover(*hovered, cx);
                        }))
                        .children(dirs.into_iter().map(|(id, ico, lbl, sc, dir)| {
                            div()
                                .id(id)
                                .w_full()
                                .h(px(30.0))
                                .px(px(9.0))
                                .rounded(px(6.5))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_pane_context_menu(cx);
                                    this.ctx_move_pane(pid, dir, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Icon::new(ico)
                                                .size(px(13.5))
                                                .text_color(tokens.text_muted),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .text_color(tokens.text.opacity(0.95))
                                                .child(lbl),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .child(sc),
                                )
                        })),
                )
            })
            .into_any_element(),
    );

    items.push(row(
        "pctx-pip",
        IconName::PictureInPicture2,
        tokens.accent,
        "Float on top (PiP)",
        Some("⌥⌘P"),
        Box::new(move |this, window, cx| {
            this.pop_out_pane_to_pip(pid, window, cx);
        }),
    ));
    if pane_count > 1 || is_maximized {
        items.push(row(
            "pctx-maximize",
            if is_maximized {
                IconName::Minimize2
            } else {
                IconName::Maximize2
            },
            tokens.text_muted,
            if is_maximized { "Restore" } else { "Maximize" },
            Some("⌘⇧↵"),
            Box::new(move |this, _, cx| {
                this.ctx_toggle_maximize_pane(pid, cx);
            }),
        ));
    }
    if pane_count > 1 {
        items.push(row(
            "pctx-rebalance",
            IconName::LayoutGrid,
            tokens.text_muted,
            "Rebalance",
            Some("⌃⌥⌘="),
            Box::new(|this, _, cx| {
                this.ctx_rebalance_panes(cx);
            }),
        ));
    }

    items.push(divider());

    // Group 3: Agent controls / Find & Clear (terminal) / Identifiers & Close
    if is_agent {
        items.push(row(
            "pctx-agent-history",
            IconName::Clock,
            tokens.text_muted,
            "Session History…",
            Some("⇧⌘H"),
            Box::new(move |this, window, cx| {
                this.ctx_open_agent_history(pid, window, cx);
            }),
        ));
        items.push(row(
            "pctx-agent-new",
            IconName::Plus,
            tokens.text_muted,
            "New conversation",
            None,
            Box::new(move |this, _, cx| {
                this.ctx_new_agent_conversation(pid, cx);
            }),
        ));
        items.push(row(
            "pctx-agent-cli",
            IconName::Terminal,
            tokens.text_muted,
            "Switch to CLI",
            Some("⌃⌘A"),
            Box::new(move |this, window, cx| {
                this.ctx_switch_agent_to_cli(pid, window, cx);
            }),
        ));
        items.push(divider());
        items.push(row(
            "pctx-copy-id",
            IconName::Copy,
            tokens.text_muted,
            "Copy pane ID",
            None,
            Box::new(move |this, _, cx| {
                this.ctx_copy_pane_id(pid, cx);
            }),
        ));
        items.push(row(
            "pctx-change-folder",
            IconName::FolderOpen,
            tokens.text_muted,
            "Change folder…",
            Some("⇧⌘O"),
            Box::new(move |this, window, cx| {
                if let Some(tid) = this.tab_id_for_pane_pub(pid) {
                    this.prompt_change_tab_folder(tid, window, cx);
                }
            }),
        ));
    } else if !is_file {
        items.push(row(
            "pctx-find",
            IconName::Search,
            tokens.text_muted,
            "Find",
            Some("⌘F"),
            Box::new(move |this, _, cx| {
                this.ctx_find_in_pane(pid, cx);
            }),
        ));
        items.push(row(
            "pctx-clear",
            IconName::Eraser,
            tokens.text_muted,
            "Clear",
            None,
            Box::new(move |this, _, cx| {
                this.ctx_clear_pane(pid, cx);
            }),
        ));
    }
    items.push(row(
        "pctx-close",
        IconName::X,
        tokens.text_muted,
        "Close",
        Some("⌘W"),
        Box::new(move |this, window, cx| {
            this.ctx_close_pane(pid, window, cx);
        }),
    ));

    Some(
        div()
            .id("pane-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_pane_context_menu(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.close_pane_context_menu(cx);
                }),
            )
            .child(
                div()
                    .id("pane-ctx-card")
                    .absolute()
                    .left(gpui_kit::px(menu_x))
                    .top(gpui_kit::px(menu_y - (1.0 - open_t) * 4.0 * zoom))
                    .w(px(MENU_W))
                    .p(px(5.0))
                    .rounded(px(12.0))
                    .opacity(open_t)
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(popover_shadows(is_dark))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .children(items),
            )
            .into_any_element(),
    )
}

/// Renders the frosted-glass right-click tab context menu (Rename, Color dots,
/// New tab, Move submenu, Close tab) matching the user's reference design.
pub fn render_tab_context_menu(
    shell: &ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let menu = shell.tab_menu.as_ref()?.clone();
    let tab = shell.workspace.tabs.iter().find(|t| t.id == menu.tab_id)?;
    let active_color = tab.color_tag;
    let tab_count = shell.workspace.tabs.len();
    let tab_idx = shell
        .workspace
        .tabs
        .iter()
        .position(|t| t.id == menu.tab_id)
        .unwrap_or(0);

    let open_t = sample_enter(
        SharedString::from(format!("tab-ctx-menu-{}", menu.tab_id.0)),
        150,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let settings = &cx.global::<AppThemeState>().settings;
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let tokens = cx.global::<AppThemeState>().tokens.clone();

    let zoom = app_zoom();
    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width).max(320.0);
    let vp_h = f32::from(vp.height).max(240.0);
    let menu_w = 248.0;
    let submenu_w = 148.0;
    let tab_is_grouped = tab.group.as_deref().is_some_and(|g| !g.trim().is_empty());
    let est_h = if tab_is_grouped { 296.0 } else { 264.0 };
    let (menu_x, menu_y, flip_left) = compute_context_menu_placement(
        f32::from(menu.position.x),
        f32::from(menu.position.y),
        vp_w,
        vp_h,
        menu_w,
        submenu_w,
        est_h,
        zoom,
    );

    let card_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0D1014), 0.30)
            .opacity(if is_solid { 1.0 } else { 0.94 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.12)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.08)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.065)
    };

    let tid = menu.tab_id;
    let submenu_open = menu.move_submenu_open;

    let menu_row = |id: &'static str,
                    icon: IconName,
                    label: &'static str,
                    shortcut: Option<&'static str>,
                    on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
        div()
            .id(id)
            .w_full()
            .h(px(31.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_tab_context_menu(cx);
                on_click(this, window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Icon::new(icon)
                            .size(px(14.0))
                            .flex_none()
                            .text_color(tokens.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(tokens.text.opacity(0.95))
                            .child(label),
                    ),
            )
            .when_some(shortcut, |d, sc| {
                d.child(
                    div()
                        .font_family(tokens.ui_sans.clone())
                        .text_size(px(11.5))
                        .text_color(tokens.text_faint)
                        .child(sc),
                )
            })
            .into_any_element()
    };

    let color_row = div()
        .id("tctx-color-row")
        .w_full()
        .h(px(31.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Icon::new(IconName::Palette)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.text.opacity(0.95))
                        .child("Color"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children((0u8..8).map(|idx| {
                    let dot_color = tab_color_hsla(idx);
                    let selected = active_color == Some(idx);
                    div()
                        .id(SharedString::from(format!("tctx-dot-{idx}")))
                        .w(px(13.0))
                        .h(px(13.0))
                        .rounded_full()
                        .bg(dot_color)
                        .when(selected, |d| {
                            d.border_2().border_color(if is_dark {
                                Hsla::white()
                            } else {
                                rgb_hex(0x181B20)
                            })
                        })
                        .hover(|s| s.opacity(0.85))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = if selected { None } else { Some(idx) };
                            this.workspace.set_tab_color(tid, next);
                            this.close_tab_context_menu(cx);
                            this.schedule_session_save(cx);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                })),
        );

    let can_move_prev = tab_idx > 0;
    let can_move_next = tab_idx + 1 < tab_count;

    let move_row = div()
        .id("tctx-move-row")
        .relative()
        .w_full()
        .h(px(31.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .when(submenu_open, |d| d.bg(hover_bg))
        .when(!submenu_open, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            this.set_tab_menu_move_hover(*hovered, cx);
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Icon::new(IconName::ArrowRight)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.text.opacity(0.95))
                        .child("Move"),
                ),
        )
        .child(
            Icon::new(IconName::ChevronRight)
                .size(px(12.5))
                .text_color(tokens.text_faint),
        )
        .when(submenu_open, |d| {
            d.child(
                div()
                    .id("tctx-move-submenu")
                    .absolute()
                    .top(px(-5.0))
                    .when(flip_left, |el| el.right(px(menu_w - 6.0)))
                    .when(!flip_left, |el| el.left(px(menu_w - 6.0)))
                    .w(px(submenu_w))
                    .p(px(5.0))
                    .rounded(px(11.0))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(popover_shadows(is_dark))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_tab_menu_move_hover(*hovered, cx);
                    }))
                    .child(
                        div()
                            .id("tctx-mv-prev")
                            .w_full()
                            .h(px(30.0))
                            .px(px(9.0))
                            .rounded(px(6.5))
                            .when(can_move_prev, |el| el.hover(move |s| s.bg(hover_bg)))
                            .when(!can_move_prev, |el| el.opacity(0.42))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if can_move_prev {
                                    this.workspace.move_tab_by(tid, -1);
                                    this.close_tab_context_menu(cx);
                                    this.schedule_session_save(cx);
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                Icon::new(IconName::ChevronLeft)
                                    .size(px(13.0))
                                    .text_color(tokens.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(tokens.text.opacity(0.95))
                                    .child("Move earlier"),
                            ),
                    )
                    .child(
                        div()
                            .id("tctx-mv-next")
                            .w_full()
                            .h(px(30.0))
                            .px(px(9.0))
                            .rounded(px(6.5))
                            .when(can_move_next, |el| el.hover(move |s| s.bg(hover_bg)))
                            .when(!can_move_next, |el| el.opacity(0.42))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if can_move_next {
                                    this.workspace.move_tab_by(tid, 1);
                                    this.close_tab_context_menu(cx);
                                    this.schedule_session_save(cx);
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }))
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(13.0))
                                    .text_color(tokens.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(tokens.text.opacity(0.95))
                                    .child("Move later"),
                            ),
                    ),
            )
        });

    let current_group = tab.group.clone();
    let is_grouped = current_group.is_some();
    let group_row = div()
        .id("tctx-group-row")
        .w_full()
        .h(px(31.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.close_tab_context_menu(cx);
            this.begin_group_tab(tid, window, cx);
            cx.stop_propagation();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    Icon::new(IconName::Layers)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.text.opacity(0.95))
                        .child("Group…"),
                ),
        )
        .when_some(current_group, |d, g| {
            d.child(
                div()
                    .max_w(px(88.0))
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(tokens.text_faint)
                    .child(g),
            )
        });

    Some(
        div()
            .id("tab-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_tab_context_menu(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.close_tab_context_menu(cx)),
            )
            .child(
                div()
                    .id("tab-ctx-card")
                    .absolute()
                    .left(gpui_kit::px(menu_x))
                    .top(gpui_kit::px(menu_y - (1.0 - open_t) * 4.0 * zoom))
                    .w(px(menu_w))
                    .p(px(5.0))
                    .rounded(px(12.0))
                    .opacity(open_t)
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(popover_shadows(is_dark))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(menu_row(
                        "tctx-rename",
                        IconName::Pencil,
                        "Rename tab…",
                        Some("⇧⌘R"),
                        Box::new(move |this, window, cx| {
                            this.begin_rename_tab(tid, window, cx);
                        }),
                    ))
                    .child(menu_row(
                        "tctx-change-folder",
                        IconName::FolderOpen,
                        "Change folder…",
                        Some("⇧⌘O"),
                        Box::new(move |this, window, cx| {
                            this.prompt_change_tab_folder(tid, window, cx);
                        }),
                    ))
                    .child(group_row)
                    .when(is_grouped, |d| {
                        d.child(menu_row(
                            "tctx-ungroup",
                            IconName::Minus,
                            "Ungroup",
                            None,
                            Box::new(move |this, _, cx| {
                                this.set_tab_group_name(tid, None, cx);
                            }),
                        ))
                    })
                    .child(color_row)
                    .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(hairline))
                    .child(menu_row(
                        "tctx-new-tab",
                        IconName::Plus,
                        "New tab",
                        Some("⌘T"),
                        Box::new(|this, window, cx| {
                            this.ctx_new_tab(window, cx);
                        }),
                    ))
                    .child(move_row)
                    .child(div().w_full().h(px(1.0)).my(px(4.0)).bg(hairline))
                    .child(menu_row(
                        "tctx-close-tab",
                        IconName::X,
                        "Close tab",
                        Some("⇧⌘W"),
                        Box::new(move |this, window, cx| {
                            this.ctx_close_tab(tid, window, cx);
                        }),
                    )),
            )
            .into_any_element(),
    )
}

/// Compact frosted glass rename-tab dialog (`⇧⌘R` or tab context menu).
pub fn render_rename_tab_modal(
    shell: &ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let Some(modal_tid) = shell.rename_tab.tab_id else {
        return None;
    };
    let open_t = sample_enter(
        SharedString::from(format!("rename-tab-modal-{}", modal_tid.0)),
        175,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let settings = &cx.global::<AppThemeState>().settings;
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let is_group_mode = shell.rename_tab.mode == TabModalMode::Group;
    let existing_groups = if is_group_mode {
        shell.workspace.existing_tab_groups()
    } else {
        Vec::new()
    };
    let current_group = shell
        .workspace
        .tabs
        .iter()
        .find(|t| t.id == modal_tid)
        .and_then(|t| t.group.clone());
    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let accent = tokens.accent;

    let card_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0B0E12), 0.34)
            .opacity(if is_solid { 1.0 } else { 0.93 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.12)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.075)
    } else {
        Hsla::black().opacity(0.08)
    };
    let kbd_bg = if is_dark {
        Hsla::white().opacity(0.065)
    } else {
        Hsla::black().opacity(0.055)
    };
    let kbd_rim = if is_dark {
        Hsla::white().opacity(0.09)
    } else {
        Hsla::black().opacity(0.10)
    };
    let kbd_cap = |txt: &'static str| {
        div()
            .h(px(20.0))
            .min_w(px(20.0))
            .px(px(5.5))
            .rounded(px(5.0))
            .bg(kbd_bg)
            .border_1()
            .border_color(kbd_rim)
            .flex()
            .items_center()
            .justify_center()
            .font_family(tokens.ui_sans.clone())
            .text_size(px(10.5))
            .text_color(tokens.text_muted)
            .child(txt)
    };

    Some(
        div()
            .id("rename-tab-backdrop")
            .absolute()
            .inset_0()
            .bg(Hsla::black().opacity(0.20 * open_t))
            .pt(px(130.0))
            .flex()
            .items_start()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.cancel_rename_tab(window, cx)),
            )
            .child(
                div()
                    .id("rename-tab-card")
                    .w(px(400.0))
                    .rounded(px(14.0))
                    .opacity(open_t)
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_rim)
                    .shadow(popover_shadows(is_dark))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Frameless Command-Palette-style input bar (no harsh default Input box)
                    .child(
                        div()
                            .w_full()
                            .h(px(48.0))
                            .px(px(14.0))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                Icon::new(if is_group_mode {
                                    IconName::Layers
                                } else {
                                    IconName::Pencil
                                })
                                .size(px(15.0))
                                .flex_none()
                                .text_color(accent),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&shell.rename_tab.input)
                                        .appearance(false)
                                        .bordered(false)
                                        .cleanable(true)
                                        .text_size(px(14.5)),
                                ),
                            )
                            .child(kbd_cap("esc")),
                    )
                    // Quick 1-click existing group chips
                    .when(is_group_mode && !existing_groups.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(14.0))
                                .py(px(10.0))
                                .border_t_1()
                                .border_color(hairline)
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(existing_groups.iter().enumerate().map(|(i, g)| {
                                    let selected = current_group.as_deref() == Some(g.as_str());
                                    let g_pick = g.clone();
                                    div()
                                        .id(SharedString::from(format!("grp-modal-chip-{i}")))
                                        .h(px(24.0))
                                        .px(px(9.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if selected {
                                            accent.opacity(0.65)
                                        } else {
                                            tokens.border_subtle
                                        })
                                        .when(selected, |el| el.bg(active_bg))
                                        .when(!selected, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .text_color(if selected {
                                            tokens.text
                                        } else {
                                            tokens.text_muted
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.set_tab_group_name(
                                                modal_tid,
                                                Some(g_pick.clone()),
                                                cx,
                                            );
                                            this.cancel_rename_tab(window, cx);
                                        }))
                                        .child(g.clone())
                                })),
                        )
                    })
                    // Minimal footer bar matching Command Palette
                    .child(
                        div()
                            .w_full()
                            .h(px(36.0))
                            .px(px(14.0))
                            .border_t_1()
                            .border_color(hairline)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(kbd_cap("↵"))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(tokens.text_faint)
                                            .child(if is_group_mode { "group" } else { "rename" }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(is_group_mode && current_group.is_some(), |d| {
                                        d.child(
                                            Button::new("rename-ungroup")
                                                .ghost()
                                                .xsmall()
                                                .label("Ungroup")
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.set_tab_group_name(modal_tid, None, cx);
                                                    this.cancel_rename_tab(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("rename-save")
                                            .primary()
                                            .xsmall()
                                            .label(if is_group_mode { "Group" } else { "Save" })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.commit_rename_tab(Some(window), cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::compute_context_menu_placement;

    #[test]
    fn context_menu_opens_at_cursor_across_app_zoom_levels() {
        let (x, y, flip_sub) =
            compute_context_menu_placement(640.0, 320.0, 1440.0, 900.0, 228.0, 164.0, 360.0, 1.15);
        assert!((x - 640.0).abs() < 0.01);
        assert!((y - 320.0).abs() < 0.01);
        assert!(!flip_sub);
    }

    #[test]
    fn context_menu_flips_left_and_up_near_bottom_right_edges() {
        let zoom = 1.15;
        let menu_w = 228.0;
        let menu_h = 360.0;
        let (x, y, flip_sub) =
            compute_context_menu_placement(1380.0, 820.0, 1440.0, 900.0, menu_w, 164.0, menu_h, zoom);
        assert!((x - (1380.0 - menu_w * zoom)).abs() < 0.01);
        assert!((y - (820.0 - menu_h * zoom)).abs() < 0.01);
        assert!(flip_sub);
    }
}
