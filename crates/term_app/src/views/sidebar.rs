use crate::theme::{AppThemeState, px};
use crate::views::titlebar::render_pane_launcher_popover;
use crate::workspace_view::WorkspaceView;
use bezel::icons::{self as bicons, glyph};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Axis, ClickEvent, Context, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, rgba,
};
use std::collections::HashMap;
use term_core::{ActivityState, PaneDescriptor, PaneId, SessionKind, Space};

#[derive(Clone, Copy)]
pub struct DraggedSidebar;

pub fn render_sidebar(
    workspace: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let bt = BezelTheme::of(cx).clone();
    let settings = cx.global::<AppThemeState>().settings.clone();
    let is_dark = bt.appearance.is_dark();
    let vibrant_shell = bt.vibrancy && settings.window_opacity < 0.99;

    let filter_query = workspace.filter_input.read(cx).value().to_string();
    let filter_trimmed = filter_query.trim();
    let filter_lower = filter_trimmed.to_ascii_lowercase();
    let filter_active = !filter_lower.is_empty();
    let show_filter_bar = workspace.sidebar_filter_open || filter_active;
    let active_primary = workspace.active_primary_view.clone();

    // Inherit the seamless frosted-glass shell from root when vibrancy is active
    let sidebar_bg = if vibrant_shell {
        gpui::transparent_black()
    } else {
        bt.surface
    };

    // Luminous frosted glass surfaces calibrated for Light & Dark modes
    let hover_glass: Hsla = if is_dark {
        rgba(0xffffff0d).into()
    } else {
        rgba(0x0000000a).into()
    };
    let active_pill_bg: Hsla = bt.element_active;
    let action_hover_bg: Hsla = if is_dark {
        rgba(0xffffff18).into()
    } else {
        rgba(0x00000012).into()
    };
    let status_ring_color: Hsla = if is_dark {
        rgba(0x11151dff).into()
    } else {
        bt.surface
    };

    let Some(space) = workspace.model.active_space() else {
        return div()
            .w(px(workspace.model.sidebar_width))
            .h_full()
            .flex_none()
            .bg(sidebar_bg);
    };

    let space_id = space.id;
    let space_name = space.name.clone();
    let total_threads = space.tabs.len();
    let git_branch = space.git.as_ref().and_then(|g| g.branch.clone());
    let is_remote = is_remote_ssh_space(space, &workspace.model.panes);
    let launcher_open = workspace.pane_launcher_popup.is_open();
    let launcher_showing = workspace.pane_launcher_popup.get().is_some();

    let mut thread_items: Vec<AnyElement> = Vec::with_capacity(space.tabs.len());

    for (index, tab) in space.tabs.iter().enumerate() {
        let tab_id = tab.id;
        let tab_key = tab_id.0.as_u64_pair().0;
        let pane_ids = tab.pane_ids();
        let pane_count = pane_ids.len();
        let is_group = pane_count > 1;
        let title = workspace.tab_collection_display_title(tab, cx);

        if filter_active {
            let group_matches = title.to_ascii_lowercase().contains(&filter_lower);
            let child_matches = pane_ids.iter().any(|pid| {
                workspace
                    .pane_display_title(*pid, cx)
                    .to_ascii_lowercase()
                    .contains(&filter_lower)
            });
            if !group_matches && !child_matches {
                continue;
            }
        }

        let tab_group_name = SharedString::from(format!("tab-row-grp-{tab_key}"));
        let is_active_tab = active_primary.is_none() && space.active_tab_id == Some(tab_id);
        let tab_activity = workspace.activity.tab_state(tab);
        let is_renaming = workspace.renaming_tab == Some(tab_id);
        let is_group_expanded = is_group && !workspace.collapsed_pane_groups.contains(&tab_id);
        let shortcut_hint = (index < 9).then(|| format!("⌘{}", index + 1));

        let kind_glyph = if is_group {
            glyph::LayoutGrid
        } else {
            let focused_desc = workspace.model.panes.get(&tab.focused_pane_id);
            let kind = workspace.tab_session_kind(tab, cx);
            pane_descriptor_glyph(focused_desc, kind)
        };
        let dot_color = activity_dot_color(&tab_activity, &bt);

        let row = div()
            .id(("tab-pill", tab_key))
            .group(tab_group_name.clone())
            .w_full()
            .h(px(32.0))
            .px(px(8.0))
            .rounded(px(8.0))
            .when(is_active_tab, |el| el.bg(active_pill_bg))
            .when(!is_active_tab, |el| el.hover(move |s| s.bg(hover_glass)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    this.close_tab(space_id, tab_id, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let is_double = match event {
                    ClickEvent::Mouse(mouse) => {
                        mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                    }
                    _ => false,
                };
                if is_double {
                    this.begin_rename_tab(tab_id, window, cx);
                } else {
                    this.select_tab(space_id, tab_id, window, cx);
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(is_group, |el| {
                        el.child(
                            div()
                                .id(("tab-group-toggle", tab_key))
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(action_hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_pane_group_expanded(tab_id, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(if is_group_expanded {
                                        glyph::ChevronDown
                                    } else {
                                        glyph::ChevronRight
                                    })
                                    .size(px(10.5))
                                    .text_color(bt.text_faint),
                                ),
                        )
                    })
                    // Clean borderless icon with overlaid bottom-right live status dot
                    .child(
                        div()
                            .relative()
                            .size(px(18.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(bicons::icon(kind_glyph).size(px(13.0)).text_color(
                                if is_active_tab {
                                    bt.text
                                } else {
                                    bt.text_muted
                                },
                            ))
                            .when_some(dot_color, |badge, color| {
                                badge.child(
                                    div()
                                        .absolute()
                                        .bottom(px(-2.0))
                                        .right(px(-2.0))
                                        .size(px(7.5))
                                        .rounded_full()
                                        .bg(color)
                                        .border_1()
                                        .border_color(status_ring_color),
                                )
                            }),
                    )
                    .child(if is_renaming {
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.ring)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(workspace.rename_input.clone())
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(if is_active_tab {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_active_tab {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .truncate()
                            .child(title)
                            .into_any_element()
                    }),
            )
            .when(!is_renaming, |el| {
                let grp = tab_group_name.clone();
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .flex_none()
                        .when(is_group, |inner| {
                            inner.child(
                                div()
                                    .px(px(4.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(bt.surface_overlay.opacity(0.6))
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(format!("{pane_count}p")),
                            )
                        })
                        .when_some(shortcut_hint, |inner, badge| {
                            inner.child(
                                div()
                                    .font_family(bt.font_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child(badge),
                            )
                        })
                        .child(
                            div()
                                .id(("tab-close", tab_key))
                                .size(px(18.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(!is_active_tab, |btn| {
                                    btn.opacity(0.0).group_hover(grp, |s| s.opacity(1.0))
                                })
                                .hover(move |s| s.bg(action_hover_bg))
                                .tooltip(|window, cx| {
                                    Tooltip::with_keystroke("Close Thread", "⌘⇧W", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_tab(space_id, tab_id, window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                )
            });

        if is_group_expanded {
            let mut child_rows: Vec<AnyElement> = Vec::with_capacity(pane_ids.len());
            for pane_id in pane_ids {
                let pane_key = pane_id.0.as_u64_pair().0;
                let pane_row_group = SharedString::from(format!("pane-child-grp-{pane_key}"));
                let is_focused_pane = is_active_tab && tab.focused_pane_id == pane_id;
                let pane_title = workspace.pane_display_title(pane_id, cx);
                let pane_desc = workspace.model.panes.get(&pane_id);
                let pane_kind = workspace.pane_session_kind(pane_id, cx);
                let pane_glyph = pane_descriptor_glyph(pane_desc, pane_kind);
                let pane_state = workspace.activity.pane_state(pane_id);
                let pane_dot = activity_dot_color(&pane_state, &bt);

                child_rows.push(
                    div()
                        .id(("sidebar-child-pane", pane_key))
                        .group(pane_row_group.clone())
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .when(is_focused_pane, |el| el.bg(hover_glass))
                        .when(!is_focused_pane, |el| el.hover(move |s| s.bg(hover_glass)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_tab(space_id, tab_id, window, cx);
                            this.jump_to_pane(pane_id, window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .relative()
                                        .size(px(15.0))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            bicons::icon(pane_glyph).size(px(11.5)).text_color(
                                                if is_focused_pane {
                                                    bt.text
                                                } else {
                                                    bt.text_faint
                                                },
                                            ),
                                        )
                                        .when_some(pane_dot, |badge, color| {
                                            badge.child(
                                                div()
                                                    .absolute()
                                                    .bottom(px(-1.5))
                                                    .right(px(-1.5))
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(color)
                                                    .border_1()
                                                    .border_color(status_ring_color),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .font_weight(if is_focused_pane {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_focused_pane {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .child(pane_title),
                                ),
                        )
                        .child(
                            div()
                                .id(("sidebar-child-pane-close", pane_key))
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.0)
                                .group_hover(pane_row_group, |s| s.opacity(1.0))
                                .hover(move |s| s.bg(action_hover_bg))
                                .cursor_pointer()
                                .tooltip(|window, cx| {
                                    Tooltip::text("Close Pane from Group", window, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.close_specific_pane(pane_id, window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(9.5))
                                        .text_color(bt.text_faint),
                                ),
                        )
                        .into_any_element(),
                );
            }

            thread_items.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(row)
                    .child(
                        div()
                            .w_full()
                            .pl(px(18.0))
                            .child(
                                div()
                                    .w_full()
                                    .pl(px(6.0))
                                    .border_l_1()
                                    .border_color(bt.border_faint)
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .children(child_rows),
                            ),
                    )
                    .into_any_element(),
            );
        } else {
            thread_items.push(row.into_any_element());
        }
    }

    let has_matching_items = !thread_items.is_empty();

    div()
        .relative()
        .w(px(workspace.model.sidebar_width))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .font_family(bt.font_sans.clone())
        .bg(sidebar_bg)
        // Active Collection Header (title, branch, search toggle, + new thread/app launcher)
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(10.0))
                .pt(px(10.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .when(is_remote, |el| {
                                    el.child(
                                        bicons::icon(glyph::Server)
                                            .size(px(11.0))
                                            .flex_none()
                                            .text_color(bt.accent),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(space_name),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .child(total_threads.to_string()),
                                ),
                        )
                        .when_some(git_branch, |el, branch| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .min_w_0()
                                    .child(
                                        bicons::icon(glyph::GitBranch)
                                            .size(px(10.0))
                                            .flex_none()
                                            .text_color(bt.text_faint),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(bt.text_faint)
                                            .child(branch),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id("sidebar-filter-toggle")
                                .size(px(22.0))
                                .rounded(px(5.0))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(show_filter_bar, |el| el.bg(active_pill_bg))
                                .when(!show_filter_bar, |el| el.hover(move |s| s.bg(hover_glass)))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Filter Threads & Apps", window, cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_sidebar_filter(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::Search)
                                        .size(px(11.5))
                                        .text_color(if show_filter_bar {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .h(px(22.0))
                                        .rounded(px(5.0))
                                        .border_1()
                                        .border_color(if launcher_open {
                                            bt.border_faint
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .bg(if launcher_open {
                                            bt.surface_raised
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .flex()
                                        .items_center()
                                        .child(
                                            div()
                                                .id("sidebar-new-tab")
                                                .h(px(20.0))
                                                .w(px(20.0))
                                                .rounded_l(px(4.0))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_glass))
                                                .tooltip(|window, cx| {
                                                    Tooltip::with_keystroke(
                                                        "New Terminal Thread",
                                                        "⌘T",
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    if this.pane_launcher_popup.is_open() {
                                                        popover::close_popup(this, cx, |v| {
                                                            &mut v.pane_launcher_popup
                                                        });
                                                    }
                                                    this.spawn_new_tab_in_active_space(window, cx);
                                                    cx.stop_propagation();
                                                }))
                                                .child(
                                                    bicons::icon(glyph::Plus)
                                                        .size(px(12.0))
                                                        .text_color(bt.text_muted),
                                                ),
                                        )
                                        .child(popover::trigger_press(
                                            div()
                                                .id("sidebar-pane-launcher-trigger")
                                                .h(px(20.0))
                                                .w(px(15.0))
                                                .rounded_r(px(4.0))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .when(launcher_open, |el| el.bg(active_pill_bg))
                                                .when(!launcher_open, |el| {
                                                    el.hover(move |s| s.bg(hover_glass))
                                                })
                                                .tooltip(|window, cx| {
                                                    Tooltip::text(
                                                        "New Thread, App, or Split Group",
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if this
                                                        .pane_launcher_popup
                                                        .take_press_was_open()
                                                    {
                                                        popover::close_popup(this, cx, |v| {
                                                            &mut v.pane_launcher_popup
                                                        });
                                                    } else {
                                                        this.pane_launcher_popup.open(());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(
                                                    bicons::icon(glyph::ChevronDown)
                                                        .size(px(10.0))
                                                        .text_color(if launcher_open {
                                                            bt.text
                                                        } else {
                                                            bt.text_muted
                                                        }),
                                                ),
                                            |v| &mut v.pane_launcher_popup,
                                            cx,
                                        )),
                                )
                                .when(launcher_showing, |el| {
                                    el.child(render_pane_launcher_popover(
                                        workspace, &bt, &settings, cx,
                                    ))
                                }),
                        ),
                ),
        )
        // Open, breathable list of Threads & Pane Groupings for the active workspace
        .child(
            scroll::Viewport::new(
                "sidebar-spaces-viewport",
                div()
                    .id("sidebar-spaces-list")
                    .size_full()
                    .px(px(8.0))
                    .pt(px(2.0))
                    .pb(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .when(has_matching_items, |el| el.children(thread_items))
                    .when(!has_matching_items, |el| {
                        el.child(
                            div()
                                .px(px(10.0))
                                .py(px(16.0))
                                .text_size(px(12.0))
                                .text_color(bt.text_muted)
                                .child(if filter_active {
                                    format!("No threads match \"{filter_trimmed}\"")
                                } else {
                                    "No threads yet".to_string()
                                }),
                        )
                    }),
                Axis::Vertical,
            )
            .track_scroll(&workspace.sidebar_scroll_handle)
            .fill(),
        )
        // Whisper-quiet footer: inline filter (when open) + New Agent CTA
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(10.0))
                .pb(px(10.0))
                .pt(px(4.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when(show_filter_bar, |el| {
                    el.child(
                        div()
                            .id("filter-tabs-shell")
                            .w_full()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(7.0))
                            .bg(active_pill_bg)
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Search)
                                    .size(px(11.5))
                                    .flex_none()
                                    .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .child(workspace.filter_input.clone()),
                            )
                            .child(
                                div()
                                    .id("clear-filter-btn")
                                    .size(px(16.0))
                                    .rounded(px(4.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(action_hover_bg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_filter(window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(10.0))
                                            .text_color(bt.text_muted),
                                    ),
                            ),
                    )
                })
                .child(
                    div()
                        .id("new-agent-sidebar-btn")
                        .w_full()
                        .h(px(30.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .bg(bt.accent.opacity(0.12))
                        .border_1()
                        .border_color(bt.accent.opacity(0.26))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover({
                            let accent_hover = bt.accent.opacity(0.20);
                            move |s| s.bg(accent_hover)
                        })
                        .tooltip(|window, cx| {
                            Tooltip::with_keystroke("New Emu Agent Thread", "⌘⇧A", window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.spawn_new_agent_tab_in_active_space(window, cx);
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    bicons::icon(glyph::Sparkles)
                                        .size(px(12.5))
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .child("New Agent"),
                                ),
                        )
                        .child(
                            div()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child("⌘⇧A"),
                        ),
                ),
        )
}

fn activity_dot_color(state: &ActivityState, bt: &BezelTheme) -> Option<Hsla> {
    match state {
        ActivityState::Working => Some(bt.success),
        ActivityState::NeedsAttention { .. } => Some(bt.warning),
        ActivityState::Exited(_) => Some(bt.danger),
        ActivityState::Idle => None,
    }
}

pub(crate) fn pane_descriptor_glyph(
    desc: Option<&PaneDescriptor>,
    fallback_kind: SessionKind,
) -> &'static [u8] {
    match desc {
        Some(PaneDescriptor::Agent { .. }) => glyph::Sparkles,
        Some(PaneDescriptor::FileExplorer { .. }) => glyph::FolderTree,
        Some(PaneDescriptor::Worktrees { .. }) => glyph::GitBranch,
        Some(PaneDescriptor::Kanban { .. }) => glyph::Kanban,
        Some(PaneDescriptor::DiffView { .. }) => glyph::FileDiff,
        Some(PaneDescriptor::SourceControl { .. }) => glyph::GitCommitHorizontal,
        Some(PaneDescriptor::CodeEditor { .. }) => glyph::Code,
        Some(PaneDescriptor::ProjectSearch { .. }) => glyph::Search,
        Some(PaneDescriptor::Browser { .. }) => glyph::Globe,
        Some(PaneDescriptor::MarkdownEditor { .. }) => glyph::FileText,
        Some(PaneDescriptor::DesignStudio { .. }) => glyph::LayoutGrid,
        Some(PaneDescriptor::Whiteboard { .. }) => glyph::Pencil,
        Some(PaneDescriptor::ApiClient { .. }) => glyph::Send,
        Some(PaneDescriptor::DbClient { .. }) => glyph::Database,
        Some(PaneDescriptor::Inbox { .. }) => glyph::Inbox,
        Some(PaneDescriptor::Automations { .. }) => glyph::Zap,
        Some(PaneDescriptor::SurfaceExtension { .. }) => glyph::Puzzle,
        Some(PaneDescriptor::Terminal { .. }) | None => match fallback_kind {
            SessionKind::Agent => glyph::Sparkles,
            SessionKind::Editor => glyph::Code,
            SessionKind::Server => glyph::Server,
            SessionKind::Shell | SessionKind::Generic => glyph::Terminal,
        },
    }
}

pub(crate) fn is_remote_ssh_space(
    space: &Space,
    panes: &HashMap<PaneId, PaneDescriptor>,
) -> bool {
    if space.name.starts_with("ssh:") {
        return true;
    }
    space.tabs.iter().any(|tab| {
        tab.pane_ids().into_iter().any(|pane_id| {
            matches!(
                panes.get(&pane_id),
                Some(PaneDescriptor::Terminal {
                    command: Some(cmd),
                    ..
                }) if cmd
                    .first()
                    .is_some_and(|bin| bin == "ssh" || bin.ends_with("/ssh"))
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{is_remote_ssh_space, pane_descriptor_glyph};
    use bezel::icons::glyph;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use term_core::{AgentBackend, PaneDescriptor, PaneId, SessionKind, Space, Tab};

    #[test]
    fn whiteboard_descriptor_uses_pencil_glyph() {
        let desc = PaneDescriptor::whiteboard(PathBuf::from("/tmp"), None);
        assert_eq!(
            pane_descriptor_glyph(Some(&desc), SessionKind::Shell),
            glyph::Pencil
        );
    }

    #[test]
    fn api_and_db_client_descriptors_use_distinct_glyphs() {
        let api_desc = PaneDescriptor::api_client(PathBuf::from("/tmp"));
        assert_eq!(
            pane_descriptor_glyph(Some(&api_desc), SessionKind::Shell),
            glyph::Send
        );
        let db_desc = PaneDescriptor::db_client(PathBuf::from("/tmp"), None);
        assert_eq!(
            pane_descriptor_glyph(Some(&db_desc), SessionKind::Shell),
            glyph::Database
        );
    }

    #[test]
    fn pi_agent_descriptor_uses_sparkles_glyph() {
        let desc = PaneDescriptor::agent(PathBuf::from("/tmp"), AgentBackend::Emu);
        assert_eq!(
            pane_descriptor_glyph(Some(&desc), SessionKind::Agent),
            glyph::Sparkles
        );
    }

    #[test]
    fn detects_ssh_spaces_by_name_or_pane_command() {
        let mut panes = HashMap::new();
        let ssh_space = Space::new("ssh:prod-box", PathBuf::from("/tmp"), None);
        assert!(is_remote_ssh_space(&ssh_space, &panes));

        let mut custom_named_ssh = Space::new("Production", PathBuf::from("/tmp"), None);
        let pane_id = PaneId::new();
        custom_named_ssh.tabs.push(Tab::new(pane_id));
        panes.insert(
            pane_id,
            PaneDescriptor::Terminal {
                cwd: PathBuf::from("/tmp"),
                shell: None,
                command: Some(vec!["ssh".to_string(), "ubuntu@prod".to_string()]),
            },
        );
        assert!(is_remote_ssh_space(&custom_named_ssh, &panes));

        let local_space = Space::new("term-emu", PathBuf::from("/tmp"), None);
        assert!(!is_remote_ssh_space(&local_space, &panes));
    }
}
