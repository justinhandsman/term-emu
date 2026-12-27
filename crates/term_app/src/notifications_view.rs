use crate::motion::{popover_transition, sample_presence, sheet_transition};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, popover_shadows, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use term_core::{
    AgentNotification, AppearanceMode, LayoutMode, NotificationFilter, NotificationKind,
    WindowMaterial, format_relative_time, now_unix_ms,
};

pub fn kind_color(kind: NotificationKind, kt: &gpui_kit::component::Theme, tokens: &ThemeTokens) -> Hsla {
    match kind {
        NotificationKind::NeedsInput => kt.warning,
        NotificationKind::Completed => kt.success,
        NotificationKind::Error => kt.danger,
        NotificationKind::Info => tokens.accent,
    }
}

pub fn kind_icon(kind: NotificationKind, has_agent: bool) -> IconName {
    match kind {
        NotificationKind::NeedsInput => IconName::TriangleAlert,
        NotificationKind::Completed => IconName::CircleCheck,
        NotificationKind::Error => IconName::CircleX,
        NotificationKind::Info if has_agent => IconName::Bot,
        NotificationKind::Info => IconName::BellRing,
    }
}

/// Renders up to 3 active floating agent notification toasts in the top-right corner,
/// offset cleanly beneath the top bar in Studio/Float layouts.
pub fn render_notification_toasts(
    shell: &ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let settings = cx.global::<AppThemeState>().settings.clone();
    if !settings.notifications.enabled
        || settings.notifications.do_not_disturb
        || !settings.notifications.in_app_toasts
    {
        let _ = sample_presence(
            "notif-toast-stack-presence",
            false,
            popover_transition(),
            window,
            cx,
        );
        return None;
    }

    let now = now_unix_ms();
    let toasts = shell.notifications.visible_toasts(
        now,
        settings.notifications.sticky_needs_input,
        3,
    );
    let slide_t = sample_presence(
        "notif-toast-stack-presence",
        !toasts.is_empty(),
        popover_transition(),
        window,
        cx,
    )
    .progress
    .clamp(0.0, 1.0);
    if toasts.is_empty() {
        return None;
    }

    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let layout = settings.layout;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();

    let card_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0D1014), 0.28)
            .opacity(if is_solid { 1.0 } else { 0.94 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.11)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.08)
    } else {
        Hsla::black().opacity(0.055)
    };

    let top_offset = match layout {
        LayoutMode::Studio => 48.0,
        LayoutMode::Deck => 44.0,
        LayoutMode::Float => 56.0,
        LayoutMode::Zen => {
            if shell.zen_bar_open {
                56.0
            } else {
                14.0
            }
        }
        LayoutMode::Rail | LayoutMode::Dock | LayoutMode::Focus | LayoutMode::Edge => 14.0,
    };
    let right_offset = if layout == LayoutMode::Edge {
        242.0
    } else {
        14.0
    };

    let cards: Vec<AnyElement> = toasts
        .into_iter()
        .map(|n: &AgentNotification| {
            let nid = n.id;
            let accent = kind_color(n.kind, &kt, &tokens);
            let icon = kind_icon(n.kind, n.agent.is_some());
            let source_label: SharedString = n
                .agent
                .clone()
                .unwrap_or_else(|| n.origin.label().to_string())
                .into();
            let tab_meta: Option<SharedString> = n.tab_label.clone().map(Into::into);
            let title: SharedString = n.title.clone().into();
            let body: SharedString = n.body.clone().into();
            let rel: SharedString = format_relative_time(n.created_at_ms, now).into();
            let has_target = n.pane_id.is_some() || n.tab_id.is_some();

            div()
                .id(SharedString::from(format!("notif-toast-{}", nid.0)))
                .w(px(336.0))
                .rounded(px(12.0))
                .overflow_hidden()
                .bg(card_bg)
                .border_1()
                .border_color(if n.kind == NotificationKind::NeedsInput {
                    accent.opacity(0.45)
                } else {
                    card_rim
                })
                .shadow(popover_shadows(is_dark))
                .flex()
                .flex_row()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_notification(nid, window, cx);
                    cx.stop_propagation();
                }))
                // Concentric inset semantic severity bar (never bleeds past rounded card corners)
                .child(
                    div()
                        .pl(px(6.0))
                        .py(px(10.0))
                        .flex_none()
                        .flex()
                        .child(div().w(px(3.0)).h_full().rounded_full().bg(accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(9.0))
                        .pr(px(12.0))
                        .py(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        // Top metadata line: icon + agent + tab + timestamp + dismiss button
                        .child(
                            div()
                                .w_full()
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
                                        .child(
                                            Icon::new(icon)
                                                .size(px(13.5))
                                                .flex_none()
                                                .text_color(accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(accent)
                                                .truncate()
                                                .child(source_label),
                                        )
                                        .when_some(tab_meta, |d, tm| {
                                            d.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .truncate()
                                                    .child(format!("· {tm}")),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .flex_none()
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_faint)
                                                .child(rel),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "notif-toast-dismiss-{}",
                                                    nid.0
                                                )))
                                                .w(px(20.0))
                                                .h(px(20.0))
                                                .rounded(px(5.0))
                                                .hover(move |s| s.bg(hover_bg))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.dismiss_notification_toast(nid, cx);
                                                    cx.stop_propagation();
                                                }))
                                                .child(
                                                    Icon::new(IconName::X)
                                                        .size(px(11.0))
                                                        .text_color(tokens.text_faint),
                                                ),
                                        ),
                                ),
                        )
                        // Title
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .truncate()
                                .child(title),
                        )
                        // Body preview
                        .when(!body.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(16.0))
                                    .text_color(tokens.text_muted)
                                    .child(body),
                            )
                        })
                        // Quiet jump hint when clickable
                        .when(has_target, |d| {
                            d.child(
                                div()
                                    .pt(px(2.0))
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .child("Click to jump to pane"),
                            )
                        }),
                )
                .into_any_element()
        })
        .collect();

    Some(
        div()
            .id("notif-toast-stack")
            .absolute()
            .top(px(top_offset + (1.0 - slide_t) * 6.0))
            .right(px(right_offset))
            .opacity(slide_t)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(cards)
            .into_any_element(),
    )
}

/// Renders the frosted-glass Notification Center popover (`⇧⌘N` or Bell button).
pub fn render_notification_center(
    shell: &ShellView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let pres = sample_presence(
        "notif-center-presence",
        open,
        sheet_transition(),
        window,
        cx,
    );
    if !pres.should_render() {
        return None;
    }

    let open_t = pres.progress.clamp(0.0, 1.0);
    let settings = cx.global::<AppThemeState>().settings.clone();
    let is_dark = matches!(settings.appearance_mode, AppearanceMode::Dark);
    let is_solid = settings.window_material == WindowMaterial::Solid;
    let dnd = settings.notifications.do_not_disturb;
    let layout = settings.layout;
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();

    let card_bg = if is_dark {
        mix_hsla(tokens.surface_dialog, rgb_hex(0x0D1014), 0.28)
            .opacity(if is_solid { 1.0 } else { 0.94 })
    } else {
        tokens
            .surface_dialog
            .opacity(if is_solid { 1.0 } else { 0.96 })
    };
    let card_rim = if is_dark {
        Hsla::white().opacity(0.115)
    } else {
        Hsla::black().opacity(0.11)
    };
    let hairline = if is_dark {
        Hsla::white().opacity(0.075)
    } else {
        Hsla::black().opacity(0.075)
    };
    let hover_bg = if is_dark {
        Hsla::white().opacity(0.075)
    } else {
        Hsla::black().opacity(0.05)
    };
    let active_pill_bg = if is_dark {
        Hsla::white().opacity(0.11)
    } else {
        Hsla::black().opacity(0.07)
    };

    let filter = shell.notification_filter;
    let unread_total = shell.notifications.unread_count();
    let total_count = shell.notifications.items().len();
    let now = now_unix_ms();

    let filtered: Vec<&AgentNotification> = shell
        .notifications
        .items()
        .iter()
        .filter(|n| filter.matches(n))
        .collect();

    let connected_hooks = shell
        .agent_hook_statuses
        .iter()
        .filter(|h| h.installed)
        .count();

    let header_icon_btn = |id: &'static str,
                           icon: IconName,
                           tip: &'static str,
                           active: bool,
                           on_click: Box<dyn Fn(&mut ShellView, &mut Window, &mut Context<ShellView>)>| {
        div()
            .id(id)
            .w(px(26.0))
            .h(px(26.0))
            .rounded(px(6.5))
            .when(active, |d| d.bg(active_pill_bg))
            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                on_click(this, window, cx);
                cx.stop_propagation();
            }))
            .child(Icon::new(icon).size(px(13.5)).text_color(if active {
                tokens.accent
            } else {
                tokens.text_muted
            }))
    };

    let rows: Vec<AnyElement> = filtered
        .iter()
        .map(|n| {
            let nid = n.id;
            let accent = kind_color(n.kind, &kt, &tokens);
            let icon = kind_icon(n.kind, n.agent.is_some());
            let unread = !n.read;
            let source: SharedString = n
                .agent
                .clone()
                .unwrap_or_else(|| n.origin.label().to_string())
                .into();
            let tab_meta: Option<SharedString> = n.tab_label.clone().map(Into::into);
            let title: SharedString = n.title.clone().into();
            let body: SharedString = n.body.clone().into();
            let rel: SharedString = format_relative_time(n.created_at_ms, now).into();

            div()
                .id(SharedString::from(format!("notif-row-{}", nid.0)))
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(9.0))
                .when(unread, |d| {
                    d.bg(if is_dark {
                        Hsla::white().opacity(0.045)
                    } else {
                        Hsla::black().opacity(0.03)
                    })
                })
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_start()
                .gap(px(10.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_notification(nid, window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .mt(px(2.0))
                        .w(px(24.0))
                        .h(px(24.0))
                        .flex_none()
                        .rounded(px(7.0))
                        .bg(accent.opacity(if is_dark { 0.16 } else { 0.12 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(icon).size(px(13.0)).text_color(accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            div()
                                .w_full()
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
                                        .gap(px(5.0))
                                        .when(unread, |d| {
                                            d.child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(accent),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if unread {
                                                    accent
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .truncate()
                                                .child(source),
                                        )
                                        .when_some(tab_meta, |d, tm| {
                                            d.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(tokens.text_faint)
                                                    .truncate()
                                                    .child(format!("· {tm}")),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .flex_none()
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_faint)
                                                .child(rel),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "notif-row-del-{}",
                                                    nid.0
                                                )))
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(4.5))
                                                .hover(move |s| s.bg(active_pill_bg))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.remove_notification(nid, cx);
                                                    cx.stop_propagation();
                                                }))
                                                .child(
                                                    Icon::new(IconName::X)
                                                        .size(px(10.0))
                                                        .text_color(tokens.text_faint),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if unread {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(tokens.text)
                                .truncate()
                                .child(title),
                        )
                        .when(!body.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(16.0))
                                    .text_color(tokens.text_muted)
                                    .child(body),
                            )
                        }),
                )
                .into_any_element()
        })
        .collect();

    let card = div()
        .id("notif-center-card")
        .w(px(390.0))
        .max_h(px(520.0))
        .rounded(px(15.0))
        .overflow_hidden()
        .opacity(open_t)
        .bg(card_bg)
        .border_1()
        .border_color(card_rim)
        .shadow(popover_shadows(is_dark))
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // Header
        .child(
            div()
                .px(px(14.0))
                .py(px(11.0))
                .border_b_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child("Notifications"),
                        )
                        .when(unread_total > 0, |d| {
                            d.child(
                                div()
                                    .px(px(6.5))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .bg(tokens.accent.opacity(0.16))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(format!("{unread_total}")),
                            )
                        })
                        .when(dnd, |d| {
                            d.child(
                                div()
                                    .px(px(6.0))
                                    .h(px(18.0))
                                    .rounded_full()
                                    .bg(kt.warning.opacity(0.16))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(kt.warning)
                                    .child("Muted"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(header_icon_btn(
                            "notif-dnd-btn",
                            if dnd { IconName::BellOff } else { IconName::Bell },
                            if dnd {
                                "Unmute notifications"
                            } else {
                                "Mute notifications (Do Not Disturb)"
                            },
                            dnd,
                            Box::new(|this, _, cx| this.toggle_do_not_disturb(cx)),
                        ))
                        .when(unread_total > 0, |d| {
                            d.child(header_icon_btn(
                                "notif-mark-all-btn",
                                IconName::CheckCheck,
                                "Mark all read",
                                false,
                                Box::new(|this, _, cx| this.mark_all_notifications_read(cx)),
                            ))
                        })
                        .when(total_count > 0, |d| {
                            d.child(header_icon_btn(
                                "notif-clear-all-btn",
                                IconName::Trash,
                                "Clear all notifications",
                                false,
                                Box::new(|this, _, cx| this.clear_all_notifications(cx)),
                            ))
                        })
                        .child(header_icon_btn(
                            "notif-hooks-settings-btn",
                            IconName::Plug,
                            "Agent hook settings",
                            false,
                            Box::new(|this, w, cx| this.open_notification_settings(w, cx)),
                        )),
                ),
        )
        // Filter strip
        .child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(NotificationFilter::ALL.iter().map(|&f| {
                    let active = f == filter;
                    div()
                        .id(SharedString::from(format!("notif-flt-{}", f.label())))
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded_full()
                        .when(active, |d| {
                            d.bg(active_pill_bg)
                                .border_1()
                                .border_color(tokens.accent.opacity(0.45))
                        })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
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
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.notification_filter = f;
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(f.label())
                })),
        )
        // Notification list or empty state
        .child(if rows.is_empty() {
            div()
                .px(px(20.0))
                .py(px(30.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(10.0))
                        .bg(tokens.accent.opacity(0.12))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Bot)
                                .size(px(18.0))
                                .text_color(tokens.accent),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(if total_count == 0 {
                            "No agent alerts yet"
                        } else {
                            "No alerts match this filter"
                        }),
                )
                .child(
                    div()
                        .max_w(px(290.0))
                        .text_size(px(11.5))
                        .line_height(px(16.5))
                        .text_color(tokens.text_muted)
                        .child(
                            "Terminal OSC 9/777/99 and BEL alerts work automatically. Connect lifecycle hooks for rich permission and completion alerts.",
                        ),
                )
                .child(
                    div()
                        .pt(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("notif-empty-hooks")
                                .primary()
                                .xsmall()
                                .label("Configure hooks")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.open_notification_settings(w, cx);
                                })),
                        )
                        .child(
                            Button::new("notif-empty-test")
                                .ghost()
                                .xsmall()
                                .label("Send test")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.send_test_agent_notification(w, cx);
                                })),
                        ),
                )
                .into_any_element()
        } else {
            div()
                .id("notif-center-list")
                .flex_1()
                .min_h(px(120.0))
                .max_h(px(360.0))
                .overflow_y_scrollbar()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .children(rows)
                .into_any_element()
        })
        // Footer status
        .child(
            div()
                .px(px(14.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(hairline)
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.0))
                .text_color(tokens.text_faint)
                .child(if connected_hooks > 0 {
                    format!(
                        "OSC 9/777/99 active · {connected_hooks} agent {} connected",
                        if connected_hooks == 1 { "hook" } else { "hooks" }
                    )
                } else {
                    "OSC 9/777/99 active · Connect hooks in Settings".to_string()
                })
                .child("esc close"),
        );

    let slide_px = (1.0 - open_t) * 10.0;
    let positioned = match layout {
        LayoutMode::Dock | LayoutMode::Focus => div()
            .id("notif-center-backdrop")
            .absolute()
            .inset_0()
            .pb(px((if layout == LayoutMode::Focus { 34.0 } else { 56.0 } - slide_px).max(4.0)))
            .pr(px(14.0))
            .flex()
            .items_end()
            .justify_end()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(card),
        LayoutMode::Rail => {
            let rail_inset = if shell.files_open { 62.0 } else { 232.0 };
            div()
                .id("notif-center-backdrop")
                .absolute()
                .inset_0()
                .pt(px((14.0 - slide_px).max(2.0)))
                .pl(px(rail_inset))
                .flex()
                .items_start()
                .justify_start()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
                )
                .child(card)
        }
        LayoutMode::Edge => div()
            .id("notif-center-backdrop")
            .absolute()
            .inset_0()
            .pt(px((14.0 - slide_px).max(2.0)))
            .pr(px(242.0))
            .flex()
            .items_start()
            .justify_end()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(card),
        LayoutMode::Studio | LayoutMode::Float | LayoutMode::Deck | LayoutMode::Zen => div()
            .id("notif-center-backdrop")
            .absolute()
            .inset_0()
            .pt(px((match layout {
                LayoutMode::Float => 56.0,
                LayoutMode::Studio => 46.0,
                LayoutMode::Deck => 42.0,
                LayoutMode::Zen => {
                    if shell.zen_bar_open {
                        54.0
                    } else {
                        14.0
                    }
                }
                _ => 46.0,
            } - slide_px).max(4.0)))
            .pr(px(14.0))
            .flex()
            .items_start()
            .justify_end()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(card),
    };

    Some(positioned.into_any_element())
}
