//! Sessions & Perf settings page — Apple / Geist Editorial design.
//!
//! Covers:
//! - Session Restore + open workspace base-folder management
//! - Session Daemon (v0.2.0): live status, start/stop, socket path copy, macOS LaunchAgent
//! - Engine & Performance Diagnostics: allocator/renderer, frame pacing, live GitStatusService stats, live startup timeline
//! - Updates: live GitHub Releases status, auto-check toggle, Check/Install/Relaunch actions
//! - Configuration File: settings.json path + Open in Editor

use super::components::{
    collapsible_section, inline_reset_button, row_hairline, section_group, setting_row_ex,
    status_indicator,
};
use crate::shell::{ShellView, UpdateState};
use crate::theme::{ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, div,
};
use std::path::Path;
use term_core::{AppSettings, default_settings_path};

fn shorten_home_path(path: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home
        && let Ok(rel) = path.strip_prefix(h)
    {
        let s = rel.display().to_string();
        return if s.is_empty() {
            "~".to_string()
        } else {
            format!("~/{s}")
        };
    }
    path.display().to_string()
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let home = dirs::home_dir();

    // ── Section 1: Session Restore ───────────────────────────────────────
    let restore_modified = settings.restore_session_on_launch != defaults.restore_session_on_launch;
    let default_restore = defaults.restore_session_on_launch;
    let restore_row = setting_row_ex(
        "Restore previous workspace on launch",
        Some("Reopen open tabs, split panes, directories, custom titles, and color tags on startup."),
        restore_modified,
        restore_modified.then(|| {
            inline_reset_button(
                "sw-restore-session-reset",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.restore_session_on_launch = default_restore, cx);
                    if default_restore {
                        this.schedule_session_save(cx);
                    }
                },
                cx,
            )
        }),
        tokens,
        Switch::new("sw-restore-session")
            .checked(settings.restore_session_on_launch)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                let val = *checked;
                this.mutate_settings(|s| s.restore_session_on_launch = val, cx);
                if val {
                    this.schedule_session_save(cx);
                }
            }))
            .into_any_element(),
    );

    let session_restore_section = section_group(
        "Session Restore",
        Some("Automatically persist open workspace layouts across restarts."),
        None,
        vec![restore_row],
        tokens,
    );

    // Collapsible open workspaces & base folders list (zero nested cards, hairline rows)
    let tab_count = shell.workspace.tabs.len();
    let workspaces_summary = format!("{} tab{}", tab_count, if tab_count == 1 { "" } else { "s" });
    let mut workspace_rows: Vec<AnyElement> = Vec::with_capacity(tab_count.saturating_mul(2));
    for (idx, tab) in shell.workspace.tabs.iter().enumerate() {
        if idx > 0 {
            workspace_rows.push(row_hairline(tokens));
        }
        let tid = tab.id;
        let is_active = tid == shell.workspace.active_tab_id;
        let cwd_label = shorten_home_path(&tab.focused_cwd(), home.as_deref());
        let group_label = tab.group.clone();

        workspace_rows.push(
            div()
                .id(SharedString::from(format!("sess-tab-row-{}", tid.0)))
                .w_full()
                .py(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(14.0))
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
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .truncate()
                                        .child(tab.display_title()),
                                )
                                .when_some(group_label, |d, g| {
                                    d.child(status_indicator(g, tokens.accent, tokens))
                                })
                                .when(is_active, |d| {
                                    d.child(status_indicator("Active", tokens.success, tokens))
                                }),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .truncate()
                                .child(cwd_label),
                        ),
                )
                .child(
                    div().flex_none().child(
                        Button::new(SharedString::from(format!("sess-mv-{}", tid.0)))
                            .ghost()
                            .xsmall()
                            .icon(IconName::FolderOpen)
                            .label("Move folder…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.prompt_change_tab_folder(tid, window, cx);
                            })),
                    ),
                )
                .into_any_element(),
        );
    }

    let workspaces_disclosure = collapsible_section(
        "sessions-workspaces",
        "Workspaces & Base Folders",
        workspaces_summary,
        shell.settings_ui.is_open("sessions-workspaces"),
        0,
        tokens,
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(workspace_rows)
            .into_any_element(),
        cx,
    );

    // ── Section 2: Session Daemon (v0.2.0) ───────────────────────────────
    let daemon_running = shell.settings_ui.daemon_running;
    let daemon_status_str = shell
        .settings_ui
        .daemon_status_text
        .as_deref()
        .unwrap_or("Checking…")
        .to_string();

    let daemon_refresh_btn = Button::new("daemon-refresh-btn")
        .ghost()
        .xsmall()
        .icon(IconName::RefreshCw)
        .label("Refresh")
        .on_click(cx.listener(|this, _, _, cx| {
            this.probe_session_daemon_async(cx);
        }))
        .into_any_element();

    let daemon_status_row = div()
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
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child("Daemon status"),
                )
                .child(status_indicator(
                    daemon_status_str,
                    if daemon_running {
                        tokens.success
                    } else {
                        tokens.text_faint
                    },
                    tokens,
                )),
        )
        .child(
            div().flex_none().child(if daemon_running {
                Button::new("daemon-stop-btn")
                    .ghost()
                    .xsmall()
                    .label("Stop")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stop_session_daemon_async(cx);
                    }))
            } else {
                Button::new("daemon-start-btn")
                    .ghost()
                    .xsmall()
                    .label("Start")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_session_daemon_async(cx);
                    }))
            }),
        )
        .into_any_element();

    let sock_path = term_core::default_daemon_socket_path();
    let sock_full = sock_path.as_ref().map(|p| p.display().to_string());
    let sock_display = sock_path
        .as_deref()
        .map(|p| shorten_home_path(p, home.as_deref()))
        .unwrap_or_else(|| "Unavailable".to_string());
    let sock_for_copy = sock_full.clone();

    let daemon_socket_row = div()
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
                .gap(px(2.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child("Socket path"),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(sock_display),
                ),
        )
        .child(
            div().flex_none().child(
                Button::new("daemon-copy-socket-btn")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .label("Copy")
                    .disabled(sock_for_copy.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(ref path) = sock_for_copy {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            this.show_toast("Copied daemon socket path".into(), cx);
                        }
                    })),
            ),
        )
        .into_any_element();

    let launch_agent_installed = term_core::macos_launch_agent_path().is_some_and(|p| p.exists());
    let daemon_launch_agent_row = div()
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
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("macOS LaunchAgent"),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.8))
                                .text_color(tokens.text_faint)
                                .child("com.termemu.session-daemon"),
                        ),
                )
                .child(status_indicator(
                    if launch_agent_installed {
                        "Installed in ~/Library/LaunchAgents"
                    } else {
                        "Not installed"
                    },
                    if launch_agent_installed {
                        tokens.success
                    } else {
                        tokens.text_faint
                    },
                    tokens,
                )),
        )
        .child(
            div().flex_none().child(
                Button::new("daemon-install-launch-agent-btn")
                    .ghost()
                    .xsmall()
                    .label(if launch_agent_installed {
                        "Reinstall LaunchAgent"
                    } else {
                        "Install LaunchAgent"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.install_daemon_launch_agent(cx);
                    })),
            ),
        )
        .into_any_element();

    let auto_daemon_modified = settings.auto_start_daemon != defaults.auto_start_daemon;
    let default_auto_daemon = defaults.auto_start_daemon;
    let auto_daemon_row = setting_row_ex(
        "Auto-start daemon on launch",
        Some("Automatically keep the per-user PTY session daemon running when TermEmu opens."),
        auto_daemon_modified,
        auto_daemon_modified.then(|| {
            inline_reset_button(
                "sw-auto-daemon-reset",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.auto_start_daemon = default_auto_daemon, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("sw-auto-daemon")
            .checked(settings.auto_start_daemon)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                let val = *checked;
                this.mutate_settings(|s| s.auto_start_daemon = val, cx);
                if val && !this.settings_ui.daemon_running {
                    this.start_session_daemon_async(cx);
                }
            }))
            .into_any_element(),
    );

    let menubar_modified = settings.show_menubar_icon != defaults.show_menubar_icon;
    let default_menubar = defaults.show_menubar_icon;
    let menubar_row = setting_row_ex(
        "Show macOS menu bar icon",
        Some("Display a TermEmu icon in the macOS top bar with live daemon status and quick actions."),
        menubar_modified,
        menubar_modified.then(|| {
            inline_reset_button(
                "sw-menubar-icon-reset",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.show_menubar_icon = default_menubar, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("sw-menubar-icon")
            .checked(settings.show_menubar_icon)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                let val = *checked;
                this.mutate_settings(|s| s.show_menubar_icon = val, cx);
            }))
            .into_any_element(),
    );

    let daemon_section = section_group(
        "Session Daemon (v0.2.0)",
        Some("Per-user background PTY daemon for instant reattach and crash-resilient sessions."),
        Some(daemon_refresh_btn),
        vec![
            daemon_status_row,
            auto_daemon_row,
            menubar_row,
            daemon_socket_row,
            daemon_launch_agent_row,
        ],
        tokens,
    );

    // ── Section 3: Engine & Performance Diagnostics ──────────────────────
    let git_stats = term_core::global_git_service().stats();
    let git_metrics_line = format!(
        "{} watched · {} cached · {} status runs · {} deduplicated · {} cache hits",
        git_stats.watched_repos,
        git_stats.cached_repos,
        git_stats.refreshes_executed,
        git_stats.deduplicated_in_flight,
        git_stats.cache_hits
    );

    let timeline = crate::startup::launch_timeline_ms();
    let timeline_line = if timeline.is_empty() {
        "No milestones recorded yet".to_string()
    } else {
        timeline
            .iter()
            .map(|(name, ms)| format!("{name} {:.0}ms", ms))
            .collect::<Vec<_>>()
            .join(" → ")
    };
    let timeline_total = timeline
        .last()
        .map(|(_, ms)| format!("{:.0}ms", ms))
        .unwrap_or_else(|| "—".to_string());

    let perf_rows = vec![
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
                            .child("Allocator & renderer"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child("mimalloc (VM tag 240) · Per-row (abs_line, stamp) cache · Disjoint quad sprites · DEC 2026 sync"),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .child(status_indicator("Active", tokens.success, tokens)),
            )
            .into_any_element(),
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
                            .child("Frame pacing & prompt"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child("120 Hz input-hold → 60 / 30 Hz Low Power Mode · Occlusion pause · Zero-fork pure-zsh prompt"),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .child(status_indicator("Adaptive", tokens.text_muted, tokens)),
            )
            .into_any_element(),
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
                    .gap(px(2.5))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Git status service"),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(git_metrics_line),
                    ),
            )
            .child(
                div().flex_none().child(status_indicator(
                    if git_stats.watched_repos > 0 {
                        "Watching"
                    } else {
                        "Idle"
                    },
                    if git_stats.watched_repos > 0 {
                        tokens.success
                    } else {
                        tokens.text_faint
                    },
                    tokens,
                )),
            )
            .into_any_element(),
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
                    .gap(px(2.5))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Startup timeline"),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(timeline_line),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child(timeline_total),
            )
            .into_any_element(),
    ];

    let perf_section = section_group(
        "Engine & Performance Diagnostics",
        Some("Live telemetry from the memory allocator, renderer, git watcher, and launch clock."),
        None,
        perf_rows,
        tokens,
    );

    // ── Section 4: Updates ───────────────────────────────────────────────
    let (update_status_text, update_dot_color) = match &shell.update_state {
        UpdateState::Idle => (
            "Syncs from GitHub Releases (SHA-256 verified)".to_string(),
            tokens.text_faint,
        ),
        UpdateState::Checking => ("Checking GitHub Releases…".to_string(), tokens.text_muted),
        UpdateState::UpToDate => ("Up to date".to_string(), tokens.success),
        UpdateState::Available(rel) => (
            format!("v{} available ({})", rel.version, rel.asset_name),
            tokens.accent,
        ),
        UpdateState::Installing(ver) => (
            format!("Downloading & installing v{ver}…"),
            tokens.text_muted,
        ),
        UpdateState::ReadyToRelaunch { version, .. } => (
            format!("v{version} installed · Relaunch to finish"),
            tokens.success,
        ),
        UpdateState::Failed(msg) => (msg.clone(), tokens.danger),
    };

    let release_url = match &shell.update_state {
        UpdateState::Available(rel) => Some(rel.html_url.clone()),
        _ => None,
    };

    let update_action_btn: AnyElement = match &shell.update_state {
        UpdateState::Checking => Button::new("updates-checking")
            .ghost()
            .xsmall()
            .disabled(true)
            .label("Checking…")
            .into_any_element(),
        UpdateState::Installing(ver) => Button::new("updates-installing")
            .ghost()
            .xsmall()
            .disabled(true)
            .label(format!("Installing v{ver}…"))
            .into_any_element(),
        UpdateState::Available(rel) => Button::new("updates-install")
            .primary()
            .xsmall()
            .icon(IconName::Download)
            .label(format!("Install v{}", rel.version))
            .on_click(cx.listener(|this, _, _, cx| {
                this.install_available_update(cx);
            }))
            .into_any_element(),
        UpdateState::ReadyToRelaunch { .. } => Button::new("updates-relaunch")
            .primary()
            .xsmall()
            .icon(IconName::RefreshCw)
            .label("Relaunch")
            .on_click(cx.listener(|this, _, _, cx| {
                this.relaunch_installed_update(cx);
            }))
            .into_any_element(),
        _ => Button::new("updates-check-now")
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .label("Check now")
            .on_click(cx.listener(|this, _, _, cx| {
                this.check_for_updates(true, cx);
            }))
            .into_any_element(),
    };

    let version_row = div()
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
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("TermEmu"),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(format!("v{}", term_core::CURRENT_VERSION)),
                        ),
                )
                .child(status_indicator(
                    update_status_text,
                    update_dot_color,
                    tokens,
                )),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when_some(release_url, |d, url| {
                    d.child(
                        Button::new("updates-open-notes")
                            .ghost()
                            .xsmall()
                            .label("Release notes")
                            .on_click(move |_, _, _| {
                                let _ = std::process::Command::new("/usr/bin/open")
                                    .arg(&url)
                                    .spawn();
                            }),
                    )
                })
                .child(update_action_btn),
        )
        .into_any_element();

    let auto_check_modified = settings.auto_check_updates != defaults.auto_check_updates;
    let default_auto_check = defaults.auto_check_updates;
    let auto_check_row = setting_row_ex(
        "Auto-check for updates",
        Some("Quietly look for newer GitHub Releases after launch."),
        auto_check_modified,
        auto_check_modified.then(|| {
            inline_reset_button(
                "sw-auto-updates-reset",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.auto_check_updates = default_auto_check, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("sw-auto-updates")
            .checked(settings.auto_check_updates)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                let val = *checked;
                this.mutate_settings(|s| s.auto_check_updates = val, cx);
            }))
            .into_any_element(),
    );

    let updates_section = section_group(
        "Updates",
        Some("Automatic SHA-256 verified updates from GitHub Releases."),
        None,
        vec![version_row, auto_check_row],
        tokens,
    );

    // ── Section 5: Configuration File ────────────────────────────────────
    let settings_path = default_settings_path();
    let settings_path_full = settings_path.as_ref().map(|p| p.display().to_string());
    let settings_path_display = settings_path
        .as_deref()
        .map(|p| shorten_home_path(p, home.as_deref()))
        .unwrap_or_else(|| "Unavailable".to_string());
    let settings_path_for_copy = settings_path_full.clone();

    let config_row = div()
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
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(12.2))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child("settings.json"),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(settings_path_display),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Button::new("sessions-copy-json-path")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label("Copy path")
                        .disabled(settings_path_for_copy.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ref path) = settings_path_for_copy {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                this.show_toast("Copied settings.json path".into(), cx);
                            }
                        })),
                )
                .child(
                    Button::new("sessions-open-json")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Braces)
                        .label("Open in Editor")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_json_in_viewer(window, cx);
                        })),
                ),
        )
        .into_any_element();

    let config_section = section_group(
        "Configuration File",
        Some("All layout, theme, shortcut, and terminal preferences persist automatically."),
        None,
        vec![config_row],
        tokens,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(session_restore_section)
        .child(workspaces_disclosure)
        .child(daemon_section)
        .child(perf_section)
        .child(updates_section)
        .child(config_section)
        .into_any_element()
}
