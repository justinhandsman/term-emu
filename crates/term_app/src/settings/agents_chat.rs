//! Apple / Geist Editorial **Agents & Chat** settings page.
//!
//! Single canonical home for default coding agent launch settings, permissions & sandbox
//! policy, conversation style presets, reading typography, composer/status-bar/canvas
//! customization, and agent binary paths.

use super::components::{
    choice_chip, collapsible_section, inline_reset_button, neutral_plate_bg, recessed_bg,
    row_hairline, section_footnote, section_group, segmented_control, setting_row_ex,
    setting_slider_row, status_indicator,
};
use crate::provider_assets::render_provider_svg;
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use term_core::{
    AgentBackdropStyle, AgentChatStyle, AgentComposerLayout, AgentComposerShape,
    AgentContextBarStyle, AgentDensity, AgentDiffViewStyle, AgentFontStyle, AgentHeroStyle,
    AgentInterfaceMode, AgentKind, AgentOpenPlacement, AgentPermissionMode, AgentSandboxMode,
    AgentStatusBarStyle, AgentSubagentDockStyle, AgentThinkingStyle, AgentToolVisualStyle,
    AgentTranscriptWidth, AgentUserBubbleStyle, AppSettings, MAX_AGENT_FONT_SIZE,
    MIN_AGENT_FONT_SIZE, resolve_agent_binary,
};

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let controls = &shell.settings_controls;

    let default_kind = settings.agent_default_kind;
    let open_agent_btn = Button::new("agents-open-default-btn")
        .label("Open Agent")
        .icon(IconName::Cpu)
        .primary()
        .xsmall()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_agent_kind(default_kind, window, cx);
        }))
        .into_any_element();

    // ── 1. Default Agent & Launch ────────────────────────────────────────────
    let default_agent_section = section_group(
        "Default Agent & Launch",
        Some("Default coding agent, launch placement, approvals, and filesystem sandbox."),
        Some(open_agent_btn),
        vec![
            render_default_agent_row(settings, &defaults, tokens, cx),
            render_interface_mode_row(settings, &defaults, tokens, cx),
            render_open_placement_row(settings, &defaults, tokens, cx),
            render_permission_mode_row(settings, &defaults, tokens, cx),
            render_sandbox_mode_row(settings, &defaults, tokens, cx),
            render_sandbox_network_row(settings, &defaults, tokens, cx),
        ],
        tokens,
    );

    // ── 2. Conversation Style & Reading ──────────────────────────────────────
    let style_customized = is_agent_appearance_customized(settings, &defaults);
    let reset_style_btn = style_customized.then(|| {
        Button::new("agents-reset-style-all")
            .label("Reset style")
            .ghost()
            .xsmall()
            .on_click(cx.listener(|this, _, window, cx| {
                this.mutate_settings(|s| s.reset_agent_appearance_defaults(), cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, window, cx);
            }))
            .into_any_element()
    });

    let reading_section = section_group(
        "Conversation Style & Reading",
        Some("Transcript preset, fold work, reading typography, thinking, tools, and inline diffs."),
        reset_style_btn,
        vec![
            render_chat_style_row(settings, &defaults, tokens, cx),
            render_fold_work_row(settings, &defaults, tokens, cx),
            render_agent_font_size_row(settings, &defaults, &controls.agent_font_size, tokens, cx),
            render_font_style_row(settings, &defaults, tokens, cx),
            render_density_row(settings, &defaults, tokens, cx),
            render_transcript_width_row(settings, &defaults, tokens, cx),
            render_heading_hashes_row(settings, &defaults, tokens, cx),
            render_user_bubble_row(settings, &defaults, tokens, cx),
            render_thinking_style_row(settings, &defaults, tokens, cx),
            render_tool_style_row(settings, &defaults, tokens, cx),
            render_diff_style_row(settings, &defaults, tokens, cx),
        ],
        tokens,
    );

    // ── 3. Collapsible 8-Layout Preset Gallery ───────────────────────────────
    let presets_open = shell.settings_ui.is_open("agent-layout-presets");
    let preset_summary = format!(
        "{} · {} · {}",
        settings.agent_chat_style.label(),
        settings.agent_transcript_width.label(),
        settings.agent_composer_shape.label(),
    );
    let preset_disclosure = collapsible_section(
        "agent-layout-presets",
        "Layout Presets",
        preset_summary,
        presets_open,
        usize::from(settings.agent_chat_style != defaults.agent_chat_style),
        tokens,
        render_layout_preset_gallery(settings, tokens, cx),
        cx,
    );

    // ── 4. Composer, Status Bar & Canvas ─────────────────────────────────────
    let composer_section = section_group(
        "Composer, Status Bar & Canvas",
        Some("Composer frame, telemetry chrome, subagent dock, backdrop, and welcome hero."),
        None,
        vec![
            render_composer_shape_row(settings, &defaults, tokens, cx),
            render_composer_layout_row(settings, &defaults, tokens, cx),
            render_keep_composer_open_row(settings, &defaults, tokens, cx),
            render_status_bar_row(settings, &defaults, tokens, cx),
            render_context_bar_row(settings, &defaults, tokens, cx),
            render_subagent_dock_row(settings, &defaults, tokens, cx),
            render_backdrop_style_row(settings, &defaults, tokens, cx),
            render_hero_style_row(settings, &defaults, tokens, cx),
            render_activity_ticker_row(settings, &defaults, tokens, cx),
            render_usage_timings_row(settings, &defaults, tokens, cx),
            render_prompt_rail_row(settings, &defaults, tokens, cx),
        ],
        tokens,
    );

    // ── 5. Collapsible Agent Binary Paths ────────────────────────────────────
    let binaries_open = shell.settings_ui.is_open("agent-binaries");
    let detected_count = AgentKind::ALL
        .iter()
        .filter(|&&k| resolve_agent_binary(k, settings.agent_binary_override(k)).is_some())
        .count();
    let override_count = AgentKind::ALL
        .iter()
        .filter(|&&k| settings.agent_binary_override(k).is_some())
        .count();
    let binaries_summary = format!("{detected_count}/{} detected on PATH", AgentKind::ALL.len());
    let binaries_disclosure = collapsible_section(
        "agent-binaries",
        "Agent Binary Paths",
        binaries_summary,
        binaries_open,
        override_count,
        tokens,
        render_binary_paths_body(shell, settings, tokens, cx),
        cx,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(default_agent_section)
                .child(section_footnote(
                    "Use /cli or /acp in any pane to switch modes, and /sandbox to manage per-session folder and host allowlists.",
                    tokens,
                )),
        )
        .child(reading_section)
        .child(preset_disclosure)
        .child(composer_section)
        .child(binaries_disclosure)
        .into_any_element()
}

fn is_agent_appearance_customized(s: &AppSettings, d: &AppSettings) -> bool {
    s.agent_chat_style != d.agent_chat_style
        || s.agent_fold_work != d.agent_fold_work
        || (s.agent_font_size - d.agent_font_size).abs() > 0.05
        || s.agent_font_style != d.agent_font_style
        || s.agent_density != d.agent_density
        || s.agent_transcript_width != d.agent_transcript_width
        || s.agent_show_heading_hashes != d.agent_show_heading_hashes
        || s.agent_user_bubble_style != d.agent_user_bubble_style
        || s.agent_thinking_style != d.agent_thinking_style
        || s.agent_tool_visual_style != d.agent_tool_visual_style
        || s.agent_diff_style != d.agent_diff_style
        || s.agent_composer_shape != d.agent_composer_shape
        || s.agent_composer_layout != d.agent_composer_layout
        || s.agent_keep_composer_open != d.agent_keep_composer_open
        || s.agent_status_bar_style != d.agent_status_bar_style
        || s.agent_context_bar_style != d.agent_context_bar_style
        || s.agent_subagent_dock_style != d.agent_subagent_dock_style
        || s.agent_backdrop_style != d.agent_backdrop_style
        || s.agent_hero_style != d.agent_hero_style
        || s.agent_show_activity_ticker != d.agent_show_activity_ticker
        || s.agent_show_token_counts != d.agent_show_token_counts
        || s.agent_show_session_cost != d.agent_show_session_cost
        || s.agent_show_tool_timings != d.agent_show_tool_timings
        || s.agent_show_prompt_rail != d.agent_show_prompt_rail
}

// ── Section 1 Rows: Default Agent & Launch ───────────────────────────────────

fn render_default_agent_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_default_kind != defaults.agent_default_kind;
    let default_val = defaults.agent_default_kind;
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);

    let chips: Vec<AnyElement> = AgentKind::ALL
        .iter()
        .copied()
        .map(|kind| {
            let active = settings.agent_default_kind == kind;
            let border_col = if active {
                tokens.border_strong
            } else {
                tokens.border_subtle
            };
            div()
                .id(SharedString::from(format!(
                    "agent-default-chip-{}",
                    kind.short_name()
                )))
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    active_bg
                } else {
                    Hsla::transparent_black()
                })
                .border_1()
                .border_color(border_col)
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(5.5))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.agent_default_kind = kind, cx);
                }))
                .child(render_provider_svg(
                    kind.brand_icon_key(),
                    12.0,
                    rgb_hex(kind.accent_hex()),
                ))
                .child(kind.display_name())
                .into_any_element()
        })
        .collect();

    setting_row_ex(
        "Default coding agent",
        Some("Launched via ⇧⌘A or the toolbar. All 5 backends share TermEmu's visual surface."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-default-kind",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_default_kind = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(390.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_interface_mode_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_interface_mode != defaults.agent_interface_mode;
    let default_val = defaults.agent_interface_mode;
    setting_row_ex(
        "Interface mode",
        Some("Visual Agent opens the native surface and auto-intercepts `omp`, `claude`, `agy`, `codex`, and `pi` commands in terminals."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-interface-mode",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_interface_mode = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-interface-mode",
            [
                (
                    "Visual Agent",
                    settings.agent_interface_mode == AgentInterfaceMode::AcpFrontend,
                ),
                (
                    "CLI Terminal",
                    settings.agent_interface_mode == AgentInterfaceMode::CliTerminal,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let mode = AgentInterfaceMode::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentInterfaceMode::AcpFrontend);
                this.mutate_settings(|s| s.agent_interface_mode = mode, cx);
            },
            cx,
        ),
    )
}

fn render_open_placement_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_open_placement != defaults.agent_open_placement;
    let default_val = defaults.agent_open_placement;
    setting_row_ex(
        "Open placement",
        Some("Replace takes the tab's sole pane when idle at a shell prompt, and splits otherwise."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-open-placement",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_open_placement = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-open-placement",
            [
                (
                    AgentOpenPlacement::Split.label(),
                    settings.agent_open_placement == AgentOpenPlacement::Split,
                ),
                (
                    AgentOpenPlacement::Replace.label(),
                    settings.agent_open_placement == AgentOpenPlacement::Replace,
                ),
                (
                    AgentOpenPlacement::NewTab.label(),
                    settings.agent_open_placement == AgentOpenPlacement::NewTab,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let placement = AgentOpenPlacement::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentOpenPlacement::Replace);
                this.mutate_settings(|s| s.agent_open_placement = placement, cx);
            },
            cx,
        ),
    )
}

fn render_permission_mode_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_permission_mode != defaults.agent_permission_mode;
    let default_val = defaults.agent_permission_mode;
    let chips: Vec<AnyElement> = AgentPermissionMode::ALL
        .iter()
        .copied()
        .map(|mode| {
            choice_chip(
                format!("agent-perm-{}", mode.wire_str()),
                mode.label(),
                settings.agent_permission_mode == mode,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_permission_mode = mode, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "Default permission mode",
        Some(settings.agent_permission_mode.description()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-permission-mode",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_permission_mode = default_val, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(360.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_sandbox_mode_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_sandbox_mode != defaults.agent_sandbox_mode;
    let default_val = defaults.agent_sandbox_mode;
    setting_row_ex(
        "Default sandbox mode",
        Some(settings.agent_sandbox_mode.description()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-sandbox-mode",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_sandbox_mode = default_val, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-sandbox-mode",
            [
                (
                    AgentSandboxMode::Off.label(),
                    settings.agent_sandbox_mode == AgentSandboxMode::Off,
                ),
                (
                    AgentSandboxMode::WorkspaceWrite.label(),
                    settings.agent_sandbox_mode == AgentSandboxMode::WorkspaceWrite,
                ),
                (
                    AgentSandboxMode::ReadOnly.label(),
                    settings.agent_sandbox_mode == AgentSandboxMode::ReadOnly,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let mode = AgentSandboxMode::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentSandboxMode::WorkspaceWrite);
                this.mutate_settings(|s| s.agent_sandbox_mode = mode, cx);
                this.sync_agent_sandbox_policies(cx);
            },
            cx,
        ),
    )
}

fn render_sandbox_network_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_sandbox_network_access != defaults.agent_sandbox_network_access;
    let default_val = defaults.agent_sandbox_network_access;
    setting_row_ex(
        "Network access in sandbox",
        Some("Allow package registries, model APIs, and hosts you explicitly permit."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-sandbox-network",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_sandbox_network_access = default_val, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-sandbox-network")
            .checked(settings.agent_sandbox_network_access)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_sandbox_network_access = val, cx);
                this.sync_agent_sandbox_policies(cx);
            }))
            .into_any_element(),
    )
}

// ── Section 2 Rows: Conversation Style & Reading ─────────────────────────────

fn render_chat_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_chat_style != defaults.agent_chat_style;
    let default_style = defaults.agent_chat_style;
    let chips: Vec<AnyElement> = AgentChatStyle::ALL
        .iter()
        .copied()
        .map(|style| {
            choice_chip(
                format!("agent-chat-style-{style:?}"),
                style.label(),
                settings.agent_chat_style == style,
                tokens,
                move |this, window, cx| {
                    this.mutate_settings(|s| style.apply_preset_to(s), cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls.sync_from_settings(&next, window, cx);
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "Chat style preset",
        Some(settings.agent_chat_style.tagline()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-chat-style",
                move |this, window, cx| {
                    this.mutate_settings(|s| default_style.apply_preset_to(s), cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls.sync_from_settings(&next, window, cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(380.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_fold_work_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_fold_work != defaults.agent_fold_work;
    let default_val = defaults.agent_fold_work;
    setting_row_ex(
        "Fold work",
        Some("Collapse completed tool calls into a compact summary after spotlight grace. Failed tools stay expanded. Toggle with ⌘⇧F or /fold."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-fold-work",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_fold_work = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-fold-work")
            .checked(settings.agent_fold_work)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_fold_work = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_agent_font_size_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    slider: &gpui_kit::Entity<gpui_kit::component::slider::SliderState>,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = (settings.agent_font_size - defaults.agent_font_size).abs() > 0.05;
    let default_val = defaults.agent_font_size;
    setting_slider_row(
        "Agent font size",
        Some(format!(
            "Base reading size for messages and prompts ({MIN_AGENT_FONT_SIZE:.1}–{MAX_AGENT_FONT_SIZE:.1} pt)."
        )),
        format!("{:.1} pt", settings.agent_font_size),
        slider,
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-font-size",
                move |this, window, cx| {
                    this.mutate_settings(|s| s.agent_font_size = default_val, cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls.sync_from_settings(&next, window, cx);
                },
                cx,
            )
        }),
        false,
        tokens,
    )
}

fn render_font_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_font_style != defaults.agent_font_style;
    let default_val = defaults.agent_font_style;
    setting_row_ex(
        "Font style",
        Some("Auto follows the active layout preset; Sans uses editorial prose; Mono uses monospace throughout."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-font-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_font_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-font-style",
            [
                (
                    AgentFontStyle::Auto.label(),
                    settings.agent_font_style == AgentFontStyle::Auto,
                ),
                (
                    AgentFontStyle::Sans.label(),
                    settings.agent_font_style == AgentFontStyle::Sans,
                ),
                (
                    AgentFontStyle::Mono.label(),
                    settings.agent_font_style == AgentFontStyle::Mono,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentFontStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentFontStyle::Auto);
                this.mutate_settings(|s| s.agent_font_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_density_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_density != defaults.agent_density;
    let default_val = defaults.agent_density;
    setting_row_ex(
        "Density",
        Some("Vertical breathing room and line spacing between transcript items."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-density",
                move |this, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_density = default_val;
                            s.agent_line_height = default_val.line_height();
                        },
                        cx,
                    );
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-density",
            [
                (
                    AgentDensity::Compact.label(),
                    settings.agent_density == AgentDensity::Compact,
                ),
                (
                    AgentDensity::Comfortable.label(),
                    settings.agent_density == AgentDensity::Comfortable,
                ),
                (
                    AgentDensity::Spacious.label(),
                    settings.agent_density == AgentDensity::Spacious,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let d = AgentDensity::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentDensity::Comfortable);
                this.mutate_settings(
                    |s| {
                        s.agent_density = d;
                        s.agent_line_height = d.line_height();
                    },
                    cx,
                );
            },
            cx,
        ),
    )
}

fn render_transcript_width_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_transcript_width != defaults.agent_transcript_width;
    let default_val = defaults.agent_transcript_width;
    setting_row_ex(
        "Transcript width",
        Some("Maximum reading measure for messages and the composer dock."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-transcript-width",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_transcript_width = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-transcript-width",
            [
                (
                    AgentTranscriptWidth::Focused.label(),
                    settings.agent_transcript_width == AgentTranscriptWidth::Focused,
                ),
                (
                    AgentTranscriptWidth::Balanced.label(),
                    settings.agent_transcript_width == AgentTranscriptWidth::Balanced,
                ),
                (
                    AgentTranscriptWidth::Wide.label(),
                    settings.agent_transcript_width == AgentTranscriptWidth::Wide,
                ),
                (
                    AgentTranscriptWidth::Full.label(),
                    settings.agent_transcript_width == AgentTranscriptWidth::Full,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let w = AgentTranscriptWidth::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentTranscriptWidth::Wide);
                this.mutate_settings(|s| s.agent_transcript_width = w, cx);
            },
            cx,
        ),
    )
}

fn render_heading_hashes_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_show_heading_hashes != defaults.agent_show_heading_hashes;
    let default_val = defaults.agent_show_heading_hashes;
    setting_row_ex(
        "Show heading hashes",
        Some("Prefix Markdown headings with #, ##, and ### markers."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-heading-hashes",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_show_heading_hashes = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-heading-hashes")
            .checked(settings.agent_show_heading_hashes)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_show_heading_hashes = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_user_bubble_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_user_bubble_style != defaults.agent_user_bubble_style;
    let default_val = defaults.agent_user_bubble_style;
    let chips: Vec<AnyElement> = AgentUserBubbleStyle::ALL
        .iter()
        .copied()
        .map(|style| {
            choice_chip(
                format!("agent-user-bubble-{style:?}"),
                style.label(),
                settings.agent_user_bubble_style == style,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_user_bubble_style = style, cx);
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "User bubble style",
        Some("Visual framing for your prompt turns in the conversation stream."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-user-bubble",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_user_bubble_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(360.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_thinking_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_thinking_style != defaults.agent_thinking_style;
    let default_val = defaults.agent_thinking_style;
    setting_row_ex(
        "Thinking block style",
        Some("Present reasoning steps as a milestone timeline, compact row, narrative, or hidden."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-thinking-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_thinking_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-thinking-style",
            [
                (
                    AgentThinkingStyle::Timeline.label(),
                    settings.agent_thinking_style == AgentThinkingStyle::Timeline,
                ),
                (
                    AgentThinkingStyle::CompactRow.label(),
                    settings.agent_thinking_style == AgentThinkingStyle::CompactRow,
                ),
                (
                    AgentThinkingStyle::Narrative.label(),
                    settings.agent_thinking_style == AgentThinkingStyle::Narrative,
                ),
                (
                    AgentThinkingStyle::Hidden.label(),
                    settings.agent_thinking_style == AgentThinkingStyle::Hidden,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentThinkingStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentThinkingStyle::Timeline);
                this.mutate_settings(|s| s.agent_thinking_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_tool_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_tool_visual_style != defaults.agent_tool_visual_style;
    let default_val = defaults.agent_tool_visual_style;
    setting_row_ex(
        "Tool card style",
        Some("Render Grep, Read, Bash, and MCP calls as rich inline blocks, compact rows, framed cards, or minimal logs."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-tool-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_tool_visual_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-tool-visual-style",
            [
                (
                    AgentToolVisualStyle::RichInline.label(),
                    settings.agent_tool_visual_style == AgentToolVisualStyle::RichInline,
                ),
                (
                    AgentToolVisualStyle::CompactRows.label(),
                    settings.agent_tool_visual_style == AgentToolVisualStyle::CompactRows,
                ),
                (
                    AgentToolVisualStyle::FramedCards.label(),
                    settings.agent_tool_visual_style == AgentToolVisualStyle::FramedCards,
                ),
                (
                    AgentToolVisualStyle::Minimal.label(),
                    settings.agent_tool_visual_style == AgentToolVisualStyle::Minimal,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentToolVisualStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentToolVisualStyle::RichInline);
                this.mutate_settings(|s| s.agent_tool_visual_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_diff_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_diff_style != defaults.agent_diff_style;
    let default_val = defaults.agent_diff_style;
    setting_row_ex(
        "Diff view style",
        Some("Default layout for inline Edit and Write diffs inside the transcript."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-diff-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_diff_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-diff-style",
            [
                (
                    AgentDiffViewStyle::Unified.label(),
                    settings.agent_diff_style == AgentDiffViewStyle::Unified,
                ),
                (
                    AgentDiffViewStyle::Split.label(),
                    settings.agent_diff_style == AgentDiffViewStyle::Split,
                ),
                (
                    AgentDiffViewStyle::Compact.label(),
                    settings.agent_diff_style == AgentDiffViewStyle::Compact,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentDiffViewStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentDiffViewStyle::Unified);
                this.mutate_settings(|s| s.agent_diff_style = st, cx);
            },
            cx,
        ),
    )
}

// ── Section 3: Collapsible 2-Column 8-Layout Preset Gallery ──────────────────

fn render_layout_preset_gallery(
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let accent = tokens.accent;

    let rows: Vec<AnyElement> = AgentChatStyle::ALL
        .chunks(2)
        .map(|chunk| {
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(8.0))
                .children(chunk.iter().copied().map(|style| {
                    let active = settings.agent_chat_style == style;
                    div()
                        .id(SharedString::from(format!("agent-preset-card-{style:?}")))
                        .flex_1()
                        .min_w_0()
                        .p(px(9.0))
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(if active {
                            tokens.border_strong
                        } else {
                            tokens.border_subtle
                        })
                        .bg(if active {
                            active_bg
                        } else {
                            Hsla::transparent_black()
                        })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .cursor(CursorStyle::PointingHand)
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.mutate_settings(|s| style.apply_preset_to(s), cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        }))
                        .child(render_preset_mini_wireframe(style, tokens))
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
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(if active {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(if active {
                                                    tokens.text
                                                } else {
                                                    tokens.text_muted
                                                })
                                                .truncate()
                                                .child(style.label()),
                                        )
                                        .when(active, |el| {
                                            el.child(
                                                Icon::new(IconName::Check)
                                                    .size(px(12.0))
                                                    .text_color(accent),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_faint)
                                        .line_height(px(13.5))
                                        .child(style.tagline()),
                                ),
                        )
                }))
                .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(rows)
        .into_any_element()
}

fn render_preset_mini_wireframe(style: AgentChatStyle, tokens: &ThemeTokens) -> AnyElement {
    let is_dark = tokens.is_dark;
    let bg = match style {
        AgentChatStyle::Console => mix_hsla(
            tokens.term_bg,
            if is_dark { Hsla::black() } else { tokens.text },
            if is_dark { 0.35 } else { 0.06 },
        ),
        AgentChatStyle::Zen => tokens.term_bg.opacity(0.65),
        _ => tokens.term_bg,
    };
    let accent = tokens.accent;
    let hi = tokens.text.opacity(0.55);
    let mid = tokens.text_muted.opacity(0.45);
    let lo = tokens.text_faint.opacity(0.40);
    let plate = recessed_bg(tokens);

    let bar = |w_frac: f32, h: f32, col: Hsla| {
        div()
            .w(gpui_kit::relative(w_frac))
            .h(px(h))
            .rounded_full()
            .bg(col)
    };

    let body: AnyElement = match style {
        AgentChatStyle::Reader => div()
            .size_full()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(div().w(gpui_kit::relative(0.85)).h(px(1.5)).bg(accent.opacity(0.8)))
            .child(bar(0.75, 3.0, hi))
            .child(bar(0.92, 2.5, mid))
            .child(bar(0.65, 2.5, lo))
            .into_any_element(),
        AgentChatStyle::Spine => div()
            .size_full()
            .px(px(7.0))
            .py(px(6.0))
            .flex()
            .items_stretch()
            .gap(px(5.0))
            .child(
                div()
                    .w(px(6.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_between()
                    .child(div().w(px(4.5)).h(px(4.5)).rounded_full().bg(accent))
                    .child(div().w(px(1.5)).flex_1().bg(accent.opacity(0.40)))
                    .child(div().w(px(4.5)).h(px(4.5)).rounded_full().bg(hi)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(bar(0.78, 3.0, hi))
                    .child(bar(0.60, 2.5, accent.opacity(0.45)))
                    .child(bar(0.88, 2.5, mid)),
            )
            .into_any_element(),
        AgentChatStyle::Console => div()
            .size_full()
            .px(px(6.0))
            .py(px(5.0))
            .font_family(tokens.ui_mono.clone())
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_size(px(7.5))
                    .child(div().text_color(accent).child("❯"))
                    .child(bar(0.65, 2.5, hi)),
            )
            .child(bar(0.85, 2.5, accent.opacity(0.45)))
            .child(bar(0.70, 2.5, mid))
            .into_any_element(),
        AgentChatStyle::Messenger => div()
            .size_full()
            .px(px(6.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .w(gpui_kit::relative(0.58))
                            .h(px(9.0))
                            .rounded(px(4.5))
                            .bg(accent.opacity(0.28)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(hi))
                    .child(
                        div()
                            .w(gpui_kit::relative(0.62))
                            .h(px(12.0))
                            .rounded(px(4.5))
                            .bg(plate)
                            .border_1()
                            .border_color(tokens.border_subtle),
                    ),
            )
            .into_any_element(),
        AgentChatStyle::Studio => div()
            .size_full()
            .p(px(5.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .w_full()
                    .h(px(13.0))
                    .rounded(px(3.5))
                    .bg(plate)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .child(bar(0.65, 2.5, hi)),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .rounded(px(3.5))
                    .bg(plate)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(bar(0.82, 2.5, mid))
                    .child(bar(0.48, 3.0, accent.opacity(0.40))),
            )
            .into_any_element(),
        AgentChatStyle::SplitColumn => div()
            .size_full()
            .flex()
            .items_stretch()
            .child(
                div()
                    .w(px(18.0))
                    .h_full()
                    .p(px(4.0))
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .bg(plate)
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(bar(0.90, 2.5, accent.opacity(0.75)))
                    .child(bar(0.75, 2.5, lo)),
            )
            .child(
                div()
                    .flex_1()
                    .p(px(5.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(bar(0.82, 2.5, hi))
                    .child(bar(0.92, 2.5, mid))
                    .child(bar(0.60, 2.5, lo)),
            )
            .into_any_element(),
        AgentChatStyle::Notebook => div()
            .size_full()
            .p(px(5.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .w_full()
                    .h(px(13.0))
                    .rounded(px(2.5))
                    .bg(plate)
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .child(div().w(px(2.5)).h_full().bg(accent))
                    .child(div().flex_1().px(px(4.0)).child(bar(0.72, 2.5, hi))),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .rounded(px(2.5))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .p(px(4.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(bar(0.84, 2.5, mid))
                    .child(bar(0.56, 2.0, lo)),
            )
            .into_any_element(),
        AgentChatStyle::Zen => div()
            .size_full()
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .child(
                div()
                    .pl(px(5.0))
                    .border_l_1()
                    .border_color(accent.opacity(0.60))
                    .child(bar(0.72, 2.5, hi.opacity(0.8))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(bar(0.88, 2.0, mid.opacity(0.75)))
                    .child(bar(0.62, 2.0, lo.opacity(0.70))),
            )
            .into_any_element(),
    };

    div()
        .w(px(62.0))
        .h(px(44.0))
        .flex_none()
        .rounded(px(6.0))
        .bg(bg)
        .border_1()
        .border_color(tokens.border_subtle)
        .overflow_hidden()
        .child(body)
        .into_any_element()
}

// ── Section 4 Rows: Composer, Status Bar & Canvas ────────────────────────────

fn render_composer_shape_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_composer_shape != defaults.agent_composer_shape;
    let default_shape = defaults.agent_composer_shape;
    let chips: Vec<AnyElement> = AgentComposerShape::ALL
        .iter()
        .copied()
        .map(|shape| {
            choice_chip(
                format!("agent-composer-shape-{shape:?}"),
                shape.label(),
                settings.agent_composer_shape == shape,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_composer_shape = shape;
                            s.agent_composer_radius = shape.native_radius_px();
                        },
                        cx,
                    );
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "Composer shape",
        Some(settings.agent_composer_shape.description()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-composer-shape",
                move |this, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_composer_shape = default_shape;
                            s.agent_composer_radius = default_shape.native_radius_px();
                        },
                        cx,
                    );
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(380.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_composer_layout_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_composer_layout != defaults.agent_composer_layout;
    let default_val = defaults.agent_composer_layout;
    setting_row_ex(
        "Composer layout",
        Some(settings.agent_composer_layout.description()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-composer-layout",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_composer_layout = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-composer-layout",
            [
                (
                    AgentComposerLayout::Standard.label(),
                    settings.agent_composer_layout == AgentComposerLayout::Standard,
                ),
                (
                    AgentComposerLayout::BubbleInline.label(),
                    settings.agent_composer_layout == AgentComposerLayout::BubbleInline,
                ),
                (
                    AgentComposerLayout::TopToolbar.label(),
                    settings.agent_composer_layout == AgentComposerLayout::TopToolbar,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let layout = AgentComposerLayout::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentComposerLayout::Standard);
                this.mutate_settings(|s| s.agent_composer_layout = layout, cx);
            },
            cx,
        ),
    )
}

fn render_keep_composer_open_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_keep_composer_open != defaults.agent_keep_composer_open;
    let default_val = defaults.agent_keep_composer_open;
    setting_row_ex(
        "Keep composer open",
        Some("Keep the composer expanded in full when focus moves to another pane."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-keep-composer",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_keep_composer_open = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-keep-composer-open")
            .checked(settings.agent_keep_composer_open)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_keep_composer_open = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_status_bar_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_status_bar_style != defaults.agent_status_bar_style;
    let default_val = defaults.agent_status_bar_style;
    setting_row_ex(
        "Status bar style",
        Some("Keep telemetry inline in the composer, dock a full-width footer bar, or stay minimal."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-status-bar",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_status_bar_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-status-bar-style",
            [
                (
                    AgentStatusBarStyle::InlineComposer.label(),
                    settings.agent_status_bar_style == AgentStatusBarStyle::InlineComposer,
                ),
                (
                    AgentStatusBarStyle::DockedFooter.label(),
                    settings.agent_status_bar_style == AgentStatusBarStyle::DockedFooter,
                ),
                (
                    AgentStatusBarStyle::Minimal.label(),
                    settings.agent_status_bar_style == AgentStatusBarStyle::Minimal,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentStatusBarStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentStatusBarStyle::InlineComposer);
                this.mutate_settings(|s| s.agent_status_bar_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_context_bar_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_context_bar_style != defaults.agent_context_bar_style;
    let default_val = defaults.agent_context_bar_style;
    setting_row_ex(
        "Context bar style",
        Some("Display context window usage as a progress bar, compact ring chip, both, or hidden."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-context-bar",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_context_bar_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-context-bar-style",
            [
                (
                    AgentContextBarStyle::ProgressBar.label(),
                    settings.agent_context_bar_style == AgentContextBarStyle::ProgressBar,
                ),
                (
                    AgentContextBarStyle::RingChip.label(),
                    settings.agent_context_bar_style == AgentContextBarStyle::RingChip,
                ),
                (
                    AgentContextBarStyle::Both.label(),
                    settings.agent_context_bar_style == AgentContextBarStyle::Both,
                ),
                (
                    AgentContextBarStyle::Hidden.label(),
                    settings.agent_context_bar_style == AgentContextBarStyle::Hidden,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentContextBarStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentContextBarStyle::ProgressBar);
                this.mutate_settings(|s| s.agent_context_bar_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_subagent_dock_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_subagent_dock_style != defaults.agent_subagent_dock_style;
    let default_val = defaults.agent_subagent_dock_style;
    setting_row_ex(
        "Subagent dock style",
        Some("Show active subagents and background jobs as a tape strip, compact pills, or hidden."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-subagent-dock",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_subagent_dock_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-subagent-dock-style",
            [
                (
                    AgentSubagentDockStyle::TapeStrip.label(),
                    settings.agent_subagent_dock_style == AgentSubagentDockStyle::TapeStrip,
                ),
                (
                    AgentSubagentDockStyle::CompactPills.label(),
                    settings.agent_subagent_dock_style == AgentSubagentDockStyle::CompactPills,
                ),
                (
                    AgentSubagentDockStyle::Hidden.label(),
                    settings.agent_subagent_dock_style == AgentSubagentDockStyle::Hidden,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentSubagentDockStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentSubagentDockStyle::TapeStrip);
                this.mutate_settings(|s| s.agent_subagent_dock_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_backdrop_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_backdrop_style != defaults.agent_backdrop_style;
    let default_val = defaults.agent_backdrop_style;
    let chips: Vec<AnyElement> = AgentBackdropStyle::ALL
        .iter()
        .copied()
        .map(|style| {
            choice_chip(
                format!("agent-backdrop-{style:?}"),
                style.label(),
                settings.agent_backdrop_style == style,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_backdrop_style = style, cx);
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "Backdrop style",
        Some("Match the active app color scheme or use a grainy atmospheric gradient over Liquid Glass."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-backdrop-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_backdrop_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .max_w(px(360.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_hero_style_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_hero_style != defaults.agent_hero_style;
    let default_val = defaults.agent_hero_style;
    setting_row_ex(
        "Welcome hero style",
        Some("Empty-state wordmark shown above the composer before the first message."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-hero-style",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_hero_style = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "agent-hero-style",
            [
                (
                    "Pixel Wordmark",
                    settings.agent_hero_style == AgentHeroStyle::DotMatrixCards,
                ),
                (
                    "Minimal",
                    settings.agent_hero_style == AgentHeroStyle::EditorialMinimal,
                ),
                ("Blank", settings.agent_hero_style == AgentHeroStyle::Blank),
            ],
            tokens,
            |idx, this, _, cx| {
                let st = AgentHeroStyle::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentHeroStyle::DotMatrixCards);
                this.mutate_settings(|s| s.agent_hero_style = st, cx);
            },
            cx,
        ),
    )
}

fn render_activity_ticker_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_show_activity_ticker != defaults.agent_show_activity_ticker;
    let default_val = defaults.agent_show_activity_ticker;
    setting_row_ex(
        "Live activity ticker",
        Some("Display a streaming status ticker with live tool and thinking progress."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-activity-ticker",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_show_activity_ticker = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-activity-ticker")
            .checked(settings.agent_show_activity_ticker)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_show_activity_ticker = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_usage_timings_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let checked = settings.agent_show_token_counts
        || settings.agent_show_session_cost
        || settings.agent_show_tool_timings;
    let modified = settings.agent_show_token_counts != defaults.agent_show_token_counts
        || settings.agent_show_session_cost != defaults.agent_show_session_cost
        || settings.agent_show_tool_timings != defaults.agent_show_tool_timings;
    let d_tokens = defaults.agent_show_token_counts;
    let d_cost = defaults.agent_show_session_cost;
    let d_timings = defaults.agent_show_tool_timings;

    setting_row_ex(
        "Show usage & timings",
        Some("Display token counts, estimated session cost, and tool execution durations."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-usage-timings",
                move |this, _, cx| {
                    this.mutate_settings(
                        |s| {
                            s.agent_show_token_counts = d_tokens;
                            s.agent_show_session_cost = d_cost;
                            s.agent_show_tool_timings = d_timings;
                        },
                        cx,
                    );
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-usage-timings")
            .checked(checked)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(
                    |s| {
                        s.agent_show_token_counts = val;
                        s.agent_show_session_cost = val;
                        s.agent_show_tool_timings = val;
                    },
                    cx,
                );
            }))
            .into_any_element(),
    )
}

fn render_prompt_rail_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.agent_show_prompt_rail != defaults.agent_show_prompt_rail;
    let default_val = defaults.agent_show_prompt_rail;
    setting_row_ex(
        "Right-edge prompt rail",
        Some("Subtle turn minimap ticks along the right margin for fast navigation."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-agent-prompt-rail",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.agent_show_prompt_rail = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("agent-prompt-rail")
            .checked(settings.agent_show_prompt_rail)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.agent_show_prompt_rail = val, cx);
            }))
            .into_any_element(),
    )
}

// ── Section 5: Collapsible Agent Binary Paths ────────────────────────────────

fn render_binary_paths_body(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let c = &shell.settings_controls;
    let agent_inputs = [
        (AgentKind::Omp, &c.agent_omp_binary_input),
        (AgentKind::ClaudeCode, &c.agent_claude_binary_input),
        (AgentKind::Antigravity, &c.agent_antigravity_binary_input),
        (AgentKind::Codex, &c.agent_codex_binary_input),
        (AgentKind::Pi, &c.agent_pi_binary_input),
    ];

    let mut rows: Vec<AnyElement> = Vec::with_capacity(agent_inputs.len() * 2);
    for (idx, (kind, input_entity)) in agent_inputs.into_iter().enumerate() {
        if idx > 0 {
            rows.push(row_hairline(tokens));
        }

        let custom_override = settings.agent_binary_override(kind).is_some();
        let resolved = resolve_agent_binary(kind, settings.agent_binary_override(kind));
        let detected = resolved.is_some();
        let accent = rgb_hex(kind.accent_hex());
        let detail = if let Some(path) = resolved {
            format!("{} · {}", kind.protocol_label(), path.display())
        } else {
            format!(
                "{} · {} not found on PATH",
                kind.protocol_label(),
                kind.cli_binary_name()
            )
        };

        let reset_btn = custom_override.then(|| {
            inline_reset_button(
                format!("reset-agent-bin-{}", kind.short_name()),
                move |this, window, cx| {
                    this.mutate_settings(|s| s.set_agent_binary_override(kind, None), cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls.sync_from_settings(&next, window, cx);
                },
                cx,
            )
        });

        rows.push(
            div()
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
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            div()
                                .w(px(22.0))
                                .h(px(22.0))
                                .flex_none()
                                .rounded(px(6.0))
                                .bg(recessed_bg(tokens))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_provider_svg(kind.brand_icon_key(), 12.0, accent)),
                        )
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
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .text_size(px(12.2))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child(kind.display_name()),
                                        )
                                        .child(status_indicator(
                                            if detected { "Detected" } else { "Not found" },
                                            if detected {
                                                tokens.success
                                            } else {
                                                tokens.text_faint
                                            },
                                            tokens,
                                        ))
                                        .when(custom_override, |el| {
                                            el.child(
                                                div()
                                                    .w(px(5.0))
                                                    .h(px(5.0))
                                                    .rounded_full()
                                                    .bg(tokens.accent),
                                            )
                                        })
                                        .when_some(reset_btn, |el, btn| el.child(btn)),
                                )
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_muted)
                                        .truncate()
                                        .child(detail),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(204.0)).child(Input::new(input_entity).small()))
                        .child(
                            Button::new(SharedString::from(format!(
                                "agent-bin-open-{}",
                                kind.short_name()
                            )))
                            .label("Open")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_agent_kind(kind, window, cx);
                            })),
                        ),
                )
                .into_any_element(),
        );
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .children(rows)
        .child(
            div()
                .pt(px(6.0))
                .child(section_footnote(
                    "Leave any path blank to auto-detect the agent binary on PATH.",
                    tokens,
                )),
        )
        .into_any_element()
}
