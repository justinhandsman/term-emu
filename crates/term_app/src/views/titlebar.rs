use crate::theme::{AppThemeState, px};
use crate::views::sidebar::{is_remote_ssh_space, pane_descriptor_glyph};
use crate::workspace_view::{OverlayKind, WorkspaceView};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::Theme as BezelTheme;
use bezel::ui::loaders;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{Layout as _, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    WindowControlArea, div,
};
use term_core::{ActivityState, AppearanceMode, PaneId, SpaceId, SplitAxis, TabId};

const WORKBENCH_TOOLS: &[(&str, &str, &[u8], &str)] = &[
    ("files", "Toggle Files Inspector", glyph::FolderTree, "⌘⇧E"),
    ("editor", "Code Editor (⌥+Click to split)", glyph::Code, "⌘⇧C"),
    ("search", "Toggle Project Search", glyph::Search, "⌘⇧F"),
    ("git", "Toggle Git Panel", glyph::GitCommitHorizontal, "⌘⇧S"),
];

pub fn render_titlebar(
    workspace: &WorkspaceView,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let bt = BezelTheme::of(cx).clone();
    let settings = cx.global::<AppThemeState>().settings.clone();

    let active_space = workspace.model.active_space();
    let active_space_id = workspace.model.active_space_id;
    let total_spaces = workspace.model.spaces.len();
    let unread_count = workspace.activity.unread_count();
    let sidebar_visible = workspace.model.sidebar_visible;

    let app_settings = workspace.active_app_settings();
    let settings_active = matches!(workspace.overlay, OverlayKind::Settings);
    let notifications_active = matches!(workspace.overlay, OverlayKind::Notifications);
    let is_dark = bt.appearance.is_dark();

    // Compute live global working / attention counts across all spaces & tabs
    let mut working_count = 0usize;
    let mut attention_count = 0usize;
    let mut first_attention: Option<(SpaceId, TabId, PaneId)> = None;
    let mut first_working: Option<(SpaceId, TabId, PaneId)> = None;
    for space in &workspace.model.spaces {
        for tab in &space.tabs {
            match workspace.activity.tab_state(tab) {
                ActivityState::NeedsAttention { .. } => {
                    attention_count += 1;
                    if first_attention.is_none() {
                        let pane_id = tab
                            .pane_ids()
                            .into_iter()
                            .find(|&pid| {
                                matches!(
                                    workspace.activity.pane_state(pid),
                                    ActivityState::NeedsAttention { .. }
                                )
                            })
                            .unwrap_or(tab.focused_pane_id);
                        first_attention = Some((space.id, tab.id, pane_id));
                    }
                }
                ActivityState::Working => {
                    working_count += 1;
                    if first_working.is_none() {
                        let pane_id = tab
                            .pane_ids()
                            .into_iter()
                            .find(|&pid| {
                                matches!(
                                    workspace.activity.pane_state(pid),
                                    ActivityState::Working
                                )
                            })
                            .unwrap_or(tab.focused_pane_id);
                        first_working = Some((space.id, tab.id, pane_id));
                    }
                }
                ActivityState::Idle | ActivityState::Exited(_) => {}
            }
        }
    }
    let global_activity_target = first_attention.or(first_working);
    let global_activity_pill: Option<AnyElement> =
        global_activity_target.map(|(target_space, target_tab, target_pane)| {
            let has_attention = attention_count > 0;
            let pill_label = match (attention_count, working_count) {
                (a, w) if a > 0 && w > 0 => format!("{a} waiting · {w} running"),
                (a, _) if a > 0 => format!("{a} waiting"),
                (_, w) => format!("{w} running"),
            };
            let tip_text = if has_attention {
                SharedString::from("Jump to tab needing attention")
            } else {
                SharedString::from("Jump to running agent or terminal")
            };
            let bg = if has_attention {
                bt.warning.opacity(0.14)
            } else {
                bt.surface_raised
            };
            let hover_pill_bg = if has_attention {
                bt.warning.opacity(0.22)
            } else {
                bt.surface_raised_hover
            };
            let border = if has_attention {
                bt.warning.opacity(0.35)
            } else {
                bt.border_faint
            };
            let text_color = if has_attention {
                bt.warning
            } else {
                bt.text_muted
            };

            let indicator: AnyElement = if has_attention {
                status_dot(bt.warning).into_any_element()
            } else {
                loaders::mini_gradient_spinner(
                    "titlebar-global-working-spin",
                    2.0,
                    Painter::of(cx),
                    cx,
                )
                .into_any_element()
            };

            div()
                .id("titlebar-global-activity-pill")
                .h(px(22.0))
                .px(px(8.0))
                .rounded(px(BezelTheme::control_radius()))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.5))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_pill_bg))
                .tooltip(move |window, cx| Tooltip::text(tip_text.clone(), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_tab(target_space, target_tab, window, cx);
                    this.jump_to_pane(target_pane, window, cx);
                    cx.stop_propagation();
                }))
                .child(indicator)
                .child(
                    div()
                        .font_family(bt.font_mono.clone())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text_color)
                        .whitespace_nowrap()
                        .child(pill_label),
                )
                .into_any_element()
        });

    let chrome_bg = if bt.vibrancy && settings.window_opacity < 0.99 {
        gpui::transparent_black()
    } else {
        bt.surface
    };

    // Top-level Collections / Workspaces strip (e.g. `my-workspace`, `term-emu`, `ENG-101`)
    let space_pills: Vec<AnyElement> = workspace
        .model
        .spaces
        .iter()
        .map(|space| {
            let space_id = space.id;
            let space_key = space_id.0.as_u64_pair().0;
            let space_group = SharedString::from(format!("titlebar-space-grp-{space_key}"));
            let is_active = space_id == active_space_id;
            let is_remote = is_remote_ssh_space(space, &workspace.model.panes);
            let branch = is_active
                .then(|| space.git.as_ref().and_then(|g| g.branch.clone()))
                .flatten();
            let space_activity = workspace.activity.space_state(space);
            let activity_el = render_tab_activity(space_key, &space_activity, &bt, cx);
            let confirming_delete = workspace.confirming_delete_space == Some(space_id);
            let hover_bg = bt.element_hover;
            let close_hover = bt.danger.opacity(0.14);
            let icon_glyph = if is_remote {
                glyph::Server
            } else {
                glyph::Layers
            };
            let space_tip = SharedString::from(if is_active {
                format!("{} · {} tabs", space.name, space.tabs.len())
            } else {
                format!("Switch to {} ({} tabs)", space.name, space.tabs.len())
            });

            div()
                .id(("titlebar-space", space_key))
                .group(space_group.clone())
                .h(px(24.0))
                .max_w(px(240.0))
                .px(px(8.0))
                .rounded(px(BezelTheme::control_radius()))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.5))
                .cursor_pointer()
                .when(is_active, |el| el.bg(bt.element_active))
                .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                .tooltip(move |window, cx| Tooltip::text(space_tip.clone(), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_space_from_titlebar(space_id, window, cx);
                    cx.stop_propagation();
                }))
                .child(if let Some(indicator) = activity_el {
                    indicator
                } else {
                    bicons::icon(icon_glyph)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(if is_remote {
                            bt.accent
                        } else if is_active {
                            bt.text_muted
                        } else {
                            bt.text_faint
                        })
                        .into_any_element()
                })
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(132.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(if is_active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_active { bt.text } else { bt.text_muted })
                        .child(space.name.clone()),
                )
                .when_some(branch, |el, branch_name| {
                    el.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                bicons::icon(glyph::GitBranch)
                                    .size(px(10.5))
                                    .flex_none()
                                    .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .max_w(px(90.0))
                                    .truncate()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_muted)
                                    .child(branch_name),
                            ),
                    )
                })
                .when(total_spaces > 1 && confirming_delete, |el| {
                    el.child(
                        div()
                            .id(("titlebar-space-del-confirm", space_key))
                            .px(px(5.5))
                            .py(px(1.5))
                            .rounded(px(4.0))
                            .bg(bt.danger_strong)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.on_accent)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_delete_space(space_id, window, cx);
                                cx.stop_propagation();
                            }))
                            .child("Delete?"),
                    )
                })
                .when(total_spaces > 1 && !confirming_delete, |el| {
                    el.child(
                        div()
                            .id(("titlebar-space-close", space_key))
                            .size(px(15.0))
                            .rounded(px(4.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .opacity(0.0)
                            .group_hover(space_group, |s| s.opacity(1.0))
                            .hover(move |s| s.bg(close_hover))
                            .tooltip(|window, cx| {
                                Tooltip::text("Delete Workspace (click twice to confirm)", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request_delete_space(space_id, cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(10.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                })
                .into_any_element()
        })
        .collect();

    // When the sidebar is collapsed, show a subtle active-tab pill so the user keeps context
    let collapsed_thread_pill: Option<AnyElement> = (!sidebar_visible)
        .then(|| {
            let tab = active_space.and_then(|space| space.active_tab())?;
            let title = workspace.tab_collection_display_title(tab, cx);
            let pane_count = tab.root.pane_count();
            let icon = if pane_count > 1 {
                glyph::LayoutGrid
            } else {
                let desc = workspace.model.panes.get(&tab.focused_pane_id);
                let kind = workspace.tab_session_kind(tab, cx);
                pane_descriptor_glyph(desc, kind)
            };
            let hover_pill = bt.element_hover;
            Some(
                div()
                    .id("titlebar-collapsed-thread-pill")
                    .h(px(24.0))
                    .max_w(px(180.0))
                    .px(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_pill))
                    .tooltip(|window, cx| {
                        Tooltip::with_keystroke("Switch Tab or Command", "⌘K", window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        bicons::icon(icon)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(bt.text_muted)
                            .child(title),
                    )
                    .when(pane_count > 1, |el| {
                        el.child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(format!("{pane_count}p")),
                        )
                    })
                    .into_any_element(),
            )
        })
        .flatten();

    let tool_buttons: Vec<AnyElement> = WORKBENCH_TOOLS
        .iter()
        .map(|&(tool_id, tip_label, icon_bytes, shortcut)| {
            let git_stats = if tool_id == "git" {
                workspace.titlebar_diff_stats
            } else {
                None
            };
            let active = workspace.is_tool_open_in_active_tab(tool_id);
            let hover_bg = bt.element_hover;
            let tip_label = SharedString::from(tip_label);
            let tip_key = SharedString::from(shortcut);

            div()
                .id(SharedString::from(format!("titlebar-tool-{tool_id}")))
                .h(px(24.0))
                .min_w(px(24.0))
                .rounded(px(BezelTheme::control_radius()))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(active, |el| el.bg(bt.element_active))
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .tooltip(move |window, cx| {
                    Tooltip::with_keystroke(tip_label.clone(), tip_key.clone(), window, cx)
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    let force_split = matches!(event, ClickEvent::Mouse(m) if m.down.modifiers.alt);
                    match tool_id {
                        "files" => this.toggle_files_inspector(force_split, window, cx),
                        "editor" => this.open_or_focus_code_editor(force_split, window, cx),
                        "search" => this.toggle_search_inspector(force_split, window, cx),
                        "git" => this.toggle_git_panel(force_split, window, cx),
                        _ => {}
                    }
                    cx.stop_propagation();
                }))
                .child(bicons::icon(icon_bytes).size(px(13.0)).text_color(if active {
                    bt.text
                } else {
                    bt.text_muted
                }))
                .when_some(git_stats, |el, (add, del)| {
                    el.px(px(7.0))
                        .gap(px(5.0))
                        .font_family(bt.font_mono.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(div().text_color(bt.diff_add).child(format!("+{add}")))
                        .child(div().text_color(bt.diff_del).child(format!("-{del}")))
                })
                .into_any_element()
        })
        .collect();

    let inspector_group = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .self_center()
        .children(tool_buttons);

    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    let notif_tip = if unread_count > 0 {
        SharedString::from(format!("Notifications ({unread_count} unread)"))
    } else {
        SharedString::from("Notifications")
    };

    let traffic_light_inset = if window.is_fullscreen() {
        px(10.0)
    } else {
        // Keep physical macOS traffic-light clearance unscaled so titlebar controls
        // never collide with Close/Minimize/Zoom buttons when zoomed out.
        gpui::px(BezelTheme::TRAFFIC_LIGHT_INSET)
    };

    div()
        .id("titlebar")
        .h(px(BezelTheme::TITLEBAR_HEIGHT))
        .w_full()
        .flex_none()
        .font_family(bt.font_sans.clone())
        .bg(chrome_bg)
        .pr(px(10.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        // Left cluster: unbroken traffic-light drag zone + sidebar toggle + Space context + Tabs
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(
                    div()
                        .id("titlebar-traffic-light-drag")
                        .w(traffic_light_inset)
                        .h_full()
                        .flex_none()
                        .window_control_area(WindowControlArea::Drag)
                        .on_mouse_down(
                            MouseButton::Left,
                            |event: &MouseDownEvent, window, cx| {
                                if event.click_count >= 2 {
                                    window.zoom_window();
                                    cx.stop_propagation();
                                }
                            },
                        ),
                )
                .child(
                    titlebar_icon_btn(
                        "titlebar-toggle-sidebar",
                        glyph::PanelLeft,
                        sidebar_visible,
                        &bt,
                    )
                    .tooltip(move |window, cx| {
                        Tooltip::with_keystroke(
                            if sidebar_visible {
                                "Hide Sidebar"
                            } else {
                                "Show Sidebar"
                            },
                            "⌘B",
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sidebar(window, cx);
                        cx.stop_propagation();
                    })),
                )
                // Top-level Collections / Workspaces strip
                .child(
                    scroll::pane("titlebar-space-strip", scroll::Axes::Horizontal)
                        .h_full()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .children(space_pills),
                )
                .child(
                    div()
                        .id("titlebar-new-space")
                        .size(px(24.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| {
                            Tooltip::with_keystroke("New Workspace", "⌘N", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_space_modal(window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            bicons::icon(glyph::Plus)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        ),
                )
                // Active tab context pill when sidebar is collapsed
                .when_some(collapsed_thread_pill, |el, pill| {
                    el.child(bt.toolbar_separator().flex_none()).child(pill)
                }),
        )
        // Center drag spacer: always provides a protected draggable titlebar region with double-click zoom
        .child(
            div()
                .id("titlebar-center-drag-spacer")
                .flex_1()
                .min_w(px(36.0))
                .h_full()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        window.zoom_window();
                        cx.stop_propagation();
                    }
                }),
        )
        // Right cluster: global agent/attention pill, workbench tools, split controls, and utility controls
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .flex_none()
                .when_some(global_activity_pill, |el, pill| el.child(pill))
                .child(inspector_group)
                .child(bt.toolbar_separator())
                .child(
                    titlebar_icon_btn("action-split-right", glyph::Columns2, false, &bt)
                        .tooltip(|window, cx| {
                            Tooltip::with_keystroke("Split Right", "⌘D", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.split_focused_pane(SplitAxis::Horizontal, window, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    titlebar_icon_btn("action-split-down", glyph::Rows2, false, &bt)
                        .tooltip(|window, cx| {
                            Tooltip::with_keystroke("Split Down", "⌘⇧D", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.split_focused_pane(SplitAxis::Vertical, window, cx);
                            cx.stop_propagation();
                        })),
                )
                .child(bt.toolbar_separator())
                .child(
                    titlebar_icon_btn(
                        "action-toggle-mode",
                        if is_dark { glyph::Sun } else { glyph::Moon },
                        false,
                        &bt,
                    )
                    .tooltip(move |window, cx| {
                        Tooltip::text(
                            if is_dark {
                                "Switch to Light Mode"
                            } else {
                                "Switch to Dark Mode"
                            },
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next_mode = if is_dark {
                            AppearanceMode::Light
                        } else {
                            AppearanceMode::Dark
                        };
                        this.mutate_settings(|s| s.appearance_mode = next_mode, cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    titlebar_icon_btn(
                        "action-settings",
                        glyph::Settings,
                        settings_active,
                        &bt,
                    )
                    .tooltip(move |window, cx| {
                        if let Some(category) = app_settings.filter(|_| !settings_active) {
                            Tooltip::text(format!("Settings Studio · {}", category.sidebar_label()), window, cx)
                        } else {
                            Tooltip::with_keystroke("Settings Studio", "⌘,", window, cx)
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_settings(window, cx);
                        if let Some(category) = app_settings.filter(|_| !settings_active) {
                            this.select_settings_category(category, window, cx);
                        }
                        cx.stop_propagation();
                    })),
                )
                .child(
                    div()
                        .id("action-bell")
                        .relative()
                        .size(px(24.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(notifications_active, |el| el.bg(active_bg))
                        .when(!notifications_active, |el| el.hover(move |s| s.bg(hover_bg)))
                        .tooltip(move |window, cx| {
                            Tooltip::with_keystroke(notif_tip.clone(), "⌘⇧N", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_notifications(window, cx);
                            cx.stop_propagation();
                        }))
                        .child(bicons::icon(glyph::Bell).size(px(13.5)).text_color(
                            if notifications_active {
                                bt.text
                            } else if unread_count > 0 {
                                bt.warning
                            } else {
                                bt.text_muted
                            },
                        ))
                        .when(unread_count > 0, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(3.5))
                                    .right(px(3.5))
                                    .size(px(5.5))
                                    .rounded_full()
                                    .bg(bt.warning),
                            )
                        }),
                ),
        )
}

fn titlebar_icon_btn(
    id: &'static str,
    icon_bytes: &'static [u8],
    active: bool,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    div()
        .id(id)
        .size(px(24.0))
        .rounded(px(BezelTheme::control_radius()))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .child(
            bicons::icon(icon_bytes)
                .size(px(13.5))
                .text_color(if active { bt.text } else { bt.text_muted }),
        )
}

pub(crate) fn render_pane_launcher_popover(
    workspace: &WorkspaceView,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let card = popover::dismiss_on_out(
        popover::popover_card(bt)
            .id("titlebar-pane-launcher-card")
            .occlude()
            .w(px(236.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(popover::menu_heading(bt, "New Tab or Tool"))
            .child(pane_launcher_row(
                "pane-launcher-agent",
                glyph::Sparkles,
                format!(
                    "New {} Agent",
                    term_core::resolve_default_backend(
                        &cx.global::<AppThemeState>().settings.agent_config
                    )
                    .short_label()
                ),
                "⌘⇧A",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.spawn_new_agent_tab_in_active_space(window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-terminal",
                glyph::Terminal,
                "New Terminal",
                "⌘T",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.spawn_new_tab_in_active_space(window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-editor",
                glyph::Code,
                "Code Editor",
                "⌘⇧C",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.open_or_focus_code_editor(false, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-files",
                glyph::FolderTree,
                "File Explorer",
                "⌘⇧E",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.toggle_files_inspector(false, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-search",
                glyph::Search,
                "Project Search",
                "⌘⇧F",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.toggle_search_inspector(false, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-git",
                glyph::GitCommitHorizontal,
                "Git Panel",
                "⌘⇧S",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.toggle_git_panel(false, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-diff",
                glyph::FileDiff,
                "Git Diff",
                "⌘⇧G",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.open_git_diff(false, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-layouts",
                glyph::LayoutGrid,
                "Layouts & Quick Tasks",
                "",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.open_layouts_modal(
                        crate::workspace_view::LayoutsModalTab::Layouts,
                        false,
                        window,
                        cx,
                    );
                    cx.stop_propagation();
                }),
            ))
            .child(popover::divider(bt))
            .child(popover::menu_heading(bt, "Split Active Tab"))
            .child(pane_launcher_row(
                "pane-launcher-split-right",
                glyph::Columns2,
                "Split Right",
                "⌘D",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.split_focused_pane(SplitAxis::Horizontal, window, cx);
                    cx.stop_propagation();
                }),
            ))
            .child(pane_launcher_row(
                "pane-launcher-split-down",
                glyph::Rows2,
                "Split Down",
                "⌘⇧D",
                bt,
                cx.listener(|this, _, window, cx| {
                    popover::close_popup(this, cx, |v| &mut v.pane_launcher_popup);
                    this.split_focused_pane(SplitAxis::Vertical, window, cx);
                    cx.stop_propagation();
                }),
            )),
        |v| &mut v.pane_launcher_popup,
        cx,
    );

    popover::anchored_menu_below(
        "titlebar-pane-launcher-popover",
        card.into_any_element(),
        workspace.pane_launcher_popup.closing_since(),
    )
}

fn pane_launcher_row(
    id: &'static str,
    icon_bytes: &'static [u8],
    label: impl Into<SharedString>,
    shortcut: &'static str,
    bt: &BezelTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    popover::menu_row(bt, false, None)
        .id(id)
        .justify_between()
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(13.0))
                        .flex_none()
                        .text_color(bt.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(bt.text)
                        .whitespace_nowrap()
                        .child(label.into()),
                ),
        )
        .when(!shortcut.is_empty(), |el| {
            el.child(popover::kbd_hint(bt, shortcut))
        })
        .into_any_element()
}

fn render_tab_activity(
    tab_key: u64,
    state: &ActivityState,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    match state {
        ActivityState::NeedsAttention { .. } => Some(status_dot(bt.warning).into_any_element()),
        ActivityState::Working => Some(
            loaders::mini_gradient_spinner(
                SharedString::from(format!("titlebar-tab-spin-{tab_key}")),
                2.0,
                Painter::of(cx),
                cx,
            )
            .into_any_element(),
        ),
        ActivityState::Exited(_) => Some(status_dot(bt.danger).into_any_element()),
        ActivityState::Idle => None,
    }
}

#[cfg(test)]
mod tests {
    use super::WORKBENCH_TOOLS;
    use std::collections::HashSet;

    #[test]
    fn workbench_tools_expose_core_tools_with_unique_shortcuts() {
        assert!(WORKBENCH_TOOLS.iter().any(|&(id, _, _, shortcut)| {
            (id, shortcut) == ("files", "⌘⇧E")
        }));
        assert!(WORKBENCH_TOOLS.iter().any(|&(id, _, _, shortcut)| {
            (id, shortcut) == ("editor", "⌘⇧C")
        }));
        assert!(WORKBENCH_TOOLS.iter().any(|&(id, _, _, shortcut)| {
            (id, shortcut) == ("search", "⌘⇧F")
        }));
        assert!(WORKBENCH_TOOLS.iter().any(|&(id, label, _, shortcut)| {
            (id, label, shortcut) == ("git", "Toggle Git Panel", "⌘⇧S")
        }));
        let unique_shortcuts: HashSet<&str> =
            WORKBENCH_TOOLS.iter().map(|&(_, _, _, sc)| sc).collect();
        assert_eq!(unique_shortcuts.len(), WORKBENCH_TOOLS.len());
    }
}
