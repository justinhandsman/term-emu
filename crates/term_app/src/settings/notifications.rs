//! Notifications settings page — Apple / Geist Editorial design.
//!
//! Covers:
//! - Agent Lifecycle Hooks (built-in OSC/BEL, Antigravity, Claude Code, Codex, Gemini, CLI bridge)
//! - Toasts & Alerts (master switch, Do Not Disturb, floating toasts, sticky needs-input, focus suppression, BEL & exit)
//! - macOS Banners & Sounds (Notification Center delivery, sound enable toggle, system sound picker + preview)

use super::components::{
    choice_chip, inline_reset_button, section_group, setting_row_ex, status_indicator,
};
use crate::shell::ShellView;
use crate::theme::{ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, ParentElement, SharedString,
    Styled, div,
};
use std::path::Path;
use term_core::{
    AppSettings, NOTIFICATION_SOUNDS, play_notification_sound, resolve_notify_binary_path,
};

fn shorten_home_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rel) = path.strip_prefix(h)
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

#[allow(clippy::too_many_arguments)]
fn notif_switch_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    checked: bool,
    default_val: bool,
    tokens: &ThemeTokens,
    apply: impl Fn(&mut AppSettings, bool) + Copy + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = checked != default_val;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("{id}-reset"),
            move |this, _, cx| {
                this.mutate_settings(|s| apply(s, default_val), cx);
            },
            cx,
        )
    });

    setting_row_ex(
        label,
        Some(description),
        modified,
        reset_btn,
        tokens,
        Switch::new(id)
            .checked(checked)
            .on_click(cx.listener(move |this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| apply(s, val), cx);
            }))
            .into_any_element(),
    )
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let ncfg = &settings.notifications;
    let dcfg = &defaults.notifications;
    let home = dirs::home_dir();

    // ── Section 1: Agent Lifecycle Hooks ─────────────────────────────────
    let send_test_btn = Button::new("notif-send-test-btn")
        .ghost()
        .xsmall()
        .icon(IconName::BellRing)
        .label("Send test")
        .on_click(cx.listener(|this, _, window, cx| {
            this.send_test_agent_notification(window, cx);
        }))
        .into_any_element();

    let mut hook_rows: Vec<AnyElement> =
        Vec::with_capacity(shell.agent_hook_statuses.len().saturating_add(2));

    // Built-in terminal protocols row
    hook_rows.push(
        div()
            .w_full()
            .min_h(px(42.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Built-in Terminal Protocols"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child("OSC 9 / 99 / 777 & BEL escape sequences"),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .child(status_indicator("Always active", tokens.success, tokens)),
            )
            .into_any_element(),
    );

    // One clean hairline row per coding agent hook status
    for status in &shell.agent_hook_statuses {
        let kind = status.kind;
        let installed = status.installed;
        let detected = status.detected;
        let cfg_path = shorten_home_path(&status.config_path, home.as_deref());
        let (status_label, dot_color) = if installed {
            ("Installed", tokens.success)
        } else if detected {
            ("Not installed · CLI detected", tokens.text_muted)
        } else {
            ("Not installed", tokens.text_faint)
        };

        hook_rows.push(
            div()
                .w_full()
                .min_h(px(44.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.5))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(kind.name()),
                                )
                                .child(status_indicator(status_label, dot_color, tokens)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_muted)
                                        .child(format!("{} ·", kind.events_summary())),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.8))
                                        .text_color(tokens.text_faint)
                                        .child(cfg_path),
                                ),
                        ),
                )
                .child(
                    div().flex_none().child(
                        Button::new(SharedString::from(format!("hook-btn-{}", kind.name())))
                            .ghost()
                            .xsmall()
                            .label(if installed { "Remove" } else { "Install" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_agent_hook(kind, cx);
                            })),
                    ),
                )
                .into_any_element(),
        );
    }

    // Custom script / CLI bridge row (flat hairline row, zero nested box)
    let cli_example = format!(
        "{} notify --agent custom --kind needs-input --title \"Agent ready\" --body \"Waiting for review\"",
        resolve_notify_binary_path().display()
    );
    let cli_for_copy = cli_example.clone();
    hook_rows.push(
        div()
            .w_full()
            .min_h(px(44.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Custom CLI bridge"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.8))
                            .text_color(tokens.text_muted)
                            .child(cli_example),
                    ),
            )
            .child(
                div().flex_none().child(
                    Button::new("notif-copy-cli-btn")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label("Copy")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(cli_for_copy.clone()));
                            this.show_toast("Copied notify CLI command".into(), cx);
                        })),
                ),
            )
            .into_any_element(),
    );

    let hooks_section = section_group(
        "Agent Lifecycle Hooks",
        Some("Connect coding agent CLIs and terminal escape sequences for instant task alerts."),
        Some(send_test_btn),
        hook_rows,
        tokens,
    );

    // ── Section 2: Toasts & Alerts ───────────────────────────────────────
    let alerts_rows = vec![
        notif_switch_row(
            "sw-notif-enabled",
            "Enable agent notifications",
            "Receive alerts from agent hooks, OSC sequences, and background panes.",
            ncfg.enabled,
            dcfg.enabled,
            tokens,
            |s, v| s.notifications.enabled = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-dnd",
            "Do Not Disturb",
            "Silence sounds, toasts, and macOS banners while keeping unread counts.",
            ncfg.do_not_disturb,
            dcfg.do_not_disturb,
            tokens,
            |s, v| s.notifications.do_not_disturb = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-toasts",
            "Floating toasts",
            "Show clickable alert cards in the top-right corner of the workspace.",
            ncfg.in_app_toasts,
            dcfg.in_app_toasts,
            tokens,
            |s, v| s.notifications.in_app_toasts = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-sticky",
            "Sticky \"Needs input\" alerts",
            "Keep permission prompts and questions pinned until clicked or dismissed.",
            ncfg.sticky_needs_input,
            dcfg.sticky_needs_input,
            tokens,
            |s, v| s.notifications.sticky_needs_input = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-suppress",
            "Suppress alerts for active pane",
            "Skip toasts and sounds when you are already viewing that focused pane.",
            ncfg.suppress_focused_pane,
            dcfg.suppress_focused_pane,
            tokens,
            |s, v| s.notifications.suppress_focused_pane = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-bell",
            "Promote terminal BEL",
            "Turn terminal bell signals from background or agent panes into clickable alerts.",
            ncfg.promote_agent_bell,
            dcfg.promote_agent_bell,
            tokens,
            |s, v| s.notifications.promote_agent_bell = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-exit",
            "Notify on background process exit",
            "Alert when a command in an unfocused tab or split finishes or fails.",
            ncfg.notify_on_background_exit,
            dcfg.notify_on_background_exit,
            tokens,
            |s, v| s.notifications.notify_on_background_exit = v,
            cx,
        ),
    ];

    let alerts_section = section_group(
        "Toasts & Alerts",
        Some("Control in-app toast behavior, focus suppression, and terminal triggers."),
        None,
        alerts_rows,
        tokens,
    );

    // ── Section 3: macOS Banners & Sounds ────────────────────────────────
    let current_sound = ncfg.sound.clone();
    let default_sound = dcfg.sound.clone();
    let sound_enabled = !current_sound.eq_ignore_ascii_case("off");
    let default_sound_enabled = !default_sound.eq_ignore_ascii_case("off");
    let sound_enabled_modified = sound_enabled != default_sound_enabled;
    let sound_modified = !current_sound.eq_ignore_ascii_case(&default_sound);
    let preview_sound = current_sound.clone();

    let default_sound_for_toggle = default_sound.clone();
    let default_sound_for_toggle_reset = default_sound.clone();
    let sound_enabled_row = setting_row_ex(
        "Sound enabled",
        Some("Play a macOS system chime when new alerts arrive."),
        sound_enabled_modified,
        sound_enabled_modified.then(|| {
            inline_reset_button(
                "sw-notif-sound-enabled-reset",
                move |this, _, cx| {
                    let target = default_sound_for_toggle_reset.clone();
                    this.mutate_settings(|s| s.notifications.sound = target, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("sw-notif-sound-enabled")
            .checked(sound_enabled)
            .on_click(cx.listener(move |this, next: &bool, _, cx| {
                let target = if *next {
                    default_sound_for_toggle.clone()
                } else {
                    "Off".to_string()
                };
                this.mutate_settings(|s| s.notifications.sound = target, cx);
            }))
            .into_any_element(),
    );

    let default_sound_for_picker_reset = default_sound.clone();
    let sound_chips: Vec<AnyElement> = NOTIFICATION_SOUNDS
        .iter()
        .map(|&snd| {
            let selected = current_sound.eq_ignore_ascii_case(snd);
            choice_chip(
                format!("notif-snd-{snd}"),
                snd,
                selected,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.notifications.sound = snd.to_string(), cx);
                    play_notification_sound(snd);
                },
                cx,
            )
        })
        .collect();

    let accent = tokens.accent;
    let sound_picker_row = div()
        .w_full()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child("Alert sound"),
                                )
                                .when(sound_modified, |el| {
                                    el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                                        .child(inline_reset_button(
                                            "notif-sound-reset",
                                            move |this, _, cx| {
                                                let target = default_sound_for_picker_reset.clone();
                                                this.mutate_settings(
                                                    |s| s.notifications.sound = target,
                                                    cx,
                                                );
                                            },
                                            cx,
                                        ))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("Choose a built-in macOS system sound."),
                        ),
                )
                .child(
                    div().flex_none().child(
                        Button::new("notif-sound-preview")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Play)
                            .label("Preview")
                            .disabled(!sound_enabled)
                            .on_click(move |_, _, _| {
                                play_notification_sound(&preview_sound);
                            }),
                    ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.0))
                .children(sound_chips),
        )
        .into_any_element();

    let banners_rows = vec![
        notif_switch_row(
            "sw-notif-os",
            "macOS desktop notifications",
            "Deliver alerts to macOS Notification Center when TermEmu is in the background.",
            ncfg.desktop_notifications,
            dcfg.desktop_notifications,
            tokens,
            |s, v| s.notifications.desktop_notifications = v,
            cx,
        ),
        notif_switch_row(
            "sw-notif-os-focused",
            "Show macOS banners when focused",
            "Mirror alerts to macOS Notification Center even while using TermEmu.",
            ncfg.desktop_when_focused,
            dcfg.desktop_when_focused,
            tokens,
            |s, v| s.notifications.desktop_when_focused = v,
            cx,
        ),
        sound_enabled_row,
        sound_picker_row,
    ];

    let banners_section = section_group(
        "macOS Banners & Sounds",
        Some("Native Notification Center delivery and audible chimes."),
        None,
        banners_rows,
        tokens,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(hooks_section)
        .child(alerts_section)
        .child(banners_section)
        .into_any_element()
}
