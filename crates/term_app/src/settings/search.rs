//! True Inline Search & Modified-Only Filter Engine for TermEmu Settings.
//!
//! Provides:
//! - Accurate `count_modified_settings` against `AppSettings::default()` with float
//!   slider tolerance (`> 1e-4`) so floating-point rounding never triggers false positives.
//! - Declarative `SettingDescriptor` registry rendering real live interactive controls
//!   (`Switch`, `segmented_control`, `choice_chip`, `setting_slider_row`, `Input`) with
//!   subtle modified indicators and 1-click inline `Reset` buttons.
//! - Multi-token case-insensitive inline search across controls, `THEME_PACKS`,
//!   `SHORTCUT_DEFS`, Agent Vault API keys / CLI sign-in, and live OMP config keys.
//! - `Modified` filter page listing only customized settings, custom keyboard shortcuts,
//!   and overridden OMP keys with per-item 1-click Reset.

use crate::actions::{
    SHORTCUT_DEFS, ShortcutDef, effective_binding, format_keystroke_display,
    register_keybindings_with_overrides,
};
use crate::settings::SettingsCategory;
use crate::settings::components::{
    choice_chip, inline_reset_button, neutral_plate_bg, recessed_bg, section_group, section_panel,
    segmented_control, setting_row_ex, setting_slider_row, status_indicator,
};
use crate::shell::ShellView;
use crate::theme::{
    AppThemeState, DynamicThemePack, ThemeSource, ThemeTokens, all_available_themes, px,
    resolve_effective_theme_pack, rgb_hex,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::slider::SliderState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use std::path::Path;
use term_core::{
    AccentPreset, AgentApiKeyStatus, AgentBackdropStyle, AgentChatStyle, AgentComposerLayout,
    AgentComposerShape, AgentContextBarStyle, AgentDensity, AgentDiffViewStyle, AgentFontStyle,
    AgentHeroStyle, AgentInterfaceMode, AgentIsolationMode, AgentKind, AgentOpenPlacement,
    AgentPermissionMode, AgentSandboxMode, AgentStatusBarStyle, AgentSubagentDockStyle,
    AgentThinkingStyle, AgentToolVisualStyle, AgentTranscriptWidth, AgentUserBubbleStyle,
    AppSettings, AppearanceMode, BackgroundFit, BellBehavior, CloseOnExit, CursorStyleSetting,
    EditorKeymap, LayoutMode, NOTIFICATION_SOUNDS, OmpConfigEntry, OmpLiveConfig, PointerShape,
    PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill, PromptFrame,
    PromptGitStyle, PromptPreset, PromptSeparator, PromptShape, RailSide, ScrollbarVisibility,
    UiDensity, WindowMaterial, agent_api_key_status, play_notification_sound,
};

const FLOAT_TOLERANCE: f32 = 1e-4;
const MAX_SHORTCUT_SEARCH_HITS: usize = 12;
const MAX_OMP_SEARCH_HITS: usize = 15;

const SCROLLBACK_PRESETS: &[(usize, &str)] = &[
    (2_000, "2k"),
    (5_000, "5k"),
    (10_000, "10k"),
    (25_000, "25k"),
    (50_000, "50k"),
];

#[inline]
fn f32_modified(current: f32, default: f32) -> bool {
    (current - default).abs() > FLOAT_TOLERANCE
}

#[inline]
fn opt_str_normalized(val: &Option<String>) -> Option<&str> {
    val.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Declarative descriptor for a single live-editable `AppSettings` control.
pub struct SettingDescriptor {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub keywords: &'static str,
    pub category: SettingsCategory,
    pub is_modified: fn(&AppSettings, &AppSettings) -> bool,
    pub render_row:
        fn(&ShellView, &AppSettings, &AppSettings, &ThemeTokens, &mut Context<ShellView>) -> AnyElement,
}

#[derive(Debug, Clone, Copy)]
struct ApiKeySearchEntry {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    env_var: &'static str,
    login_cmd: &'static str,
    agent_kind: AgentKind,
    keywords: &'static str,
}

const API_KEY_SEARCH_ENTRIES: &[ApiKeySearchEntry] = &[
    ApiKeySearchEntry {
        id: "anthropic-claude",
        title: "Anthropic · Claude Code",
        subtitle: "API key & OAuth login for Claude Code, OMP, and Pi.",
        env_var: "ANTHROPIC_API_KEY",
        login_cmd: "claude auth login",
        agent_kind: AgentKind::ClaudeCode,
        keywords: "api key auth login oauth vault secret token anthropic claude code",
    },
    ApiKeySearchEntry {
        id: "openai-codex",
        title: "OpenAI · Codex",
        subtitle: "API key & CLI sign-in for OpenAI Codex, OMP, and Pi.",
        env_var: "OPENAI_API_KEY",
        login_cmd: "codex login",
        agent_kind: AgentKind::Codex,
        keywords: "api key auth login oauth vault secret token openai codex gpt",
    },
    ApiKeySearchEntry {
        id: "gemini-antigravity",
        title: "Gemini · Antigravity",
        subtitle: "API key & sign-in for Antigravity CLI, Gemini, OMP, and Pi.",
        env_var: "GEMINI_API_KEY",
        login_cmd: "agy login",
        agent_kind: AgentKind::Antigravity,
        keywords: "api key auth login oauth vault secret token gemini google antigravity agy",
    },
    ApiKeySearchEntry {
        id: "openrouter-omp",
        title: "OpenRouter · OMP",
        subtitle: "Multi-provider API key forwarded to OMP and Pi sessions.",
        env_var: "OPENROUTER_API_KEY",
        login_cmd: "omp login",
        agent_kind: AgentKind::Omp,
        keywords: "api key auth login oauth vault secret token openrouter omp oh-my-pi",
    },
    ApiKeySearchEntry {
        id: "omp-cli-auth",
        title: "OMP · CLI Sign-in",
        subtitle: "Authenticate OMP provider OAuth sessions or store keys in Vault.",
        env_var: "ANTHROPIC_API_KEY",
        login_cmd: "omp login",
        agent_kind: AgentKind::Omp,
        keywords: "api key auth login oauth vault secret omp oh-my-pi provider",
    },
    ApiKeySearchEntry {
        id: "pi-cli-auth",
        title: "Pi · CLI Sign-in",
        subtitle: "Authenticate Pi coding agent or store provider keys in Vault.",
        env_var: "ANTHROPIC_API_KEY",
        login_cmd: "pi auth login anthropic",
        agent_kind: AgentKind::Pi,
        keywords: "api key auth login oauth vault secret pi coding agent",
    },
];

// ── Shared inline control row builders ───────────────────────────────────────

fn chip_wrap(chips: Vec<AnyElement>, max_w: f32) -> AnyElement {
    div()
        .max_w(px(max_w))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .children(chips)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn switch_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    current: bool,
    default: bool,
    set: fn(&mut AppSettings, bool),
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = current != default;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, _, cx| {
                this.mutate_settings(move |s| set(s, default), cx);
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
        Switch::new(SharedString::from(format!("sr-sw-{id}")))
            .checked(current)
            .on_click(cx.listener(move |this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(move |s| set(s, val), cx);
            }))
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn slider_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    value_label: String,
    slider: &Entity<SliderState>,
    modified: bool,
    reset: fn(&mut AppSettings),
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, window, cx| {
                this.mutate_settings(reset, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, window, cx);
            },
            cx,
        )
    });
    setting_slider_row(
        label,
        Some(description),
        value_label,
        slider,
        modified,
        reset_btn,
        false,
        tokens,
    )
}

#[allow(clippy::too_many_arguments)]
fn input_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    input: &Entity<InputState>,
    modified: bool,
    reset: fn(&mut AppSettings),
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, window, cx| {
                this.mutate_settings(reset, cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, window, cx);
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
        div()
            .w(px(210.0))
            .child(Input::new(input).small())
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn enum_segmented_row<T: Copy + PartialEq + 'static, const N: usize>(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    current: T,
    default: T,
    options: [(&'static str, T); N],
    set: fn(&mut AppSettings, T),
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = current != default;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, _, cx| {
                this.mutate_settings(move |s| set(s, default), cx);
            },
            cx,
        )
    });
    let seg_opts: [(&'static str, bool); N] = std::array::from_fn(|i| {
        let (lbl, val) = options[i];
        (lbl, val == current)
    });
    let values: [T; N] = std::array::from_fn(|i| options[i].1);
    setting_row_ex(
        label,
        Some(description),
        modified,
        reset_btn,
        tokens,
        segmented_control(
            id,
            seg_opts,
            tokens,
            move |idx, this, _, cx| {
                if let Some(&val) = values.get(idx) {
                    this.mutate_settings(move |s| set(s, val), cx);
                }
            },
            cx,
        ),
    )
}

#[allow(clippy::too_many_arguments)]
fn enum_chips_row<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    current: T,
    default: T,
    options: &'static [T],
    label_of: fn(T) -> &'static str,
    set: fn(&mut AppSettings, T),
    max_w: f32,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = current != default;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, _, cx| {
                this.mutate_settings(move |s| set(s, default), cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = options
        .iter()
        .enumerate()
        .map(|(idx, &opt)| {
            choice_chip(
                format!("sr-chip-{id}-{idx}"),
                label_of(opt),
                opt == current,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(move |s| set(s, opt), cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        label,
        Some(description),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, max_w),
    )
}

fn format_pct(v: f32) -> String {
    format!("{}%", (v * 100.0).round() as i32)
}

fn format_signed_pct(v: f32) -> String {
    let n = (v * 100.0).round() as i32;
    if n > 0 {
        format!("+{n}%")
    } else {
        format!("{n}%")
    }
}

fn format_px(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{}px", v.round() as i32)
    } else {
        format!("{v:.1}px")
    }
}

// ── Custom inline control renderers for settings with rich side effects ──────

fn render_appearance_mode_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.appearance_mode != d.appearance_mode;
    let default_mode = d.appearance_mode;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-appearance_mode",
            move |this, _, cx| {
                this.set_appearance_mode(default_mode, cx);
            },
            cx,
        )
    });
    setting_row_ex(
        "Appearance mode",
        Some("Switch between Dark, Light, and System appearance modes."),
        modified,
        reset_btn,
        tokens,
        segmented_control(
            "sr-seg-appearance-mode",
            [
                ("Dark", s.appearance_mode == AppearanceMode::Dark),
                ("Light", s.appearance_mode == AppearanceMode::Light),
                ("System", s.appearance_mode == AppearanceMode::System),
            ],
            tokens,
            |idx, this, _, cx| {
                let mode = match idx {
                    0 => AppearanceMode::Dark,
                    1 => AppearanceMode::Light,
                    _ => AppearanceMode::System,
                };
                this.set_appearance_mode(mode, cx);
            },
            cx,
        ),
    )
}

fn render_theme_id_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = !s.theme_dark.eq_ignore_ascii_case(&d.theme_dark)
        || !s.theme_light.eq_ignore_ascii_case(&d.theme_light);
    let pack = resolve_effective_theme_pack(s, None, tokens.is_dark);
    let def_dark = d.theme_dark.clone();
    let def_light = d.theme_light.clone();
    let def_active = d.active_theme_id(tokens.is_dark).to_string();
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-theme_id",
            move |this, _, cx| {
                let dd = def_dark.clone();
                let dl = def_light.clone();
                this.mutate_settings(
                    move |cfg| {
                        cfg.theme_dark = dd;
                        cfg.theme_light = dl;
                    },
                    cx,
                );
                this.apply_theme_pack(&def_active, cx);
            },
            cx,
        )
    });
    let swatch = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.term_bg))
                        .border_1()
                        .border_color(tokens.border_strong),
                )
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.accent_rgb)),
                )
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.ansi[2])),
                ),
        )
        .child(
            div()
                .text_size(px(11.8))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .child(pack.name),
        )
        .child(
            Button::new("sr-theme-browse-btn")
                .label("Browse")
                .ghost()
                .xsmall()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settings_ui.modified_only = false;
                    this.settings_ui.open_disclosures.insert("appearance-themes");
                    this.select_settings_category(SettingsCategory::Appearance, window, cx);
                })),
        )
        .into_any_element();

    setting_row_ex(
        "Color scheme",
        Some("Active terminal and chrome color palette."),
        modified,
        reset_btn,
        tokens,
        swatch,
    )
}

fn render_rail_side_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.rail_side != d.rail_side;
    let default_side = d.rail_side;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-rail_side",
            move |this, _, cx| {
                this.set_rail_side(default_side, cx);
            },
            cx,
        )
    });
    setting_row_ex(
        "Rail side",
        Some("Anchor the translucent Rail tab sidebar to the left or right edge."),
        modified,
        reset_btn,
        tokens,
        segmented_control(
            "sr-seg-rail-side",
            [
                ("Left", s.rail_side == RailSide::Left),
                ("Right", s.rail_side == RailSide::Right),
            ],
            tokens,
            |idx, this, _, cx| {
                let side = if idx == 0 {
                    RailSide::Left
                } else {
                    RailSide::Right
                };
                this.set_rail_side(side, cx);
            },
            cx,
        ),
    )
}

fn render_rail_collapsed_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.rail_collapsed != d.rail_collapsed;
    let default_val = d.rail_collapsed;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-rail_collapsed",
            move |this, _, cx| {
                if cx.global::<AppThemeState>().settings.rail_collapsed != default_val {
                    this.toggle_rail_collapsed(cx);
                }
            },
            cx,
        )
    });
    setting_row_ex(
        "Collapse rail (⌘B)",
        Some("Collapse the vertical Rail sidebar into a slim edge toggle."),
        modified,
        reset_btn,
        tokens,
        Switch::new("sr-sw-rail_collapsed")
            .checked(s.rail_collapsed)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                if cx.global::<AppThemeState>().settings.rail_collapsed != *next {
                    this.toggle_rail_collapsed(cx);
                }
            }))
            .into_any_element(),
    )
}

fn render_wallpaper_image_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let path = s.background_image.path.trim();
    let has_wallpaper = !path.is_empty();
    let modified = path != d.background_image.path.trim();
    let filename = if has_wallpaper {
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_string()
    } else {
        "None".to_string()
    };
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-background_image_path",
            |this, window, cx| {
                this.clear_wallpaper_image(window, cx);
            },
            cx,
        )
    });
    let controls = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .max_w(px(150.0))
                .truncate()
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(5.0))
                .bg(recessed_bg(tokens))
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.8))
                .text_color(if has_wallpaper {
                    tokens.text
                } else {
                    tokens.text_faint
                })
                .child(filename),
        )
        .child(
            Button::new("sr-wallpaper-choose")
                .label("Choose…")
                .ghost()
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pick_wallpaper_image_dialog(cx);
                })),
        )
        .when(has_wallpaper, |el| {
            el.child(
                Button::new("sr-wallpaper-clear")
                    .label("Clear")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_wallpaper_image(window, cx);
                    })),
            )
        })
        .into_any_element();

    setting_row_ex(
        "Background image",
        Some("Optional wallpaper image rendered beneath translucent terminal panes."),
        modified,
        reset_btn,
        tokens,
        controls,
    )
}

fn render_show_hidden_files_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.show_hidden_files != d.show_hidden_files;
    let default_val = d.show_hidden_files;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-show_hidden_files",
            move |this, _, cx| {
                this.set_show_hidden_files(default_val, cx);
            },
            cx,
        )
    });
    setting_row_ex(
        "Show hidden files",
        Some("Display dotfiles and hidden directories in the Files explorer."),
        modified,
        reset_btn,
        tokens,
        Switch::new("sr-sw-show_hidden_files")
            .checked(s.show_hidden_files)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                this.set_show_hidden_files(*next, cx);
            }))
            .into_any_element(),
    )
}

fn render_agent_permission_mode_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.agent_permission_mode != d.agent_permission_mode;
    let default_val = d.agent_permission_mode;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-agent_permission_mode",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| cfg.agent_permission_mode = default_val, cx);
                this.sync_agent_sandbox_policies(cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = AgentPermissionMode::ALL
        .iter()
        .enumerate()
        .map(|(idx, &mode)| {
            choice_chip(
                format!("sr-chip-agent_permission_mode-{idx}"),
                mode.label(),
                s.agent_permission_mode == mode,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(move |cfg| cfg.agent_permission_mode = mode, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Permission mode",
        Some("Tool approval policy for commands and file edits during Agent runs."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 360.0),
    )
}

fn render_agent_sandbox_mode_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.agent_sandbox_mode != d.agent_sandbox_mode;
    let default_val = d.agent_sandbox_mode;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-agent_sandbox_mode",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| cfg.agent_sandbox_mode = default_val, cx);
                this.sync_agent_sandbox_policies(cx);
            },
            cx,
        )
    });
    setting_row_ex(
        "Sandbox mode",
        Some("OS filesystem sandboxing enforced around spawned Agent sessions."),
        modified,
        reset_btn,
        tokens,
        segmented_control(
            "sr-seg-agent-sandbox-mode",
            [
                ("Off", s.agent_sandbox_mode == AgentSandboxMode::Off),
                (
                    "Workspace write",
                    s.agent_sandbox_mode == AgentSandboxMode::WorkspaceWrite,
                ),
                (
                    "Read-only",
                    s.agent_sandbox_mode == AgentSandboxMode::ReadOnly,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let mode = AgentSandboxMode::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(AgentSandboxMode::WorkspaceWrite);
                this.mutate_settings(move |cfg| cfg.agent_sandbox_mode = mode, cx);
                this.sync_agent_sandbox_policies(cx);
            },
            cx,
        ),
    )
}

fn render_agent_sandbox_network_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.agent_sandbox_network_access != d.agent_sandbox_network_access;
    let default_val = d.agent_sandbox_network_access;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-agent_sandbox_network_access",
            move |this, _, cx| {
                this.mutate_settings(
                    move |cfg| cfg.agent_sandbox_network_access = default_val,
                    cx,
                );
                this.sync_agent_sandbox_policies(cx);
            },
            cx,
        )
    });
    setting_row_ex(
        "Sandbox network access",
        Some("Allow outbound network connections when OS sandboxing is active."),
        modified,
        reset_btn,
        tokens,
        Switch::new("sr-sw-agent_sandbox_network_access")
            .checked(s.agent_sandbox_network_access)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(move |cfg| cfg.agent_sandbox_network_access = val, cx);
                this.sync_agent_sandbox_policies(cx);
            }))
            .into_any_element(),
    )
}

fn render_restore_session_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.restore_session_on_launch != d.restore_session_on_launch;
    let default_val = d.restore_session_on_launch;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-restore_session_on_launch",
            move |this, _, cx| {
                this.mutate_settings(
                    move |cfg| cfg.restore_session_on_launch = default_val,
                    cx,
                );
                if default_val {
                    this.schedule_session_save(cx);
                }
            },
            cx,
        )
    });
    setting_row_ex(
        "Restore session on launch",
        Some("Reopen previous tabs, split trees, and working directories on startup."),
        modified,
        reset_btn,
        tokens,
        Switch::new("sr-sw-restore_session_on_launch")
            .checked(s.restore_session_on_launch)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(move |cfg| cfg.restore_session_on_launch = val, cx);
                if val {
                    this.schedule_session_save(cx);
                }
            }))
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn mcp_switch_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    current: bool,
    default: bool,
    set: fn(&mut AppSettings, bool),
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = current != default;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            format!("sr-rst-{id}"),
            move |this, _, cx| {
                this.mutate_settings(move |s| set(s, default), cx);
                this.sync_all_agent_mcp_servers(cx);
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
        Switch::new(SharedString::from(format!("sr-sw-{id}")))
            .checked(current)
            .on_click(cx.listener(move |this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(move |s| set(s, val), cx);
                this.sync_all_agent_mcp_servers(cx);
            }))
            .into_any_element(),
    )
}

fn render_layout_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.layout != d.layout;
    let default_layout = d.layout;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-layout",
            move |this, _, cx| {
                this.set_layout_mode(default_layout, cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = LayoutMode::ALL
        .iter()
        .enumerate()
        .map(|(idx, &mode)| {
            choice_chip(
                format!("sr-chip-layout-{idx}"),
                mode.label(),
                s.layout == mode,
                tokens,
                move |this, _, cx| {
                    this.set_layout_mode(mode, cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Layout mode",
        Some("Choose window chrome structure (Rail, Float, Studio, Dock, Focus)."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 360.0),
    )
}

fn render_accent_preset_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.accent_preset != d.accent_preset;
    let default_accent = d.accent_preset;
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-accent_preset",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| cfg.accent_preset = default_accent, cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = AccentPreset::ALL
        .iter()
        .enumerate()
        .map(|(idx, &preset)| {
            let active = s.accent_preset == preset;
            let border_col = if active {
                tokens.border_strong
            } else {
                tokens.border_subtle
            };
            let dot_color = preset
                .swatch_rgb()
                .map(rgb_hex)
                .unwrap_or(tokens.accent);
            div()
                .id(SharedString::from(format!("sr-chip-accent-{idx}")))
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
                .when(!active, |el| el.hover(move |st| st.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.3))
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
                    this.mutate_settings(move |cfg| cfg.accent_preset = preset, cx);
                }))
                .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(dot_color))
                .child(preset.label())
                .into_any_element()
        })
        .collect();
    setting_row_ex(
        "Accent preset",
        Some("Override the theme's signature highlight accent color."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 360.0),
    )
}

fn render_scrollback_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.scrollback_lines != d.scrollback_lines;
    let default_lines = d.scrollback_lines;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-scrollback_lines",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| cfg.scrollback_lines = default_lines, cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = SCROLLBACK_PRESETS
        .iter()
        .enumerate()
        .map(|(idx, &(lines, lbl))| {
            choice_chip(
                format!("sr-chip-scrollback-{idx}"),
                lbl,
                s.scrollback_lines == lines,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(move |cfg| cfg.scrollback_lines = lines, cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Scrollback lines",
        Some("Maximum lines retained in terminal scrollback history."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 320.0),
    )
}

fn render_prompt_preset_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.prompt.preset != d.prompt.preset;
    let default_preset = d.prompt.preset;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-prompt_preset",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| cfg.prompt.apply_preset(default_preset), cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = PromptPreset::ALL
        .iter()
        .enumerate()
        .map(|(idx, &preset)| {
            choice_chip(
                format!("sr-chip-prompt-preset-{idx}"),
                preset.label(),
                s.prompt.preset == preset,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(move |cfg| cfg.prompt.apply_preset(preset), cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Prompt preset",
        Some("Apply one of 14 curated zero-fork pure-zsh prompt styles."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 380.0),
    )
}

fn render_prompt_segments_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.prompt.left_segments != d.prompt.left_segments
        || s.prompt.right_segments != d.prompt.right_segments;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-prompt_segments",
            |this, _, cx| {
                let def = AppSettings::default().prompt;
                this.mutate_settings(
                    move |cfg| {
                        cfg.prompt.left_segments = def.left_segments.clone();
                        cfg.prompt.right_segments = def.right_segments.clone();
                    },
                    cx,
                );
            },
            cx,
        )
    });
    let summary = format!(
        "{} left · {} right",
        s.prompt.left_segments.len(),
        s.prompt.right_segments.len()
    );
    setting_row_ex(
        "Prompt segments",
        Some("Configure which segments render on the left and right prompt rails."),
        modified,
        reset_btn,
        tokens,
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(11.0))
                    .text_color(tokens.text_muted)
                    .child(summary),
            )
            .child(
                Button::new("sr-prompt-segments-open")
                    .label("Customize")
                    .ghost()
                    .xsmall()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings_ui.modified_only = false;
                        this.select_settings_category(SettingsCategory::Prompt, window, cx);
                    })),
            )
            .into_any_element(),
    )
}

fn render_agent_chat_style_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = s.agent_chat_style != d.agent_chat_style;
    let default_style = d.agent_chat_style;
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-agent_chat_style",
            move |this, _, cx| {
                this.mutate_settings(move |cfg| default_style.apply_preset_to(cfg), cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = AgentChatStyle::ALL
        .iter()
        .enumerate()
        .map(|(idx, &style)| {
            choice_chip(
                format!("sr-chip-agent-style-{idx}"),
                style.label(),
                s.agent_chat_style == style,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(move |cfg| style.apply_preset_to(cfg), cx);
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Chat style preset",
        Some("Switch Agent transcript aesthetics (Reader, Console, Timeline, Whisper, and more)."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 360.0),
    )
}

fn render_notification_sound_row(
    _shell: &ShellView,
    s: &AppSettings,
    d: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = !s.notifications.sound.eq_ignore_ascii_case(&d.notifications.sound);
    let default_sound = d.notifications.sound.clone();
    let reset_btn = modified.then(|| {
        inline_reset_button(
            "sr-rst-notifications_sound",
            move |this, _, cx| {
                let target = default_sound.clone();
                this.mutate_settings(move |cfg| cfg.notifications.sound = target, cx);
            },
            cx,
        )
    });
    let chips: Vec<AnyElement> = NOTIFICATION_SOUNDS
        .iter()
        .enumerate()
        .map(|(idx, &snd)| {
            choice_chip(
                format!("sr-chip-notif-sound-{idx}"),
                snd,
                s.notifications.sound.eq_ignore_ascii_case(snd),
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(
                        move |cfg| cfg.notifications.sound = snd.to_string(),
                        cx,
                    );
                    if !snd.eq_ignore_ascii_case("off") {
                        play_notification_sound(snd);
                    }
                },
                cx,
            )
        })
        .collect();
    setting_row_ex(
        "Notification sound",
        Some("macOS alert chime played for incoming notifications (select Off to mute)."),
        modified,
        reset_btn,
        tokens,
        chip_wrap(chips, 360.0),
    )
}

// ── Declarative Registry Macros ──────────────────────────────────────────────

macro_rules! bool_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $get:expr, $set:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: |s, d| ($get)(s) != ($get)(d),
            render_row: |_shell, s, d, tokens, cx| {
                switch_row($id, $label, $desc, ($get)(s), ($get)(d), $set, tokens, cx)
            },
        }
    };
}

macro_rules! slider_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $ctrl:ident, $get:expr, $fmt:expr, $reset:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: |s, d| f32_modified(($get)(s), ($get)(d)),
            render_row: |shell, s, d, tokens, cx| {
                let get: fn(&AppSettings) -> f32 = $get;
                let fmt: fn(f32) -> String = $fmt;
                let cur = get(s);
                let def = get(d);
                slider_row(
                    $id,
                    $label,
                    $desc,
                    fmt(cur),
                    &shell.settings_controls.$ctrl,
                    f32_modified(cur, def),
                    $reset,
                    tokens,
                    cx,
                )
            },
        }
    };
}

macro_rules! input_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $ctrl:ident, $is_mod:expr, $reset:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: $is_mod,
            render_row: |shell, s, d, tokens, cx| {
                let check: fn(&AppSettings, &AppSettings) -> bool = $is_mod;
                input_row(
                    $id,
                    $label,
                    $desc,
                    &shell.settings_controls.$ctrl,
                    check(s, d),
                    $reset,
                    tokens,
                    cx,
                )
            },
        }
    };
}

macro_rules! seg_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $get:expr, $set:expr, $opts:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: |s, d| ($get)(s) != ($get)(d),
            render_row: |_shell, s, d, tokens, cx| {
                enum_segmented_row(
                    $id,
                    $label,
                    $desc,
                    ($get)(s),
                    ($get)(d),
                    $opts,
                    $set,
                    tokens,
                    cx,
                )
            },
        }
    };
}

macro_rules! chips_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $get:expr, $set:expr, $all:expr, $lbl:expr, $max_w:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: |s, d| ($get)(s) != ($get)(d),
            render_row: |_shell, s, d, tokens, cx| {
                enum_chips_row(
                    $id,
                    $label,
                    $desc,
                    ($get)(s),
                    ($get)(d),
                    $all,
                    $lbl,
                    $set,
                    $max_w,
                    tokens,
                    cx,
                )
            },
        }
    };
}

macro_rules! mcp_bool_desc {
    ($id:expr, $label:expr, $desc:expr, $kw:expr, $cat:expr, $get:expr, $set:expr) => {
        SettingDescriptor {
            id: $id,
            label: $label,
            description: $desc,
            keywords: $kw,
            category: $cat,
            is_modified: |s, d| ($get)(s) != ($get)(d),
            render_row: |_shell, s, d, tokens, cx| {
                mcp_switch_row($id, $label, $desc, ($get)(s), ($get)(d), $set, tokens, cx)
            },
        }
    };
}

/// Complete declarative registry of live-editable TermEmu settings.
pub const SETTING_REGISTRY: &[SettingDescriptor] = &[
    // ── Appearance ───────────────────────────────────────────────────────────
    SettingDescriptor {
        id: "appearance_mode",
        label: "Appearance mode",
        description: "Switch between Dark, Light, and System appearance modes.",
        keywords: "dark light system auto macos mode theme appearance surface",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.appearance_mode != d.appearance_mode,
        render_row: render_appearance_mode_row,
    },
    SettingDescriptor {
        id: "theme_id",
        label: "Color scheme",
        description: "Active terminal and chrome color palette.",
        keywords: "theme palette color scheme obsidian tokyo catppuccin nord vesper custom import",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| {
            !s.theme_dark.eq_ignore_ascii_case(&d.theme_dark)
                || !s.theme_light.eq_ignore_ascii_case(&d.theme_light)
        },
        render_row: render_theme_id_row,
    },
    bool_desc!(
        "follow_omp_theme",
        "Follow OMP theme",
        "Sync active color scheme automatically with ~/.omp/agent/config.yml.",
        "omp theme sync follow color scheme palette",
        SettingsCategory::Appearance,
        |s: &AppSettings| s.follow_omp_theme,
        |s: &mut AppSettings, v| s.follow_omp_theme = v
    ),
    seg_desc!(
        "window_material",
        "Window material",
        "Control native macOS vibrancy vs transparent or opaque surfaces.",
        "glass liquid clear solid vibrancy blur translucent backdrop opacity",
        SettingsCategory::Appearance,
        |s: &AppSettings| s.window_material,
        |s: &mut AppSettings, v| s.window_material = v,
        [
            ("Liquid Glass", WindowMaterial::LiquidGlass),
            ("Clear", WindowMaterial::Clear),
            ("Solid", WindowMaterial::Solid),
        ]
    ),
    SettingDescriptor {
        id: "layout",
        label: "Layout mode",
        description: "Choose window chrome structure (Rail, Float, Studio, Dock, Focus).",
        keywords: "layout chrome rail float studio dock focus sidebar taskbar tabs",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.layout != d.layout,
        render_row: render_layout_row,
    },
    SettingDescriptor {
        id: "rail_side",
        label: "Rail side",
        description: "Anchor the translucent Rail tab sidebar to the left or right edge.",
        keywords: "rail sidebar edge left right position",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.rail_side != d.rail_side,
        render_row: render_rail_side_row,
    },
    slider_desc!(
        "rail_width",
        "Rail width",
        "Width of the vertical workspace sidebar in Rail layout (160–380 px).",
        "rail width sidebar size geometry",
        SettingsCategory::Appearance,
        rail_width_slider,
        |s: &AppSettings| s.rail_width,
        format_px,
        |s: &mut AppSettings| s.rail_width = AppSettings::default().rail_width
    ),
    SettingDescriptor {
        id: "rail_collapsed",
        label: "Collapse rail (⌘B)",
        description: "Collapse the vertical Rail sidebar into a slim edge toggle.",
        keywords: "rail collapsed hide sidebar toggle fold",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.rail_collapsed != d.rail_collapsed,
        render_row: render_rail_collapsed_row,
    },
    SettingDescriptor {
        id: "accent_preset",
        label: "Accent preset",
        description: "Override the theme's signature highlight accent color.",
        keywords: "accent color tint highlight lavender sky emerald amber rose coral cyan mono",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.accent_preset != d.accent_preset,
        render_row: render_accent_preset_row,
    },
    seg_desc!(
        "ui_density",
        "UI density",
        "Adjust row height and chrome breathing room across tabs and panels.",
        "density compact comfortable spacious spacing ui chrome",
        SettingsCategory::Appearance,
        |s: &AppSettings| s.ui_density,
        |s: &mut AppSettings, v| s.ui_density = v,
        [
            ("Compact", UiDensity::Compact),
            ("Comfortable", UiDensity::Comfortable),
            ("Spacious", UiDensity::Spacious),
        ]
    ),
    slider_desc!(
        "app_zoom",
        "App zoom",
        "Scale the overall TermEmu interface chrome and typography.",
        "zoom scale ui magnification percentage",
        SettingsCategory::Appearance,
        app_zoom,
        |s: &AppSettings| s.app_zoom,
        format_pct,
        |s: &mut AppSettings| s.app_zoom = AppSettings::default().app_zoom
    ),
    bool_desc!(
        "reduce_motion",
        "Reduce motion",
        "Minimize interface transitions and animated entrance effects.",
        "motion animation accessibility reduced transitions",
        SettingsCategory::Appearance,
        |s: &AppSettings| s.reduce_motion,
        |s: &mut AppSettings, v| s.reduce_motion = v
    ),
    slider_desc!(
        "window_opacity",
        "Window opacity",
        "Transparency of the window chrome and glass backing.",
        "opacity transparency alpha glass window background",
        SettingsCategory::Appearance,
        window_opacity,
        |s: &AppSettings| s.window_opacity,
        format_pct,
        |s: &mut AppSettings| s.window_opacity = AppSettings::default().window_opacity
    ),
    slider_desc!(
        "pane_opacity",
        "Pane opacity",
        "Surface opacity of active terminal and tool panes.",
        "opacity transparency alpha pane surface background",
        SettingsCategory::Appearance,
        pane_opacity,
        |s: &AppSettings| s.pane_opacity,
        format_pct,
        |s: &mut AppSettings| s.pane_opacity = AppSettings::default().pane_opacity
    ),
    slider_desc!(
        "unfocused_pane_opacity",
        "Unfocused pane opacity",
        "Subtle dimming applied to inactive split panes.",
        "opacity unfocused inactive dim split pane",
        SettingsCategory::Appearance,
        unfocused_opacity,
        |s: &AppSettings| s.unfocused_pane_opacity,
        format_pct,
        |s: &mut AppSettings| {
            s.unfocused_pane_opacity = AppSettings::default().unfocused_pane_opacity
        }
    ),
    slider_desc!(
        "chrome_contrast",
        "Chrome contrast",
        "Strengthen or soften borders and subtle surface contrast across chrome.",
        "contrast chrome borders legibility visibility",
        SettingsCategory::Appearance,
        chrome_contrast,
        |s: &AppSettings| s.chrome_contrast,
        format_pct,
        |s: &mut AppSettings| s.chrome_contrast = AppSettings::default().chrome_contrast
    ),
    slider_desc!(
        "pane_radius",
        "Pane corner radius",
        "Corner curvature of workspace panes and cards (0 px = square).",
        "radius corners geometry pane rounded",
        SettingsCategory::Appearance,
        pane_radius,
        |s: &AppSettings| s.pane_radius,
        format_px,
        |s: &mut AppSettings| s.pane_radius = AppSettings::default().pane_radius
    ),
    slider_desc!(
        "pane_padding",
        "Horizontal pane padding",
        "Left and right inner inset inside terminal panes.",
        "padding horizontal inset geometry spacing pane",
        SettingsCategory::Appearance,
        pane_padding,
        |s: &AppSettings| s.pane_padding,
        format_px,
        |s: &mut AppSettings| s.pane_padding = AppSettings::default().pane_padding
    ),
    slider_desc!(
        "pane_padding_y",
        "Vertical pane padding",
        "Top and bottom inner inset inside terminal panes.",
        "padding vertical inset geometry spacing pane",
        SettingsCategory::Appearance,
        pane_padding_y,
        |s: &AppSettings| s.pane_padding_y,
        format_px,
        |s: &mut AppSettings| s.pane_padding_y = AppSettings::default().pane_padding_y
    ),
    slider_desc!(
        "pane_margin",
        "Pane margin",
        "Outer gap separating split panes across all layouts (0 px = seamless).",
        "margin gap split spacing geometry pane",
        SettingsCategory::Appearance,
        pane_margin,
        |s: &AppSettings| s.pane_margin,
        format_px,
        |s: &mut AppSettings| s.pane_margin = AppSettings::default().pane_margin
    ),
    SettingDescriptor {
        id: "background_image_path",
        label: "Background image",
        description: "Optional wallpaper image rendered beneath translucent terminal panes.",
        keywords: "wallpaper background image photo picture cover contain",
        category: SettingsCategory::Appearance,
        is_modified: |s, d| s.background_image.path.trim() != d.background_image.path.trim(),
        render_row: render_wallpaper_image_row,
    },
    seg_desc!(
        "background_image_fit",
        "Wallpaper fit",
        "Scaling mode for the background wallpaper image (Cover or Contain).",
        "wallpaper background image fit cover contain scale",
        SettingsCategory::Appearance,
        |s: &AppSettings| s.background_image.fit,
        |s: &mut AppSettings, v| s.background_image.fit = v,
        [
            ("Cover", BackgroundFit::Cover),
            ("Contain", BackgroundFit::Contain),
        ]
    ),
    slider_desc!(
        "background_image_opacity",
        "Wallpaper opacity",
        "Visibility of the background wallpaper image.",
        "wallpaper background image opacity transparency alpha",
        SettingsCategory::Appearance,
        bg_opacity_slider,
        |s: &AppSettings| s.background_image.opacity,
        format_pct,
        |s: &mut AppSettings| {
            s.background_image.opacity = AppSettings::default().background_image.opacity
        }
    ),
    slider_desc!(
        "background_image_scrim",
        "Wallpaper readability scrim",
        "Theme-tinted veil over wallpaper to preserve terminal text legibility.",
        "wallpaper background image scrim readability dim overlay",
        SettingsCategory::Appearance,
        bg_scrim_slider,
        |s: &AppSettings| s.background_image.scrim,
        format_pct,
        |s: &mut AppSettings| {
            s.background_image.scrim = AppSettings::default().background_image.scrim
        }
    ),
    slider_desc!(
        "color_brightness",
        "Color brightness",
        "Real-time display brightness calibration across chrome and ANSI colors.",
        "color calibration adjust display brightness exposure reset",
        SettingsCategory::Appearance,
        brightness,
        |s: &AppSettings| s.color_adjustments.brightness,
        format_signed_pct,
        |s: &mut AppSettings| {
            s.color_adjustments.brightness = AppSettings::default().color_adjustments.brightness
        }
    ),
    slider_desc!(
        "color_contrast",
        "Color contrast",
        "Real-time display contrast calibration across chrome and ANSI colors.",
        "color calibration adjust display contrast reset",
        SettingsCategory::Appearance,
        contrast,
        |s: &AppSettings| s.color_adjustments.contrast,
        format_signed_pct,
        |s: &mut AppSettings| {
            s.color_adjustments.contrast = AppSettings::default().color_adjustments.contrast
        }
    ),
    slider_desc!(
        "color_gamma",
        "Color gamma",
        "Midtone gamma curve applied to rendered colors.",
        "color calibration adjust display gamma midtone reset",
        SettingsCategory::Appearance,
        gamma,
        |s: &AppSettings| s.color_adjustments.gamma,
        |v| format!("{v:.2}"),
        |s: &mut AppSettings| {
            s.color_adjustments.gamma = AppSettings::default().color_adjustments.gamma
        }
    ),
    slider_desc!(
        "color_saturation",
        "Color saturation",
        "Global chroma intensity across ANSI and UI tokens.",
        "color calibration adjust display saturation chroma reset",
        SettingsCategory::Appearance,
        saturation,
        |s: &AppSettings| s.color_adjustments.saturation,
        format_signed_pct,
        |s: &mut AppSettings| {
            s.color_adjustments.saturation = AppSettings::default().color_adjustments.saturation
        }
    ),
    slider_desc!(
        "color_vibrance",
        "Color vibrance",
        "Boost muted hues gently without oversaturating vivid accents.",
        "color calibration adjust display vibrance reset",
        SettingsCategory::Appearance,
        vibrance,
        |s: &AppSettings| s.color_adjustments.vibrance,
        format_signed_pct,
        |s: &mut AppSettings| {
            s.color_adjustments.vibrance = AppSettings::default().color_adjustments.vibrance
        }
    ),
    slider_desc!(
        "color_warmth",
        "Color warmth",
        "Shift display color temperature cooler or warmer.",
        "color calibration adjust display warmth temperature tint reset",
        SettingsCategory::Appearance,
        warmth,
        |s: &AppSettings| s.color_adjustments.warmth,
        format_signed_pct,
        |s: &mut AppSettings| {
            s.color_adjustments.warmth = AppSettings::default().color_adjustments.warmth
        }
    ),

    // ── Terminal ─────────────────────────────────────────────────────────────
    SettingDescriptor {
        id: "font_family",
        label: "Font family",
        description: "Choose from installed monospace, 50+ coding & Nerd Fonts, or any macOS font.",
        keywords: "font family typeface typography mono geist jetbrains menlo fira cascadia iosevka nerd dropdown",
        category: SettingsCategory::Terminal,
        is_modified: |s, d| !s.font_family.trim().eq_ignore_ascii_case(d.font_family.trim()),
        render_row: |shell, s, d, tokens, cx| {
            crate::settings::terminal::render_font_family_picker(
                shell,
                s,
                d,
                tokens,
                "search-font",
                cx,
            )
        },
    },
    slider_desc!(
        "font_size",
        "Font size",
        "Terminal glyph size in points.",
        "font size typography text scale terminal",
        SettingsCategory::Terminal,
        font_size,
        |s: &AppSettings| s.font_size,
        format_px,
        |s: &mut AppSettings| s.font_size = AppSettings::default().font_size
    ),
    slider_desc!(
        "line_height_multiplier",
        "Line height",
        "Vertical spacing multiplier between terminal rows.",
        "line height spacing leading typography rows",
        SettingsCategory::Terminal,
        line_height,
        |s: &AppSettings| s.line_height_multiplier,
        |v| format!("{v:.2}×"),
        |s: &mut AppSettings| {
            s.line_height_multiplier = AppSettings::default().line_height_multiplier
        }
    ),
    bool_desc!(
        "font_ligatures",
        "Programming ligatures",
        "Enable contextual operator ligatures when supported by the terminal font.",
        "font ligatures arrows operators typography fira jetbrains",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.font_ligatures,
        |s: &mut AppSettings, v| s.font_ligatures = v
    ),
    bool_desc!(
        "bold_is_bright",
        "Bold is bright",
        "Promote ANSI standard colors 0–7 to bright variants when bold.",
        "bold bright ansi colors typography terminal",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.bold_is_bright,
        |s: &mut AppSettings, v| s.bold_is_bright = v
    ),
    seg_desc!(
        "cursor_shape",
        "Cursor shape",
        "Default terminal cursor style when not overridden by the shell.",
        "cursor shape block soft beam underline bar caret",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.cursor_shape,
        |s: &mut AppSettings, v| s.cursor_shape = v,
        [
            ("Block", CursorStyleSetting::Block),
            ("Soft", CursorStyleSetting::SoftBlock),
            ("Beam", CursorStyleSetting::Beam),
            ("Underline", CursorStyleSetting::Underline),
        ]
    ),
    bool_desc!(
        "cursor_blink",
        "Blink cursor",
        "Animate the terminal cursor with a gentle blink cycle.",
        "cursor blink caret flash pulse animate",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.cursor_blink,
        |s: &mut AppSettings, v| s.cursor_blink = v
    ),
    bool_desc!(
        "cursor_smooth_blink",
        "Smooth fade blink",
        "Fade cursor opacity smoothly instead of hard on/off stepping.",
        "cursor smooth fade blink animate pulse",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.cursor_smooth_blink,
        |s: &mut AppSettings, v| s.cursor_smooth_blink = v
    ),
    bool_desc!(
        "cursor_glide",
        "Cursor glide",
        "Smoothly animate cursor travel between cells while typing and navigating.",
        "cursor glide motion smooth slide animate trail",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.cursor_glide,
        |s: &mut AppSettings, v| s.cursor_glide = v
    ),
    bool_desc!(
        "cursor_programs_lock",
        "Lock cursor shape",
        "Prevent shells and TUI apps from overriding cursor shape via DECSCUSR.",
        "cursor lock shape decscusr vim tui override",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.cursor_programs_lock,
        |s: &mut AppSettings, v| s.cursor_programs_lock = v
    ),
    seg_desc!(
        "pointer_shape",
        "Mouse pointer",
        "Cursor icon displayed while hovering over terminal grids.",
        "mouse pointer cursor ibeam arrow shape hover",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.pointer_shape,
        |s: &mut AppSettings, v| s.pointer_shape = v,
        [
            ("I-Beam", PointerShape::IBeam),
            ("Arrow", PointerShape::Arrow),
        ]
    ),
    bool_desc!(
        "option_as_meta",
        "Option as Alt / Meta",
        "Send Escape-prefixed Meta chords when pressing macOS Option.",
        "option alt meta keyboard input macos escape",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.option_as_meta,
        |s: &mut AppSettings, v| s.option_as_meta = v
    ),
    bool_desc!(
        "copy_on_select",
        "Copy on select",
        "Automatically copy highlighted terminal text to the clipboard.",
        "copy select clipboard mouse selection yank",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.copy_on_select,
        |s: &mut AppSettings, v| s.copy_on_select = v
    ),
    bool_desc!(
        "trim_trailing_whitespace",
        "Trim trailing spaces",
        "Strip trailing spaces at line ends when copying terminal selections.",
        "trim trailing spaces whitespace copy clipboard",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.trim_trailing_whitespace,
        |s: &mut AppSettings, v| s.trim_trailing_whitespace = v
    ),
    input_desc!(
        "semantic_escape_chars",
        "Word boundary characters",
        "Characters that delimit double-click word selection and links.",
        "semantic escape word selection delimiters double click links",
        SettingsCategory::Terminal,
        semantic_chars_input,
        |s, d| s.semantic_escape_chars != d.semantic_escape_chars,
        |s: &mut AppSettings| {
            s.semantic_escape_chars = AppSettings::default().semantic_escape_chars
        }
    ),
    bool_desc!(
        "confirm_multiline_paste",
        "Confirm multiline paste",
        "Guard against accidental command execution when pasting multiple lines.",
        "confirm multiline paste guard safety clipboard",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.confirm_multiline_paste,
        |s: &mut AppSettings, v| s.confirm_multiline_paste = v
    ),
    bool_desc!(
        "scroll_to_bottom_on_input",
        "Scroll to bottom on input",
        "Jump back to the live prompt automatically whenever you type.",
        "scroll bottom input typing follow terminal",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.scroll_to_bottom_on_input,
        |s: &mut AppSettings, v| s.scroll_to_bottom_on_input = v
    ),
    slider_desc!(
        "scroll_speed_percent",
        "Scroll speed",
        "Wheel and trackpad scroll velocity multiplier inside terminal panes.",
        "scroll speed wheel trackpad multiplier velocity",
        SettingsCategory::Terminal,
        scroll_speed,
        |s: &AppSettings| s.scroll_speed_percent as f32,
        |v| format!("{}%", v.round() as i32),
        |s: &mut AppSettings| {
            s.scroll_speed_percent = AppSettings::default().scroll_speed_percent
        }
    ),
    seg_desc!(
        "scrollbar_visibility",
        "Scrollbar visibility",
        "Control when terminal scrollbars appear along the pane edge.",
        "scrollbar visibility auto always never hide",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.scrollbar_visibility,
        |s: &mut AppSettings, v| s.scrollbar_visibility = v,
        [
            ("Auto", ScrollbarVisibility::Automatic),
            ("Always", ScrollbarVisibility::Always),
            ("Never", ScrollbarVisibility::Never),
        ]
    ),
    SettingDescriptor {
        id: "scrollback_lines",
        label: "Scrollback lines",
        description: "Maximum lines retained in terminal scrollback history.",
        keywords: "scrollback history buffer lines memory",
        category: SettingsCategory::Terminal,
        is_modified: |s, d| s.scrollback_lines != d.scrollback_lines,
        render_row: render_scrollback_row,
    },
    input_desc!(
        "default_shell",
        "Default shell",
        "Override login shell binary (leave empty to use $SHELL / /bin/zsh).",
        "default shell zsh bash fish binary path login",
        SettingsCategory::Terminal,
        default_shell_input,
        |s, d| opt_str_normalized(&s.default_shell) != opt_str_normalized(&d.default_shell),
        |s: &mut AppSettings| s.default_shell = AppSettings::default().default_shell
    ),
    input_desc!(
        "startup_directory",
        "Startup directory",
        "Initial working directory for new tabs (empty inherits current folder).",
        "startup directory cwd folder path home projects",
        SettingsCategory::Terminal,
        startup_dir_input,
        |s, d| s.startup_directory.trim() != d.startup_directory.trim(),
        |s: &mut AppSettings| s.startup_directory = AppSettings::default().startup_directory
    ),
    seg_desc!(
        "bell_behavior",
        "Bell behavior",
        "How terminal BEL alerts surface when triggered by a shell or CLI.",
        "bell alert flash badge silent ring visual",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.bell_behavior,
        |s: &mut AppSettings, v| s.bell_behavior = v,
        [
            ("Flash", BellBehavior::VisualFlash),
            ("Badge", BellBehavior::BadgeOnly),
            ("Silent", BellBehavior::Silent),
        ]
    ),
    seg_desc!(
        "close_on_exit",
        "Close on exit",
        "Whether a pane closes automatically after its shell process exits.",
        "close exit lifecycle shell process keep open clean",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.close_on_exit,
        |s: &mut AppSettings, v| s.close_on_exit = v,
        [
            ("Keep", CloseOnExit::KeepOpen),
            ("Clean", CloseOnExit::CloseIfClean),
            ("Always", CloseOnExit::AlwaysClose),
        ]
    ),
    bool_desc!(
        "confirm_close_running",
        "Confirm closing running pane",
        "Ask for confirmation before closing a pane with an active foreground job.",
        "confirm close running job process lifecycle safety",
        SettingsCategory::Terminal,
        |s: &AppSettings| s.confirm_close_running,
        |s: &mut AppSettings, v| s.confirm_close_running = v
    ),

    // ── Prompt Studio ────────────────────────────────────────────────────────
    bool_desc!(
        "prompt_enabled",
        "Native prompt enabled",
        "Enable TermEmu's zero-fork pure-zsh native prompt engine.",
        "native prompt zsh studio enabled p10k starship",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.enabled,
        |s: &mut AppSettings, v| s.prompt.enabled = v
    ),
    bool_desc!(
        "prompt_blank_line",
        "Blank line before prompt",
        "Insert a subtle breathing line above each shell command prompt.",
        "prompt blank line spacing newline breathing",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.blank_line,
        |s: &mut AppSettings, v| s.prompt.blank_line = v
    ),
    SettingDescriptor {
        id: "prompt_preset",
        label: "Prompt preset",
        description: "Apply one of 14 curated zero-fork pure-zsh prompt styles.",
        keywords: "prompt preset theme p10k tern lean classic rainbow pure starship spaceship agnoster catppuccin gruvbox tokyo",
        category: SettingsCategory::Prompt,
        is_modified: |s, d| s.prompt.preset != d.prompt.preset,
        render_row: render_prompt_preset_row,
    },
    chips_desc!(
        "prompt_colors",
        "Prompt color scheme",
        "Palette applied to native prompt segments and glyphs.",
        "prompt color scheme palette rainbow catppuccin gruvbox nord dracula tokyo",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.colors,
        |s: &mut AppSettings, v| s.prompt.colors = v,
        PromptColorScheme::ALL,
        PromptColorScheme::label,
        380.0
    ),
    seg_desc!(
        "prompt_fill",
        "Prompt fill style",
        "Render prompt segments as filled powerline blocks or clean colored text.",
        "prompt fill blocks text powerline style",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.fill,
        |s: &mut AppSettings, v| s.prompt.fill = v,
        [("Blocks", PromptFill::Blocks), ("Text", PromptFill::Text)]
    ),
    chips_desc!(
        "prompt_shape",
        "Prompt segment shape",
        "End-cap geometry for powerline prompt blocks.",
        "prompt shape pill arrow slanted rounded square chips fade",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.shape,
        |s: &mut AppSettings, v| s.prompt.shape = v,
        PromptShape::ALL,
        PromptShape::label,
        360.0
    ),
    seg_desc!(
        "prompt_frame",
        "Prompt frame",
        "Optional multiline box-drawing connector framing left and right rails.",
        "prompt frame connector multiline rounded square",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.frame,
        |s: &mut AppSettings, v| s.prompt.frame = v,
        [
            ("None", PromptFrame::None),
            ("Rounded", PromptFrame::Rounded),
            ("Square", PromptFrame::Square),
        ]
    ),
    seg_desc!(
        "prompt_separators",
        "Prompt separators",
        "Divider glyph drawn between adjacent text prompt segments.",
        "prompt separator divider dot bar space words",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.separators,
        |s: &mut AppSettings, v| s.prompt.separators = v,
        [
            ("Space", PromptSeparator::Space),
            ("Words", PromptSeparator::Words),
            ("Dot", PromptSeparator::Dot),
            ("Bar", PromptSeparator::Bar),
        ]
    ),
    chips_desc!(
        "prompt_directory_style",
        "Prompt directory style",
        "How working directory paths truncate inside the prompt.",
        "prompt directory path repo folder cwd truncation",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.directory_style,
        |s: &mut AppSettings, v| s.prompt.directory_style = v,
        PromptDirectoryStyle::ALL,
        PromptDirectoryStyle::label,
        340.0
    ),
    chips_desc!(
        "prompt_git_style",
        "Prompt git style",
        "Branch and dirty-state formatting for Git repositories.",
        "prompt git branch status counts symbols dirty",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.git_style,
        |s: &mut AppSettings, v| s.prompt.git_style = v,
        PromptGitStyle::ALL,
        PromptGitStyle::label,
        360.0
    ),
    seg_desc!(
        "prompt_clock_style",
        "Prompt clock style",
        "Timestamp format displayed in the right prompt rail.",
        "prompt clock time 24h 12h seconds timestamp",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.clock_style,
        |s: &mut AppSettings, v| s.prompt.clock_style = v,
        [
            ("24h", PromptClockStyle::Hour24),
            ("24h:ss", PromptClockStyle::Hour24WithSeconds),
            ("12h", PromptClockStyle::Hour12),
        ]
    ),
    bool_desc!(
        "prompt_icons",
        "Prompt Nerd Font icons",
        "Display OS, Git, and runtime icons alongside prompt segments.",
        "prompt icons nerd font glyphs symbols",
        SettingsCategory::Prompt,
        |s: &AppSettings| s.prompt.icons,
        |s: &mut AppSettings, v| s.prompt.icons = v
    ),
    input_desc!(
        "prompt_custom_glyph",
        "Custom prompt glyph",
        "Override the prompt character (leave empty for default ❯).",
        "prompt glyph character symbol chevron arrow custom",
        SettingsCategory::Prompt,
        prompt_glyph_input,
        |s, d| s.prompt.custom_prompt_glyph.trim() != d.prompt.custom_prompt_glyph.trim(),
        |s: &mut AppSettings| {
            s.prompt.custom_prompt_glyph = AppSettings::default().prompt.custom_prompt_glyph
        }
    ),
    SettingDescriptor {
        id: "prompt_segments",
        label: "Prompt segments",
        description: "Configure which segments render on the left and right prompt rails.",
        keywords: "prompt segments left right node rust python git clock duration context",
        category: SettingsCategory::Prompt,
        is_modified: |s, d| {
            s.prompt.left_segments != d.prompt.left_segments
                || s.prompt.right_segments != d.prompt.right_segments
        },
        render_row: render_prompt_segments_row,
    },

    // ── Files & Editor ───────────────────────────────────────────────────────
    SettingDescriptor {
        id: "show_hidden_files",
        label: "Show hidden files",
        description: "Display dotfiles and hidden directories in the Files explorer.",
        keywords: "hidden files dotfiles explorer sidebar tree",
        category: SettingsCategory::FilesAndEditor,
        is_modified: |s, d| s.show_hidden_files != d.show_hidden_files,
        render_row: render_show_hidden_files_row,
    },
    bool_desc!(
        "files_auto_hide_on_open",
        "Auto-hide Files on open",
        "Collapse the Files sidebar automatically after opening a file.",
        "files sidebar auto hide collapse explorer",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.files_auto_hide_on_open,
        |s: &mut AppSettings, v| s.files_auto_hide_on_open = v
    ),
    chips_desc!(
        "editor_keymap",
        "Editor keymap",
        "Editing keybinding personality for built-in code editor panes.",
        "editor keymap vim emacs helix nano direct modal bindings",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_keymap,
        |s: &mut AppSettings, v| s.editor_keymap = v,
        EditorKeymap::ALL,
        EditorKeymap::label,
        360.0
    ),
    slider_desc!(
        "viewer_font_size",
        "Editor font size",
        "Monospace font size inside the built-in file viewer and code editor.",
        "editor viewer font size code typography text",
        SettingsCategory::FilesAndEditor,
        viewer_font_size,
        |s: &AppSettings| s.viewer_font_size,
        format_px,
        |s: &mut AppSettings| s.viewer_font_size = AppSettings::default().viewer_font_size
    ),
    bool_desc!(
        "viewer_line_numbers",
        "Line numbers",
        "Show gutter line numbers in the built-in code editor and previewer.",
        "line numbers gutter editor viewer code",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.viewer_line_numbers,
        |s: &mut AppSettings, v| s.viewer_line_numbers = v
    ),
    bool_desc!(
        "editor_word_wrap",
        "Word wrap",
        "Wrap long source lines instead of scrolling horizontally.",
        "word wrap soft wrap lines editor code",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_word_wrap,
        |s: &mut AppSettings, v| s.editor_word_wrap = v
    ),
    seg_desc!(
        "editor_tab_size",
        "Tab size",
        "Number of spaces per indentation stop in the code editor.",
        "tab size indent width spaces editor",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_tab_size,
        |s: &mut AppSettings, v| s.editor_tab_size = v,
        [("2", 2u8), ("4", 4u8), ("8", 8u8)]
    ),
    bool_desc!(
        "editor_insert_spaces",
        "Insert spaces",
        "Insert spaces rather than literal tab characters when pressing Tab.",
        "insert spaces tabs indentation editor",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_insert_spaces,
        |s: &mut AppSettings, v| s.editor_insert_spaces = v
    ),
    bool_desc!(
        "editor_trim_trailing_whitespace",
        "Trim trailing whitespace on save",
        "Remove trailing whitespace at line ends when saving files in the editor.",
        "trim trailing whitespace save format editor",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_trim_trailing_whitespace,
        |s: &mut AppSettings, v| s.editor_trim_trailing_whitespace = v
    ),
    bool_desc!(
        "editor_insert_final_newline",
        "Insert final newline",
        "Ensure saved files end with a single trailing newline.",
        "final newline eof save format editor",
        SettingsCategory::FilesAndEditor,
        |s: &AppSettings| s.editor_insert_final_newline,
        |s: &mut AppSettings, v| s.editor_insert_final_newline = v
    ),

    // ── Agents & Chat ────────────────────────────────────────────────────────
    chips_desc!(
        "agent_default_kind",
        "Default coding agent",
        "Preferred coding agent launched by ⇧⌘A and workspace actions.",
        "default coding agent omp claude code antigravity codex pi backend",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_default_kind,
        |s: &mut AppSettings, v| s.agent_default_kind = v,
        AgentKind::ALL,
        AgentKind::display_name,
        380.0
    ),
    seg_desc!(
        "agent_interface_mode",
        "Agent interface mode",
        "Open agents in TermEmu's native Visual ACP frontend or interactive CLI terminal.",
        "interface mode acp frontend visual cli terminal agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_interface_mode,
        |s: &mut AppSettings, v| s.agent_interface_mode = v,
        [
            ("Visual (ACP)", AgentInterfaceMode::AcpFrontend),
            ("CLI Terminal", AgentInterfaceMode::CliTerminal),
        ]
    ),
    seg_desc!(
        "agent_open_placement",
        "Agent open placement",
        "Where a new Agent pane opens when triggered from a terminal.",
        "agent open placement split replace new tab pane",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_open_placement,
        |s: &mut AppSettings, v| s.agent_open_placement = v,
        [
            ("Split", AgentOpenPlacement::Split),
            ("Replace", AgentOpenPlacement::Replace),
            ("New tab", AgentOpenPlacement::NewTab),
        ]
    ),
    SettingDescriptor {
        id: "agent_chat_style",
        label: "Chat style preset",
        description: "Switch Agent transcript aesthetics (Reader, Console, Timeline, Whisper, and more).",
        keywords: "chat style preset reader console spine timeline messenger dialogue studio cards ledger notebook cells zen whisper",
        category: SettingsCategory::AgentsAndChat,
        is_modified: |s, d| s.agent_chat_style != d.agent_chat_style,
        render_row: render_agent_chat_style_row,
    },
    bool_desc!(
        "agent_fold_work",
        "Fold work",
        "Show tool calls briefly while running, then fold intermediate work cleanly (⇧⌘F).",
        "fold work collapse tools quiet transcript agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_fold_work,
        |s: &mut AppSettings, v| s.agent_fold_work = v
    ),
    bool_desc!(
        "agent_keep_composer_open",
        "Keep composer open",
        "Keep composer expanded when focus moves to another pane.",
        "composer open input focus expanded pane agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_keep_composer_open,
        |s: &mut AppSettings, v| s.agent_keep_composer_open = v
    ),
    slider_desc!(
        "agent_font_size",
        "Agent font size",
        "Typography size for Agent transcript prose and markdown.",
        "agent font size chat typography text scale",
        SettingsCategory::AgentsAndChat,
        agent_font_size,
        |s: &AppSettings| s.agent_font_size,
        format_px,
        |s: &mut AppSettings| s.agent_font_size = AppSettings::default().agent_font_size
    ),
    seg_desc!(
        "agent_font_style",
        "Agent font style",
        "Choose proportional sans-serif or monospace transcript prose.",
        "agent font style sans mono auto typography",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_font_style,
        |s: &mut AppSettings, v| s.agent_font_style = v,
        [
            ("Auto", AgentFontStyle::Auto),
            ("Sans", AgentFontStyle::Sans),
            ("Mono", AgentFontStyle::Mono),
        ]
    ),
    seg_desc!(
        "agent_density",
        "Agent density",
        "Vertical rhythm and line height inside the Agent transcript.",
        "agent density compact comfortable spacious spacing rhythm",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_density,
        |s: &mut AppSettings, v| s.agent_density = v,
        [
            ("Compact", AgentDensity::Compact),
            ("Comfortable", AgentDensity::Comfortable),
            ("Spacious", AgentDensity::Spacious),
        ]
    ),
    seg_desc!(
        "agent_transcript_width",
        "Transcript width",
        "Maximum readable column measure for Agent prose and composer.",
        "transcript width measure column focused balanced wide full",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_transcript_width,
        |s: &mut AppSettings, v| s.agent_transcript_width = v,
        [
            ("Focused", AgentTranscriptWidth::Focused),
            ("Balanced", AgentTranscriptWidth::Balanced),
            ("Wide", AgentTranscriptWidth::Wide),
            ("Full", AgentTranscriptWidth::Full),
        ]
    ),
    chips_desc!(
        "agent_backdrop_style",
        "Agent backdrop style",
        "Atmospheric canvas surface behind the native Agent transcript.",
        "agent backdrop gradient mesh riot under glow minimal glass theme",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_backdrop_style,
        |s: &mut AppSettings, v| s.agent_backdrop_style = v,
        AgentBackdropStyle::ALL,
        AgentBackdropStyle::label,
        360.0
    ),
    chips_desc!(
        "agent_hero_style",
        "Welcome hero style",
        "Empty-state header shown before the first message in an Agent pane.",
        "hero welcome empty state wordmark editorial blank agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_hero_style,
        |s: &mut AppSettings, v| s.agent_hero_style = v,
        AgentHeroStyle::ALL,
        AgentHeroStyle::label,
        360.0
    ),
    chips_desc!(
        "agent_user_bubble_style",
        "User prompt style",
        "Visual framing of your prompt turns in the Agent transcript.",
        "user bubble prompt pill editorial minimal console rule agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_user_bubble_style,
        |s: &mut AppSettings, v| s.agent_user_bubble_style = v,
        AgentUserBubbleStyle::ALL,
        AgentUserBubbleStyle::label,
        360.0
    ),
    chips_desc!(
        "agent_composer_shape",
        "Composer shape",
        "Container silhouette for the Agent input composer.",
        "composer shape floating card full extended chat bubble docked bar",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_composer_shape,
        |s: &mut AppSettings, v| s.agent_composer_shape = v,
        AgentComposerShape::ALL,
        AgentComposerShape::label,
        360.0
    ),
    seg_desc!(
        "agent_composer_layout",
        "Composer layout",
        "Arrange input textarea and action toolbar inside the composer.",
        "composer layout standard bubble inline top bar toolbar",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_composer_layout,
        |s: &mut AppSettings, v| s.agent_composer_layout = v,
        [
            ("Standard", AgentComposerLayout::Standard),
            ("Chat Bubble", AgentComposerLayout::BubbleInline),
            ("Top Bar", AgentComposerLayout::TopToolbar),
        ]
    ),
    seg_desc!(
        "agent_status_bar_style",
        "Status bar style",
        "How model, tokens, branch, and cost telemetry dock around the composer.",
        "status bar footer inline composer docked minimal telemetry",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_status_bar_style,
        |s: &mut AppSettings, v| s.agent_status_bar_style = v,
        [
            ("Inline", AgentStatusBarStyle::InlineComposer),
            ("Docked Bar", AgentStatusBarStyle::DockedFooter),
            ("Minimal", AgentStatusBarStyle::Minimal),
        ]
    ),
    seg_desc!(
        "agent_context_bar_style",
        "Context meter style",
        "Display context window usage as a compact mini gauge in the status row, circular ring chip, or hidden.",
        "context bar meter gauge progress ring usage tokens window agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_context_bar_style,
        |s: &mut AppSettings, v| s.agent_context_bar_style = v,
        [
            ("Mini Gauge", AgentContextBarStyle::ProgressBar),
            ("Ring", AgentContextBarStyle::RingChip),
            ("Hidden", AgentContextBarStyle::Hidden),
        ]
    ),
    seg_desc!(
        "agent_subagent_dock_style",
        "Subagent dock style",
        "How live subagents and background workers dock above the composer.",
        "subagent dock tape strip pills workers background agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_subagent_dock_style,
        |s: &mut AppSettings, v| s.agent_subagent_dock_style = v,
        [
            ("Tape Strip", AgentSubagentDockStyle::TapeStrip),
            ("Pills", AgentSubagentDockStyle::CompactPills),
            ("Hidden", AgentSubagentDockStyle::Hidden),
        ]
    ),
    chips_desc!(
        "agent_thinking_style",
        "Thinking style",
        "Visual presentation for Agent reasoning and thought blocks.",
        "thinking reasoning timeline compact narrative hidden thoughts",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_thinking_style,
        |s: &mut AppSettings, v| s.agent_thinking_style = v,
        AgentThinkingStyle::ALL,
        AgentThinkingStyle::label,
        340.0
    ),
    chips_desc!(
        "agent_tool_visual_style",
        "Tool style",
        "Visual layout for Grep, Read, Bash, and MCP tool calls in chat.",
        "tool style rich inline compact framed cards minimal blocks",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_tool_visual_style,
        |s: &mut AppSettings, v| s.agent_tool_visual_style = v,
        AgentToolVisualStyle::ALL,
        AgentToolVisualStyle::label,
        340.0
    ),
    seg_desc!(
        "agent_diff_style",
        "Diff style",
        "Layout of code diffs inside Agent edit and write tool blocks.",
        "diff style unified split compact patch code review",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_diff_style,
        |s: &mut AppSettings, v| s.agent_diff_style = v,
        [
            ("Unified", AgentDiffViewStyle::Unified),
            ("Split", AgentDiffViewStyle::Split),
            ("Compact", AgentDiffViewStyle::Compact),
        ]
    ),
    bool_desc!(
        "agent_show_prompt_rail",
        "Show prompt rail",
        "Display quick jump markers for previous prompts along the transcript edge.",
        "prompt rail minimap jump markers transcript agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_prompt_rail,
        |s: &mut AppSettings, v| s.agent_show_prompt_rail = v
    ),
    bool_desc!(
        "agent_show_token_counts",
        "Show token counts",
        "Display input and output token telemetry on Agent turns.",
        "token counts usage telemetry metrics agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_token_counts,
        |s: &mut AppSettings, v| s.agent_show_token_counts = v
    ),
    bool_desc!(
        "agent_show_session_cost",
        "Show session cost",
        "Display estimated USD spend for the active Agent session.",
        "session cost usd spend billing telemetry agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_session_cost,
        |s: &mut AppSettings, v| s.agent_show_session_cost = v
    ),
    bool_desc!(
        "agent_show_activity_ticker",
        "Show activity ticker",
        "Show a quiet live activity status line while the agent is streaming.",
        "activity ticker status streaming progress agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_activity_ticker,
        |s: &mut AppSettings, v| s.agent_show_activity_ticker = v
    ),
    bool_desc!(
        "agent_show_tool_timings",
        "Show tool timings",
        "Display execution durations next to completed tool calls.",
        "tool timings duration latency ms metrics agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_tool_timings,
        |s: &mut AppSettings, v| s.agent_show_tool_timings = v
    ),
    bool_desc!(
        "agent_show_heading_hashes",
        "Show markdown heading hashes",
        "Prefix rendered markdown headings with literal # markers (Console style).",
        "heading hashes markdown console prefix agent",
        SettingsCategory::AgentsAndChat,
        |s: &AppSettings| s.agent_show_heading_hashes,
        |s: &mut AppSettings, v| s.agent_show_heading_hashes = v
    ),
    input_desc!(
        "agent_emu_binary",
        "Emu binary path",
        "Custom path to the first-party `emu` CLI binary (empty auto-detects bundled binary or PATH).",
        "emu binary executable path cli override agent first-party",
        SettingsCategory::AgentsAndChat,
        agent_emu_binary_input,
        |s, d| s.agent_binary_override(AgentKind::Emu) != d.agent_binary_override(AgentKind::Emu),
        |s: &mut AppSettings| s.agent_emu_binary = None
    ),
    input_desc!(
        "agent_omp_binary",
        "OMP binary path",
        "Custom path to the `omp` CLI binary (empty auto-detects on PATH).",
        "omp binary executable path cli override agent",
        SettingsCategory::AgentsAndChat,
        agent_omp_binary_input,
        |s, d| s.agent_binary_override(AgentKind::Omp) != d.agent_binary_override(AgentKind::Omp),
        |s: &mut AppSettings| s.agent_omp_binary = None
    ),
    input_desc!(
        "agent_claude_binary",
        "Claude Code binary path",
        "Custom path to the `claude` CLI binary (empty auto-detects on PATH).",
        "claude code binary executable path cli override agent",
        SettingsCategory::AgentsAndChat,
        agent_claude_binary_input,
        |s, d| {
            s.agent_binary_override(AgentKind::ClaudeCode)
                != d.agent_binary_override(AgentKind::ClaudeCode)
        },
        |s: &mut AppSettings| s.agent_claude_binary = None
    ),
    input_desc!(
        "agent_antigravity_binary",
        "Antigravity binary path",
        "Custom path to the `agy` CLI binary (empty auto-detects on PATH).",
        "antigravity agy binary executable path cli override agent",
        SettingsCategory::AgentsAndChat,
        agent_antigravity_binary_input,
        |s, d| {
            s.agent_binary_override(AgentKind::Antigravity)
                != d.agent_binary_override(AgentKind::Antigravity)
        },
        |s: &mut AppSettings| s.agent_antigravity_binary = None
    ),
    input_desc!(
        "agent_codex_binary",
        "Codex binary path",
        "Custom path to the `codex` CLI binary (empty auto-detects on PATH).",
        "codex openai binary executable path cli override agent",
        SettingsCategory::AgentsAndChat,
        agent_codex_binary_input,
        |s, d| {
            s.agent_binary_override(AgentKind::Codex) != d.agent_binary_override(AgentKind::Codex)
        },
        |s: &mut AppSettings| s.agent_codex_binary = None
    ),
    input_desc!(
        "agent_pi_binary",
        "Pi binary path",
        "Custom path to the `pi` CLI binary (empty auto-detects on PATH).",
        "pi binary executable path cli override agent",
        SettingsCategory::AgentsAndChat,
        agent_pi_binary_input,
        |s, d| s.agent_binary_override(AgentKind::Pi) != d.agent_binary_override(AgentKind::Pi),
        |s: &mut AppSettings| s.agent_pi_binary = None
    ),

    // ── Isolation & Tools ────────────────────────────────────────────────────
    SettingDescriptor {
        id: "agent_permission_mode",
        label: "Permission mode",
        description: "Tool approval policy for commands and file edits during Agent runs.",
        keywords: "permission approval supervised auto accept edits full access yolo safety",
        category: SettingsCategory::IsolationAndTools,
        is_modified: |s, d| s.agent_permission_mode != d.agent_permission_mode,
        render_row: render_agent_permission_mode_row,
    },
    SettingDescriptor {
        id: "agent_sandbox_mode",
        label: "Sandbox mode",
        description: "OS filesystem sandboxing enforced around spawned Agent sessions.",
        keywords: "sandbox seatbelt filesystem security write read only off isolation",
        category: SettingsCategory::IsolationAndTools,
        is_modified: |s, d| s.agent_sandbox_mode != d.agent_sandbox_mode,
        render_row: render_agent_sandbox_mode_row,
    },
    SettingDescriptor {
        id: "agent_sandbox_network_access",
        label: "Sandbox network access",
        description: "Allow outbound network connections when OS sandboxing is active.",
        keywords: "sandbox network outbound internet access isolation security",
        category: SettingsCategory::IsolationAndTools,
        is_modified: |s, d| s.agent_sandbox_network_access != d.agent_sandbox_network_access,
        render_row: render_agent_sandbox_network_row,
    },
    chips_desc!(
        "agent_isolation_mode",
        "Isolation mode",
        "Workspace isolation backend (Direct checkout, LayerFS, or Ephemeral Sandbox).",
        "isolation layerfs ephemeral sandbox workspace fork mount checkout auto",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_isolation_mode,
        |s: &mut AppSettings, v| s.agent_isolation_mode = v,
        AgentIsolationMode::ALL,
        AgentIsolationMode::label,
        340.0
    ),
    input_desc!(
        "agent_layerfs_store",
        "LayerFS store name",
        "Named LayerFS backing store used for isolated zero-copy workspaces.",
        "layerfs store isolation workspace name mount",
        SettingsCategory::IsolationAndTools,
        agent_layerfs_store_input,
        |s, d| s.agent_layerfs_store.trim() != d.agent_layerfs_store.trim(),
        |s: &mut AppSettings| s.agent_layerfs_store = AppSettings::default().agent_layerfs_store
    ),
    mcp_bool_desc!(
        "agent_attach_layerfs_mcp",
        "Attach LayerFS MCP",
        "Expose LayerFS workspace snapshot and branch tools to Agent sessions.",
        "layerfs mcp server attach tools isolation",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_attach_layerfs_mcp,
        |s: &mut AppSettings, v| s.agent_attach_layerfs_mcp = v
    ),
    mcp_bool_desc!(
        "agent_layerfs_mcp_admin",
        "LayerFS MCP admin tools",
        "Enable privileged LayerFS store administration tools over MCP.",
        "layerfs mcp admin tools isolation",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_layerfs_mcp_admin,
        |s: &mut AppSettings, v| s.agent_layerfs_mcp_admin = v
    ),
    mcp_bool_desc!(
        "agent_attach_sandbox_mgmt_mcp",
        "Sandbox management MCP",
        "Attach Ephemeral Sandbox lifecycle management tools over MCP.",
        "sandbox management mcp server attach isolation",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_attach_sandbox_mgmt_mcp,
        |s: &mut AppSettings, v| s.agent_attach_sandbox_mgmt_mcp = v
    ),
    mcp_bool_desc!(
        "agent_attach_sandbox_runtime_mcp",
        "Sandbox runtime MCP",
        "Attach Ephemeral Sandbox command execution runtime tools over MCP.",
        "sandbox runtime mcp server attach isolation",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_attach_sandbox_runtime_mcp,
        |s: &mut AppSettings, v| s.agent_attach_sandbox_runtime_mcp = v
    ),
    mcp_bool_desc!(
        "agent_attach_sandbox_obs_mcp",
        "Sandbox observability MCP",
        "Attach Ephemeral Sandbox logs and telemetry inspection tools over MCP.",
        "sandbox observability logs mcp server attach isolation",
        SettingsCategory::IsolationAndTools,
        |s: &AppSettings| s.agent_attach_sandbox_obs_mcp,
        |s: &mut AppSettings, v| s.agent_attach_sandbox_obs_mcp = v
    ),

    // ── Notifications ────────────────────────────────────────────────────────
    bool_desc!(
        "notifications_enabled",
        "Notifications enabled",
        "Master switch for TermEmu agent and terminal notifications.",
        "notifications enabled alerts master toggle",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.enabled,
        |s: &mut AppSettings, v| s.notifications.enabled = v
    ),
    bool_desc!(
        "notifications_dnd",
        "Do Not Disturb",
        "Silence popups, banners, and sounds while still recording inbox alerts.",
        "do not disturb dnd mute quiet silence notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.do_not_disturb,
        |s: &mut AppSettings, v| s.notifications.do_not_disturb = v
    ),
    bool_desc!(
        "notifications_toasts",
        "Floating toasts",
        "Show in-app floating notification toasts when agents complete or need input.",
        "floating toasts popups in-app notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.in_app_toasts,
        |s: &mut AppSettings, v| s.notifications.in_app_toasts = v
    ),
    bool_desc!(
        "notifications_sticky",
        "Sticky alerts",
        "Keep 'Needs input' and approval toasts pinned until dismissed.",
        "sticky alerts pin needs input approval notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.sticky_needs_input,
        |s: &mut AppSettings, v| s.notifications.sticky_needs_input = v
    ),
    bool_desc!(
        "notifications_desktop",
        "macOS banners",
        "Deliver native macOS Notification Center desktop banners.",
        "macos desktop banners system notifications os",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.desktop_notifications,
        |s: &mut AppSettings, v| s.notifications.desktop_notifications = v
    ),
    bool_desc!(
        "notifications_desktop_focused",
        "Desktop banners while focused",
        "Still post macOS system banners even when TermEmu is the active app.",
        "desktop banners focused active macos notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.desktop_when_focused,
        |s: &mut AppSettings, v| s.notifications.desktop_when_focused = v
    ),
    bool_desc!(
        "notifications_suppress_focused",
        "Suppress focused pane alerts",
        "Avoid alerting for events occurring in the pane you are already viewing.",
        "suppress focused pane quiet alerts notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.suppress_focused_pane,
        |s: &mut AppSettings, v| s.notifications.suppress_focused_pane = v
    ),
    SettingDescriptor {
        id: "notifications_sound",
        label: "Notification sound",
        description: "macOS alert chime played for incoming notifications (select Off to mute).",
        keywords: "sound enabled audio chime mute off glass ping pop alert notifications",
        category: SettingsCategory::Notifications,
        is_modified: |s, d| !s.notifications.sound.eq_ignore_ascii_case(&d.notifications.sound),
        render_row: render_notification_sound_row,
    },
    bool_desc!(
        "notifications_promote_bell",
        "BEL promotion",
        "Promote terminal BEL signals from coding agents into full notifications.",
        "bel bell promotion agent alert terminal notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.promote_agent_bell,
        |s: &mut AppSettings, v| s.notifications.promote_agent_bell = v
    ),
    bool_desc!(
        "notifications_bg_exit",
        "Notify on background exit",
        "Alert when a command or process finishes in a background tab or pane.",
        "background exit process finished command alert notifications",
        SettingsCategory::Notifications,
        |s: &AppSettings| s.notifications.notify_on_background_exit,
        |s: &mut AppSettings, v| s.notifications.notify_on_background_exit = v
    ),

    // ── Sessions & Perf ──────────────────────────────────────────────────────
    SettingDescriptor {
        id: "restore_session_on_launch",
        label: "Restore session on launch",
        description: "Reopen previous tabs, split trees, and working directories on startup.",
        keywords: "restore session launch startup tabs splits workspace",
        category: SettingsCategory::SessionsAndPerf,
        is_modified: |s, d| s.restore_session_on_launch != d.restore_session_on_launch,
        render_row: render_restore_session_row,
    },
    bool_desc!(
        "auto_start_daemon",
        "Auto-start daemon on launch",
        "Automatically keep the per-user PTY session daemon running when TermEmu opens.",
        "daemon background pty session auto start launchagent",
        SettingsCategory::SessionsAndPerf,
        |s: &AppSettings| s.auto_start_daemon,
        |s: &mut AppSettings, v| s.auto_start_daemon = v
    ),
    bool_desc!(
        "show_menubar_icon",
        "Show macOS menu bar icon",
        "Display a TermEmu icon in the macOS top bar with live daemon status and quick actions.",
        "menubar menu bar top bar status item icon tray macos daemon",
        SettingsCategory::SessionsAndPerf,
        |s: &AppSettings| s.show_menubar_icon,
        |s: &mut AppSettings, v| s.show_menubar_icon = v
    ),
    bool_desc!(
        "auto_check_updates",
        "Auto-check updates",
        "Automatically check GitHub Releases for new TermEmu versions.",
        "auto check updates releases version upgrade",
        SettingsCategory::SessionsAndPerf,
        |s: &AppSettings| s.auto_check_updates,
        |s: &mut AppSettings, v| s.auto_check_updates = v
    ),
];

// ── Modified Counting & Multi-Token Query Matching ───────────────────────────

/// Counts how many core user-facing settings in `settings` currently differ from
/// `AppSettings::default()`, including keyboard shortcut overrides and float
/// slider tolerance (`> 1e-4`).
pub fn count_modified_settings(settings: &AppSettings) -> usize {
    let defaults = AppSettings::default();
    let registry_modified = SETTING_REGISTRY
        .iter()
        .filter(|desc| (desc.is_modified)(settings, &defaults))
        .count();
    registry_modified + settings.keybinding_overrides.len()
}

/// Counts all customized settings including overridden live OMP config keys so the
/// header `Modified (N)` pill matches the items displayed on the Modified page.
pub fn count_modified_settings_with_omp(settings: &AppSettings, omp: &OmpLiveConfig) -> usize {
    let omp_modified = omp.entries.iter().filter(|e| e.is_overridden).count();
    count_modified_settings(settings) + omp_modified
}

fn query_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|tok| tok.to_ascii_lowercase())
        .filter(|tok| !tok.is_empty())
        .collect()
}

fn tokens_match_fields(tokens: &[String], fields: &[&str]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    tokens.iter().all(|tok| {
        fields
            .iter()
            .any(|field| field.to_ascii_lowercase().contains(tok.as_str()))
    })
}

fn matching_descriptors(tokens: &[String]) -> Vec<&'static SettingDescriptor> {
    if tokens.is_empty() {
        return Vec::new();
    }
    SETTING_REGISTRY
        .iter()
        .filter(|desc| {
            tokens_match_fields(
                tokens,
                &[
                    desc.id,
                    desc.label,
                    desc.description,
                    desc.keywords,
                    desc.category.label(),
                ],
            )
        })
        .collect()
}

fn matching_themes(tokens: &[String]) -> Vec<DynamicThemePack> {
    if tokens.is_empty() {
        return Vec::new();
    }
    all_available_themes()
        .into_iter()
        .filter(|pack| {
            let mode_kw = match pack.appearance {
                AppearanceMode::Dark => "dark",
                AppearanceMode::Light => "light daylight",
                AppearanceMode::System => "system",
            };
            let source_kw = match pack.source {
                ThemeSource::BuiltIn => "builtin",
                ThemeSource::CustomJson | ThemeSource::Imported => "custom imported",
                ThemeSource::Omp => "omp custom",
            };
            let category_kw = if pack.source == ThemeSource::BuiltIn {
                crate::theme::THEME_PACKS
                    .iter()
                    .find(|p| p.id == pack.id)
                    .map(|p| p.category.label())
                    .unwrap_or("")
            } else {
                ""
            };
            tokens_match_fields(
                tokens,
                &[
                    pack.name.as_str(),
                    pack.subtitle.as_str(),
                    pack.id.as_str(),
                    category_kw,
                    mode_kw,
                    source_kw,
                    "color scheme theme palette",
                ],
            )
        })
        .collect()
}

fn matching_shortcuts(
    tokens: &[String],
    settings: &AppSettings,
) -> Vec<&'static ShortcutDef> {
    if tokens.is_empty() {
        return Vec::new();
    }
    SHORTCUT_DEFS
        .iter()
        .filter(|def| {
            let spec = effective_binding(def, &settings.keybinding_overrides);
            let glyphs = format_keystroke_display(spec);
            tokens_match_fields(
                tokens,
                &[
                    def.label,
                    def.group,
                    def.id,
                    spec,
                    glyphs.as_str(),
                    "shortcut keybinding keyboard hotkey",
                ],
            )
        })
        .take(MAX_SHORTCUT_SEARCH_HITS)
        .collect()
}

fn matching_api_key_entries(tokens: &[String]) -> Vec<&'static ApiKeySearchEntry> {
    if tokens.is_empty() {
        return Vec::new();
    }
    API_KEY_SEARCH_ENTRIES
        .iter()
        .filter(|entry| {
            tokens_match_fields(
                tokens,
                &[
                    entry.title,
                    entry.subtitle,
                    entry.env_var,
                    entry.login_cmd,
                    entry.agent_kind.display_name(),
                    entry.agent_kind.short_name(),
                    entry.keywords,
                ],
            )
        })
        .collect()
}

fn matching_omp_entries<'a>(
    tokens: &[String],
    entries: &'a [OmpConfigEntry],
) -> Vec<&'a OmpConfigEntry> {
    if tokens.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .filter(|entry| {
            tokens_match_fields(
                tokens,
                &[
                    entry.key.as_str(),
                    entry.description.as_str(),
                    entry.namespace.as_str(),
                    "omp config",
                ],
            )
        })
        .take(MAX_OMP_SEARCH_HITS)
        .collect()
}

// ── Shared section helpers ───────────────────────────────────────────────────

fn open_category_button(
    id: impl Into<SharedString>,
    cat: SettingsCategory,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    Button::new(id.into())
        .label(format!("Open {} →", cat.label()))
        .ghost()
        .xsmall()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.settings_ui.modified_only = false;
            this.select_settings_category(cat, window, cx);
        }))
        .into_any_element()
}

fn render_theme_chip(
    pack: &DynamicThemePack,
    active: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let border_col = if active {
        tokens.border_strong
    } else {
        tokens.border_subtle
    };
    let id_hover = pack.id.clone();
    let id_click = pack.id.clone();
    let source_pill: Option<&'static str> = match pack.source {
        ThemeSource::BuiltIn => None,
        ThemeSource::Omp => Some("OMP"),
        ThemeSource::CustomJson | ThemeSource::Imported => Some("Custom"),
    };

    div()
        .id(SharedString::from(format!("sr-theme-{}", pack.id)))
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .cursor(CursorStyle::PointingHand)
        .bg(if active {
            active_bg
        } else {
            Hsla::transparent_black()
        })
        .border_1()
        .border_color(border_col)
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .gap(px(7.0))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered {
                this.set_preview_theme_id(Some(id_hover.clone()), cx);
            } else {
                this.clear_preview_theme_if_matches(&id_hover, cx);
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.apply_theme_pack(&id_click, cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.5))
                .child(
                    div()
                        .w(px(9.0))
                        .h(px(9.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.term_bg))
                        .border_1()
                        .border_color(tokens.border_strong),
                )
                .child(
                    div()
                        .w(px(9.0))
                        .h(px(9.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.accent_rgb)),
                )
                .child(
                    div()
                        .w(px(9.0))
                        .h(px(9.0))
                        .rounded_full()
                        .bg(rgb_hex(pack.ansi[2])),
                ),
        )
        .child(
            div()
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
                .child(pack.name.clone()),
        )
        .when_some(source_pill, |el, tag| {
            el.child(
                div()
                    .px(px(4.5))
                    .py(px(0.5))
                    .rounded(px(4.0))
                    .bg(recessed_bg(tokens))
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(8.5))
                    .text_color(tokens.text_faint)
                    .child(tag),
            )
        })
        .when(active, |el| {
            el.child(
                Icon::new(IconName::Check)
                    .size(px(11.0))
                    .text_color(tokens.accent),
            )
        })
        .into_any_element()
}

fn render_shortcut_row(
    id_prefix: &'static str,
    def: &'static ShortcutDef,
    subtitle: String,
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let def_id = def.id;
    let is_overridden = settings.keybinding_overrides.contains_key(def_id);
    let recording = shell.recording_shortcut_id == Some(def_id);
    let spec = effective_binding(def, &settings.keybinding_overrides);
    let display = if recording {
        "Press keys…".to_string()
    } else {
        format_keystroke_display(spec)
    };
    let hover_bg = tokens.hover_bg;
    let keycap_bg = if recording {
        tokens.accent.opacity(0.16)
    } else {
        recessed_bg(tokens)
    };
    let keycap_border = if recording {
        tokens.accent
    } else {
        tokens.border_subtle
    };
    let reset_btn = is_overridden.then(|| {
        inline_reset_button(
            format!("{id_prefix}-rst-{def_id}"),
            move |this, _, cx| {
                this.reset_shortcut_override(def_id, cx);
            },
            cx,
        )
    });

    let keycap = div()
        .id(SharedString::from(format!("{id_prefix}-rec-{def_id}")))
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .cursor(CursorStyle::PointingHand)
        .bg(keycap_bg)
        .border_1()
        .border_color(keycap_border)
        .when(!recording, |el| el.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .justify_center()
        .font_family(tokens.ui_mono.clone())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if recording {
            tokens.accent
        } else {
            tokens.text
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.start_recording_shortcut(def_id, window, cx);
        }))
        .child(display)
        .into_any_element();

    setting_row_ex(
        def.label,
        Some(subtitle),
        is_overridden,
        reset_btn,
        tokens,
        keycap,
    )
}

fn render_api_key_row(
    entry: &'static ApiKeySearchEntry,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let status = agent_api_key_status(entry.env_var);
    let (status_label, status_color) = match status {
        AgentApiKeyStatus::SavedInVault => ("In Vault", tokens.success),
        AgentApiKeyStatus::FromEnvironment => ("From env", tokens.accent),
        AgentApiKeyStatus::Unset => ("Not set", tokens.text_faint),
    };
    let login_cmd = entry.login_cmd;
    let entry_id = entry.id;

    let controls = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(status_indicator(status_label, status_color, tokens))
        .child(
            Button::new(SharedString::from(format!("sr-apikey-signin-{entry_id}")))
                .label("Sign in")
                .icon(IconName::Terminal)
                .ghost()
                .xsmall()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run_command_in_terminal(login_cmd.to_string(), window, cx);
                })),
        )
        .child(
            Button::new(SharedString::from(format!("sr-apikey-vault-{entry_id}")))
                .label("Vault")
                .icon(IconName::KeyRound)
                .outline()
                .xsmall()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_secrets_vault_pane(window, cx);
                })),
        )
        .into_any_element();

    setting_row_ex(
        entry.title,
        Some(format!("{} · {}", entry.env_var, entry.subtitle)),
        false,
        None,
        tokens,
        controls,
    )
}

fn render_omp_search_row(
    entry: &OmpConfigEntry,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let key_jump = entry.key.clone();
    let val_preview = entry.display_value();
    let type_lbl = entry.value_type.short_label();
    let hover_bg = tokens.hover_bg;
    let accent = tokens.accent;

    div()
        .id(SharedString::from(format!("sr-omp-{}", entry.key)))
        .w_full()
        .min_h(px(40.0))
        .py(px(8.0))
        .px(px(4.0))
        .rounded(px(6.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.settings_ui.modified_only = false;
            this.omp_all_search_query = key_jump.clone();
            this.omp_all_only_modified = false;
            this.omp_all_type_filter = None;
            this.settings_controls
                .omp_all_search_input
                .update(cx, |inp, cx| {
                    inp.set_value(key_jump.clone(), window, cx);
                });
            this.select_settings_category(SettingsCategory::OmpConfig, window, cx);
        }))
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
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(entry.key.clone()),
                        )
                        .when(entry.is_overridden, |el| {
                            el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                        }),
                )
                .when(!entry.description.is_empty(), |el| {
                    el.child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(entry.description.clone()),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(recessed_bg(tokens))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.8))
                        .text_color(tokens.text_muted)
                        .child(val_preview),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint)
                        .child(type_lbl),
                ),
        )
        .into_any_element()
}

// ── Public Page Renderers ────────────────────────────────────────────────────

/// Renders live inline search results across all registered `AppSettings` controls,
/// color schemes, keyboard shortcuts, Agent Vault API keys, and OMP config keys.
pub fn render_search_results_page(
    query: &str,
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let tokens_q = query_tokens(query);
    let defaults = AppSettings::default();

    let desc_hits = matching_descriptors(&tokens_q);
    let theme_hits = matching_themes(&tokens_q);
    let shortcut_hits = matching_shortcuts(&tokens_q, settings);
    let api_key_hits = matching_api_key_entries(&tokens_q);
    let omp_hits = matching_omp_entries(&tokens_q, &shell.omp_live_config.entries);

    if desc_hits.is_empty()
        && theme_hits.is_empty()
        && shortcut_hits.is_empty()
        && api_key_hits.is_empty()
        && omp_hits.is_empty()
    {
        return div()
            .w_full()
            .py(px(48.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(
                Icon::new(IconName::Search)
                    .size(px(20.0))
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child("No matching settings"),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(tokens.text_muted)
                    .child("Try searching for font size, fold work, sandbox, cursor blink, or api key."),
            )
            .child(
                div().pt(px(4.0)).child(
                    Button::new("sr-clear-search")
                        .label("Clear search")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settings_search_query.clear();
                            this.settings_controls
                                .search_input
                                .update(cx, |inp, cx| inp.set_value("", window, cx));
                            cx.notify();
                        })),
                ),
            )
            .into_any_element();
    }

    let mut sections: Vec<AnyElement> = Vec::new();

    // 1. Live inline setting controls grouped by SettingsCategory.
    for &cat in SettingsCategory::ALL {
        let rows: Vec<AnyElement> = desc_hits
            .iter()
            .filter(|desc| desc.category == cat)
            .map(|desc| (desc.render_row)(shell, settings, &defaults, tokens, cx))
            .collect();
        if !rows.is_empty() {
            let open_btn =
                open_category_button(format!("sr-open-cat-{}", cat.index()), cat, cx);
            sections.push(section_group(
                cat.label(),
                None::<&str>,
                Some(open_btn),
                rows,
                tokens,
            ));
        }
    }

    // 2. Matching Agent Vault API Keys & CLI Sign-in.
    if !api_key_hits.is_empty() {
        let rows: Vec<AnyElement> = api_key_hits
            .into_iter()
            .map(|entry| render_api_key_row(entry, tokens, cx))
            .collect();
        let open_btn = open_category_button(
            "sr-open-providers",
            SettingsCategory::ProvidersAndKeys,
            cx,
        );
        sections.push(section_group(
            "Agent Vault API Keys & Sign-in",
            Some("Live encrypted Vault status with direct CLI sign-in."),
            Some(open_btn),
            rows,
            tokens,
        ));
    }

    // 3. Matching Color Schemes (clickable swatch chips with live hover preview).
    if !theme_hits.is_empty() {
        let active_pack = resolve_effective_theme_pack(settings, None, tokens.is_dark);
        let chips: Vec<AnyElement> = theme_hits
            .iter()
            .map(|pack| {
                render_theme_chip(
                    pack,
                    active_pack.id.eq_ignore_ascii_case(&pack.id),
                    tokens,
                    cx,
                )
            })
            .collect();
        let open_btn = open_category_button("sr-open-themes", SettingsCategory::Appearance, cx);
        sections.push(section_panel(
            "Matching Color Schemes",
            Some("Hover to preview live; click any palette chip to apply immediately."),
            Some(open_btn),
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(chips)
                .into_any_element(),
            tokens,
        ));
    }

    // 4. Matching Keyboard Shortcuts (clickable keycap recorders).
    if !shortcut_hits.is_empty() {
        let rows: Vec<AnyElement> = shortcut_hits
            .into_iter()
            .map(|def| {
                render_shortcut_row(
                    "sr-sc",
                    def,
                    def.group.to_string(),
                    shell,
                    settings,
                    tokens,
                    cx,
                )
            })
            .collect();
        let open_btn = open_category_button("sr-open-shortcuts", SettingsCategory::Keyboard, cx);
        sections.push(section_group(
            "Matching Keyboard Shortcuts",
            Some("Click any keycap to record a new binding directly."),
            Some(open_btn),
            rows,
            tokens,
        ));
    }

    // 5. Matching Live OMP Config Keys (up to 15 hits).
    if !omp_hits.is_empty() {
        let rows: Vec<AnyElement> = omp_hits
            .into_iter()
            .map(|entry| render_omp_search_row(entry, tokens, cx))
            .collect();
        let open_btn = open_category_button("sr-open-omp", SettingsCategory::OmpConfig, cx);
        sections.push(section_group(
            "Matching Live OMP Keys",
            Some("Click any key to open and edit it in OMP Config."),
            Some(open_btn),
            rows,
            tokens,
        ));
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .children(sections)
        .into_any_element()
}

/// Renders only the settings currently modified from TermEmu defaults, plus any
/// custom keyboard shortcuts and overridden live OMP config keys.
pub fn render_modified_settings_page(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let mut sections: Vec<AnyElement> = Vec::new();

    // 1. Modified AppSettings descriptors grouped by category.
    for &cat in SettingsCategory::ALL {
        let rows: Vec<AnyElement> = SETTING_REGISTRY
            .iter()
            .filter(|desc| desc.category == cat && (desc.is_modified)(settings, &defaults))
            .map(|desc| (desc.render_row)(shell, settings, &defaults, tokens, cx))
            .collect();
        if !rows.is_empty() {
            let open_btn =
                open_category_button(format!("mod-open-cat-{}", cat.index()), cat, cx);
            sections.push(section_group(
                cat.label(),
                None::<&str>,
                Some(open_btn),
                rows,
                tokens,
            ));
        }
    }

    // 2. Custom Keyboard Shortcuts section.
    if !settings.keybinding_overrides.is_empty() {
        let mut rows: Vec<AnyElement> = Vec::new();
        for def in SHORTCUT_DEFS {
            if settings.keybinding_overrides.contains_key(def.id) {
                let default_disp = format_keystroke_display(def.default_binding);
                rows.push(render_shortcut_row(
                    "mod-sc",
                    def,
                    format!("{} · Default {}", def.group, default_disp),
                    shell,
                    settings,
                    tokens,
                    cx,
                ));
            }
        }
        // Include any extra override keys not present in SHORTCUT_DEFS deterministically.
        let mut extra_keys: Vec<(&String, &String)> = settings
            .keybinding_overrides
            .iter()
            .filter(|(k, _)| !SHORTCUT_DEFS.iter().any(|d| d.id == k.as_str()))
            .collect();
        extra_keys.sort_by(|a, b| a.0.cmp(b.0));
        for (raw_id, spec) in extra_keys {
            let key_remove = raw_id.clone();
            let display = format_keystroke_display(spec);
            let reset_btn = inline_reset_button(
                format!("mod-sc-rst-extra-{raw_id}"),
                move |this, _, cx| {
                    let k = key_remove.clone();
                    this.mutate_settings(
                        move |s| {
                            s.keybinding_overrides.remove(&k);
                        },
                        cx,
                    );
                    let overrides = cx
                        .global::<AppThemeState>()
                        .settings
                        .keybinding_overrides
                        .clone();
                    register_keybindings_with_overrides(&overrides, cx);
                    this.show_toast("Shortcut reset to default".into(), cx);
                },
                cx,
            );
            rows.push(setting_row_ex(
                raw_id.clone(),
                Some("Custom keybinding override"),
                true,
                Some(reset_btn),
                tokens,
                div()
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .bg(recessed_bg(tokens))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(11.0))
                    .text_color(tokens.text)
                    .child(display)
                    .into_any_element(),
            ));
        }

        if !rows.is_empty() {
            let open_btn =
                open_category_button("mod-open-keyboard", SettingsCategory::Keyboard, cx);
            sections.push(section_group(
                "Custom Keyboard Shortcuts",
                Some("Keybindings overridden from TermEmu defaults."),
                Some(open_btn),
                rows,
                tokens,
            ));
        }
    }

    // 3. Modified Live OMP Config section.
    let modified_omp: Vec<&OmpConfigEntry> = shell
        .omp_live_config
        .entries
        .iter()
        .filter(|entry| entry.is_overridden)
        .collect();
    if !modified_omp.is_empty() {
        let rows: Vec<AnyElement> = modified_omp
            .into_iter()
            .map(|entry| {
                let key_reset = entry.key.clone();
                let key_jump = entry.key.clone();
                let val_preview = entry.display_value();
                let reset_btn = inline_reset_button(
                    format!("mod-omp-rst-{}", entry.key),
                    move |this, _, cx| {
                        this.reset_omp_dynamic_setting(key_reset.clone(), cx);
                    },
                    cx,
                );
                let control = div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .bg(recessed_bg(tokens))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(val_preview),
                    )
                    .child(
                        Button::new(SharedString::from(format!("mod-omp-edit-{}", entry.key)))
                            .label("Edit")
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings_ui.modified_only = false;
                                this.omp_all_search_query = key_jump.clone();
                                this.omp_all_only_modified = false;
                                this.omp_all_type_filter = None;
                                this.settings_controls
                                    .omp_all_search_input
                                    .update(cx, |inp, cx| {
                                        inp.set_value(key_jump.clone(), window, cx);
                                    });
                                this.select_settings_category(
                                    SettingsCategory::OmpConfig,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .into_any_element();

                setting_row_ex(
                    entry.key.clone(),
                    (!entry.description.is_empty()).then(|| entry.description.clone()),
                    true,
                    Some(reset_btn),
                    tokens,
                    control,
                )
            })
            .collect();

        let open_btn = open_category_button("mod-open-omp", SettingsCategory::OmpConfig, cx);
        sections.push(section_group(
            "Modified OMP Config",
            Some("Keys overridden in ~/.omp/agent/config.yml."),
            Some(open_btn),
            rows,
            tokens,
        ));
    }

    if sections.is_empty() {
        return div()
            .w_full()
            .py(px(56.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .child(
                Icon::new(IconName::Check)
                    .size(px(20.0))
                    .text_color(tokens.text_faint),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child("All settings are at their defaults"),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(tokens.text_muted)
                    .child("Customized settings appear here for quick review and one-click reset."),
            )
            .child(
                div().pt(px(6.0)).child(
                    Button::new("mod-back-appearance")
                        .label("Back to Appearance")
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settings_ui.modified_only = false;
                            this.select_settings_category(
                                SettingsCategory::Appearance,
                                window,
                                cx,
                            );
                        })),
                ),
            )
            .into_any_element();
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(22.0))
        .children(sections)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn default_settings_has_zero_modifications() {
        let defaults = AppSettings::default();
        assert_eq!(count_modified_settings(&defaults), 0);

        for desc in SETTING_REGISTRY {
            assert!(
                !(desc.is_modified)(&defaults, &defaults),
                "descriptor `{}` reported modified on AppSettings::default()",
                desc.id
            );
        }
    }

    #[test]
    fn registry_has_broad_coverage_and_unique_ids() {
        assert!(
            SETTING_REGISTRY.len() >= 40,
            "expected at least 40 descriptors, got {}",
            SETTING_REGISTRY.len()
        );
        let mut ids = HashSet::new();
        for desc in SETTING_REGISTRY {
            assert!(ids.insert(desc.id), "duplicate SettingDescriptor id `{}`", desc.id);
        }
        let mut api_ids = HashSet::new();
        for entry in API_KEY_SEARCH_ENTRIES {
            assert!(
                api_ids.insert(entry.id),
                "duplicate ApiKeySearchEntry id `{}`",
                entry.id
            );
        }
    }

    #[test]
    fn float_slider_tolerance_ignores_rounding_noise() {
        let defaults = AppSettings::default();
        let mut s = defaults.clone();
        s.font_size = defaults.font_size + 5e-5;
        s.window_opacity = defaults.window_opacity - 5e-5;
        s.color_adjustments.brightness = defaults.color_adjustments.brightness + 5e-5;
        assert_eq!(count_modified_settings(&s), 0);
    }

    #[test]
    fn mutating_and_resetting_individual_settings_updates_count() {
        let defaults = AppSettings::default();
        let mut s = defaults.clone();

        s.font_size = 15.5;
        assert_eq!(count_modified_settings(&s), 1);

        s.agent_fold_work = !defaults.agent_fold_work;
        assert_eq!(count_modified_settings(&s), 2);

        s.window_material = WindowMaterial::Solid;
        assert_eq!(count_modified_settings(&s), 3);

        s.keybinding_overrides
            .insert("new_tab".to_string(), "cmd-shift-t".to_string());
        assert_eq!(count_modified_settings(&s), 4);

        s.color_adjustments.brightness = 0.12;
        assert_eq!(count_modified_settings(&s), 5);

        s.notifications.do_not_disturb = true;
        assert_eq!(count_modified_settings(&s), 6);

        s.prompt.blank_line = !defaults.prompt.blank_line;
        assert_eq!(count_modified_settings(&s), 7);

        s.editor_keymap = EditorKeymap::Vim;
        assert_eq!(count_modified_settings(&s), 8);

        s.restore_session_on_launch = !defaults.restore_session_on_launch;
        assert_eq!(count_modified_settings(&s), 9);

        // Reset one by one and ensure count decrements cleanly back to 0.
        s.restore_session_on_launch = defaults.restore_session_on_launch;
        s.editor_keymap = defaults.editor_keymap;
        s.prompt.blank_line = defaults.prompt.blank_line;
        s.notifications.do_not_disturb = defaults.notifications.do_not_disturb;
        s.color_adjustments.brightness = defaults.color_adjustments.brightness;
        s.keybinding_overrides.clear();
        s.window_material = defaults.window_material;
        s.agent_fold_work = defaults.agent_fold_work;
        s.font_size = defaults.font_size;
        assert_eq!(count_modified_settings(&s), 0);
    }

    #[test]
    fn multi_token_search_matches_expected_descriptors_and_api_keys() {
        let fold_hits: Vec<&str> = matching_descriptors(&query_tokens("fold work"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(
            fold_hits.contains(&"agent_fold_work"),
            "expected `agent_fold_work` in {fold_hits:?}"
        );

        let font_hits: Vec<&str> = matching_descriptors(&query_tokens("font size"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(font_hits.contains(&"font_size"), "missing terminal font_size in {font_hits:?}");
        assert!(
            font_hits.contains(&"viewer_font_size"),
            "missing editor viewer_font_size in {font_hits:?}"
        );
        assert!(
            font_hits.contains(&"agent_font_size"),
            "missing agent agent_font_size in {font_hits:?}"
        );

        let blink_hits: Vec<&str> = matching_descriptors(&query_tokens("cursor blink"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(
            blink_hits.contains(&"cursor_blink"),
            "expected `cursor_blink` in {blink_hits:?}"
        );
        // Token order & case independence.
        let blink_rev: Vec<&str> = matching_descriptors(&query_tokens("BLINK   Cursor"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(blink_hits, blink_rev);

        let api_hits: Vec<&str> = matching_api_key_entries(&query_tokens("api key"))
            .into_iter()
            .map(|e| e.env_var)
            .collect();
        assert!(api_hits.contains(&"ANTHROPIC_API_KEY"));
        assert!(api_hits.contains(&"OPENAI_API_KEY"));
        assert!(api_hits.contains(&"GEMINI_API_KEY"));
        assert!(api_hits.contains(&"OPENROUTER_API_KEY"));

        let sandbox_hits: Vec<&str> = matching_descriptors(&query_tokens("sandbox"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(
            sandbox_hits.contains(&"agent_sandbox_mode"),
            "expected `agent_sandbox_mode` in {sandbox_hits:?}"
        );
        assert!(
            sandbox_hits.contains(&"agent_isolation_mode"),
            "expected `agent_isolation_mode` in {sandbox_hits:?}"
        );

        // Empty or unmatched query yields zero results.
        assert!(matching_descriptors(&query_tokens("   ")).is_empty());
        assert!(matching_descriptors(&query_tokens("zzzz-no-such-setting")).is_empty());
        assert!(matching_api_key_entries(&query_tokens("zzzz-no-such-setting")).is_empty());
    }

    #[test]
    fn search_matches_themes_and_shortcuts() {
        let defaults = AppSettings::default();
        let theme_hits: Vec<String> = matching_themes(&query_tokens("tokyo"))
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert!(
            theme_hits.iter().any(|id| id.contains("tokyo")),
            "expected Tokyo theme in {theme_hits:?}"
        );

        let sc_hits: Vec<&str> = matching_shortcuts(&query_tokens("split right"), &defaults)
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(
            sc_hits.contains(&"split_right"),
            "expected `split_right` in {sc_hits:?}"
        );
    }

    #[test]
    fn search_matches_new_settings_and_counts_omp_overrides() {
        let defaults = AppSettings::default();
        for (query, expected_id) in [
            ("follow omp theme", "follow_omp_theme"),
            ("wallpaper opacity", "background_image_opacity"),
            ("wallpaper scrim", "background_image_scrim"),
            ("wallpaper fit", "background_image_fit"),
            ("programming ligatures", "font_ligatures"),
            ("smooth fade blink", "cursor_smooth_blink"),
            ("cursor glide", "cursor_glide"),
            ("lock cursor shape", "cursor_programs_lock"),
            ("mouse pointer", "pointer_shape"),
            ("rail width", "rail_width"),
            ("collapse rail", "rail_collapsed"),
        ] {
            let hits: Vec<&str> = matching_descriptors(&query_tokens(query))
                .into_iter()
                .map(|d| d.id)
                .collect();
            assert!(
                hits.contains(&expected_id),
                "expected `{expected_id}` for query `{query}`, got {hits:?}"
            );
        }

        let omp = OmpLiveConfig {
            entries: vec![
                OmpConfigEntry {
                    key: "compaction.thresholdPercent".to_string(),
                    namespace: "compaction".to_string(),
                    value_type: term_core::OmpValueType::Number,
                    value: serde_json::json!(65),
                    description: String::new(),
                    is_overridden: true,
                },
                OmpConfigEntry {
                    key: "retry.enabled".to_string(),
                    namespace: "retry".to_string(),
                    value_type: term_core::OmpValueType::Boolean,
                    value: serde_json::json!(true),
                    description: String::new(),
                    is_overridden: false,
                },
            ],
            ..OmpLiveConfig::default()
        };
        assert_eq!(count_modified_settings(&defaults), 0);
        assert_eq!(count_modified_settings_with_omp(&defaults, &omp), 1);
    }

    #[test]
    fn search_matches_omp_keys_with_cap_and_json_ids() {
        let json_id_hits: Vec<&str> = matching_descriptors(&query_tokens("agent_fold_work"))
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(json_id_hits, vec!["agent_fold_work"]);

        let entries: Vec<OmpConfigEntry> = (0..25)
            .map(|i| OmpConfigEntry {
                key: format!("compaction.option_{i}"),
                namespace: "compaction".to_string(),
                value_type: term_core::OmpValueType::Number,
                value: serde_json::json!(i),
                description: format!("Compaction tuning knob #{i}"),
                is_overridden: i % 5 == 0,
            })
            .collect();

        let omp_hits = matching_omp_entries(&query_tokens("compaction tuning"), &entries);
        assert_eq!(omp_hits.len(), MAX_OMP_SEARCH_HITS);
        assert_eq!(omp_hits[0].key, "compaction.option_0");
    }
}
