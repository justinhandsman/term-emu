//! Apple / Geist Editorial **Native Prompt Studio** settings page.
//!
//! Dedicated page for TermEmu's zero-fork pure-zsh prompt engine:
//! 1. **Live Preview** — realistic interactive preview matching `settings.prompt` with status indicator
//! 2. **Prompt Engine** — enable toggle, blank line, Nerd icons, custom glyph input + quick chips
//! 3. **Presets** — compact selectable grid of all 14 `PromptPreset::ALL`
//! 4. **Style & Structure** — palette, fill, shape, frame, separators, directory, git, and clock styles
//! 5. **Segments** — toggleable chips for all `PromptSegment::ALL`

use crate::settings::components::{
    choice_chip, inline_reset_button, neutral_plate_bg, recessed_bg, section_footnote,
    section_group, section_panel, segmented_control, setting_row_ex, status_indicator,
};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, div,
};
use term_core::{
    AppSettings, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill,
    PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape,
    TerminalPromptSettings,
};

const QUICK_GLYPHS: &[&str] = &["❯", "λ", "›", "$", "➜"];

fn prompt_preview_colors(scheme: PromptColorScheme) -> (Hsla, Hsla, Hsla, Hsla, Hsla, Hsla, Hsla) {
    // Returns (dir_bg, dir_fg, git_bg, git_fg, dur_bg, meta_fg, accent)
    match scheme {
        PromptColorScheme::Tern => (
            rgb_hex(0x2563EB),
            rgb_hex(0xF8FAFC),
            rgb_hex(0x16A34A),
            rgb_hex(0x052E16),
            rgb_hex(0xD97706),
            rgb_hex(0xCBD5E1),
            rgb_hex(0x38BDF8),
        ),
        PromptColorScheme::Classic => (
            rgb_hex(0x1E293B),
            rgb_hex(0x60A5FA),
            rgb_hex(0x1F2937),
            rgb_hex(0x4ADE80),
            rgb_hex(0x1F2937),
            rgb_hex(0x94A3B8),
            rgb_hex(0x4ADE80),
        ),
        PromptColorScheme::Rainbow => (
            rgb_hex(0x0284C7),
            rgb_hex(0xFFFFFF),
            rgb_hex(0x65A30D),
            rgb_hex(0x0F172A),
            rgb_hex(0xEA580C),
            rgb_hex(0xC4B5FD),
            rgb_hex(0x22C55E),
        ),
        PromptColorScheme::Lean => (
            rgb_hex(0x1E293B),
            rgb_hex(0x38BDF8),
            rgb_hex(0x1E293B),
            rgb_hex(0x94A3B8),
            rgb_hex(0x1E293B),
            rgb_hex(0x94A3B8),
            rgb_hex(0xA855F7),
        ),
        PromptColorScheme::Pure => (
            rgb_hex(0x1E293B),
            rgb_hex(0x60A5FA),
            rgb_hex(0x1E293B),
            rgb_hex(0x9CA3AF),
            rgb_hex(0x1E293B),
            rgb_hex(0x9CA3AF),
            rgb_hex(0xEC4899),
        ),
        PromptColorScheme::Starship => (
            rgb_hex(0x164E63),
            rgb_hex(0x22D3EE),
            rgb_hex(0x3B0764),
            rgb_hex(0xC084FC),
            rgb_hex(0x422006),
            rgb_hex(0xA7F3D0),
            rgb_hex(0x4ADE80),
        ),
        PromptColorScheme::Agnoster => (
            rgb_hex(0x2563EB),
            rgb_hex(0xFFFFFF),
            rgb_hex(0x84CC16),
            rgb_hex(0x0F172A),
            rgb_hex(0xEAB308),
            rgb_hex(0xE2E8F0),
            rgb_hex(0x38BDF8),
        ),
        PromptColorScheme::Catppuccin => (
            rgb_hex(0x89B4FA),
            rgb_hex(0x1E1E2E),
            rgb_hex(0xA6E3A1),
            rgb_hex(0x1E1E2E),
            rgb_hex(0xFAB387),
            rgb_hex(0xCBA6F7),
            rgb_hex(0xF5C2E7),
        ),
        PromptColorScheme::Gruvbox => (
            rgb_hex(0x458588),
            rgb_hex(0xFBF1C7),
            rgb_hex(0x98971A),
            rgb_hex(0x282828),
            rgb_hex(0xD79921),
            rgb_hex(0xEBDBB2),
            rgb_hex(0xB8BB26),
        ),
        PromptColorScheme::Pastel => (
            rgb_hex(0x93C5FD),
            rgb_hex(0x0F172A),
            rgb_hex(0x86EFAC),
            rgb_hex(0x0F172A),
            rgb_hex(0xFDE68A),
            rgb_hex(0xE9D5FF),
            rgb_hex(0xF9A8D4),
        ),
        PromptColorScheme::TokyoNight => (
            rgb_hex(0x7AA2F7),
            rgb_hex(0x1A1B26),
            rgb_hex(0x9ECE6A),
            rgb_hex(0x1A1B26),
            rgb_hex(0xE0AF68),
            rgb_hex(0xBB9AF7),
            rgb_hex(0x7DCFFF),
        ),
        PromptColorScheme::Nord => (
            rgb_hex(0x5E81AC),
            rgb_hex(0xECEFF4),
            rgb_hex(0xA3BE8C),
            rgb_hex(0x2E3440),
            rgb_hex(0xEBCB8B),
            rgb_hex(0xD8DEE9),
            rgb_hex(0x88C0D0),
        ),
        PromptColorScheme::Dracula => (
            rgb_hex(0xBD93F9),
            rgb_hex(0x282A36),
            rgb_hex(0x50FA7B),
            rgb_hex(0x282A36),
            rgb_hex(0xFFB86C),
            rgb_hex(0x8BE9FD),
            rgb_hex(0xFF79C6),
        ),
        PromptColorScheme::Monochrome => (
            rgb_hex(0x3F3F46),
            rgb_hex(0xF4F4F5),
            rgb_hex(0x27272A),
            rgb_hex(0xD4D4D8),
            rgb_hex(0x27272A),
            rgb_hex(0xA1A1AA),
            rgb_hex(0xE4E4E7),
        ),
    }
}

fn luma(c: Hsla) -> f32 {
    let r: Rgba = c.into();
    0.2126 * r.r + 0.7152 * r.g + 0.0722 * r.b
}

/// Picks the more legible foreground between a segment's `fg` and `bg` when rendered as plain text.
fn text_mode_ink(bg: Hsla, fg: Hsla, canvas_bg: Hsla) -> Hsla {
    let canvas_l = luma(canvas_bg);
    if (luma(fg) - canvas_l).abs() >= (luma(bg) - canvas_l).abs() {
        fg
    } else {
        bg
    }
}

fn render_prompt_live_preview(settings: &AppSettings, tokens: &ThemeTokens) -> AnyElement {
    let p = &settings.prompt;
    let (dir_bg, dir_fg, git_bg, git_fg, dur_bg, meta_fg, accent) = prompt_preview_colors(p.colors);
    let is_blocks = p.fill == PromptFill::Blocks;
    let chip_radius = match p.shape {
        PromptShape::Pill => 99.0,
        PromptShape::Rounded | PromptShape::Chips => 5.0,
        PromptShape::Square | PromptShape::Arrow | PromptShape::Slanted | PromptShape::Fade => 2.0,
    };
    let dir_label = match p.directory_style {
        PromptDirectoryStyle::FullPath => "~/Projects/term-emu",
        PromptDirectoryStyle::FromRepo => "term-emu/crates/term_app",
        PromptDirectoryStyle::LastThree => "Projects/term-emu",
        PromptDirectoryStyle::LastOnly => "term-emu",
    };
    let git_label = match p.git_style {
        PromptGitStyle::Counts => {
            if p.icons {
                " main *2 +1"
            } else {
                "main *2 +1"
            }
        }
        PromptGitStyle::Symbols => "main ✚●",
        PromptGitStyle::Compact => "main*",
        PromptGitStyle::BranchOnly => "main",
        PromptGitStyle::GitParen => "git:(main)",
    };
    let clock_label = match p.clock_style {
        PromptClockStyle::Hour24 => "18:42",
        PromptClockStyle::Hour24WithSeconds => "18:42:09",
        PromptClockStyle::Hour12 => "06:42 PM",
    };
    let sep_str = match p.separators {
        PromptSeparator::Space => " ",
        PromptSeparator::Words => " on ",
        PromptSeparator::Dot => " · ",
        PromptSeparator::Bar => " │ ",
    };
    let glyph = if !p.custom_prompt_glyph.trim().is_empty() {
        p.custom_prompt_glyph.clone()
    } else if p.preset == PromptPreset::RobbyRussell {
        "➜".to_string()
    } else {
        "❯".to_string()
    };

    let render_seg = |seg: PromptSegment| -> (String, Hsla, Hsla) {
        match seg {
            PromptSegment::OsIcon => (
                if p.icons { "" } else { "mac" }.to_string(),
                rgb_hex(0x272B36),
                rgb_hex(0xE2E8F0),
            ),
            PromptSegment::Directory => (
                if p.icons {
                    format!(" {dir_label}")
                } else {
                    dir_label.to_string()
                },
                dir_bg,
                if is_blocks {
                    dir_fg
                } else {
                    text_mode_ink(dir_bg, dir_fg, tokens.term_bg)
                },
            ),
            PromptSegment::Git => (
                git_label.to_string(),
                git_bg,
                if is_blocks {
                    git_fg
                } else {
                    text_mode_ink(git_bg, git_fg, tokens.term_bg)
                },
            ),
            PromptSegment::CommandDuration => ("1.4s".to_string(), dur_bg, rgb_hex(0xFBBF24)),
            PromptSegment::NodeVersion => ("v22".to_string(), rgb_hex(0x1E293B), rgb_hex(0x4ADE80)),
            PromptSegment::RustVersion => {
                ("1.86".to_string(), rgb_hex(0x1E293B), rgb_hex(0xFB923C))
            }
            PromptSegment::PythonVenv => ("venv".to_string(), rgb_hex(0x1E293B), rgb_hex(0xFACC15)),
            PromptSegment::Context => ("justin".to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::ExitStatus => ("✓".to_string(), rgb_hex(0x1E293B), accent),
            PromptSegment::Clock => (clock_label.to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::Host => ("macbook".to_string(), rgb_hex(0x1E293B), meta_fg),
            PromptSegment::Shell => ("zsh".to_string(), rgb_hex(0x1E293B), meta_fg),
        }
    };

    let build_row_segs = |segs: &[PromptSegment]| -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (idx, &seg) in segs.iter().enumerate() {
            let (text, bg, fg) = render_seg(seg);
            if idx > 0 && !is_blocks {
                out.push(
                    div()
                        .text_color(tokens.text_faint)
                        .child(sep_str)
                        .into_any_element(),
                );
            }
            if is_blocks {
                out.push(
                    div()
                        .px(px(6.5))
                        .py(px(1.5))
                        .rounded(px(chip_radius))
                        .bg(bg)
                        .text_color(fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                        .into_any_element(),
                );
            } else {
                out.push(
                    div()
                        .text_color(fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child(text)
                        .into_any_element(),
                );
            }
        }
        out
    };

    let (top_frame, bot_frame) = match p.frame {
        PromptFrame::None => ("", ""),
        PromptFrame::Rounded => ("╭─ ", "╰─ "),
        PromptFrame::Square => ("┌─ ", "└─ "),
    };

    let has_info_line = !p.left_segments.is_empty() || !p.right_segments.is_empty();
    let single_line = p.preset == PromptPreset::RobbyRussell && p.frame == PromptFrame::None;

    div()
        .w_full()
        .rounded(px(8.0))
        .bg(tokens.term_bg)
        .border_1()
        .border_color(tokens.border_subtle)
        .px(px(14.0))
        .py(px(12.0))
        .font_family(tokens.font_family.clone())
        .text_size(px(11.5))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .when(!p.enabled, |d| d.opacity(0.42))
        // Subtle prior output line so blank_line spacing is immediately legible
        .child(
            div()
                .pb(px(if p.blank_line { 7.0 } else { 1.0 }))
                .text_size(px(10.5))
                .text_color(tokens.text_faint.opacity(0.72))
                .child("Finished `dev` profile in 0.42s"),
        )
        .when(single_line, |el| {
            el.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(if is_blocks { 4.0 } else { 5.0 }))
                            .child(div().text_color(accent).font_weight(FontWeight::BOLD).child(glyph.clone()))
                            .children(build_row_segs(&p.left_segments))
                            .child(div().text_color(tokens.term_fg).child("cargo test --workspace"))
                            .child(
                                div()
                                    .w(px(6.5))
                                    .h(px(13.0))
                                    .rounded(px(1.5))
                                    .bg(tokens.cursor_color),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(if is_blocks { 4.0 } else { 0.0 }))
                            .children(build_row_segs(&p.right_segments)),
                    ),
            )
        })
        .when(!single_line, |el| {
            el.when(has_info_line, |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(if is_blocks { 4.0 } else { 0.0 }))
                                .when(!top_frame.is_empty(), |f| {
                                    f.child(div().text_color(tokens.text_faint).child(top_frame))
                                })
                                .children(build_row_segs(&p.left_segments)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(if is_blocks { 4.0 } else { 0.0 }))
                                .children(build_row_segs(&p.right_segments)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(!bot_frame.is_empty(), |f| {
                        f.child(div().text_color(tokens.text_faint).child(bot_frame))
                    })
                    .child(
                        div()
                            .text_color(accent)
                            .font_weight(FontWeight::BOLD)
                            .child(glyph),
                    )
                    .child(div().text_color(tokens.term_fg).child("cargo test --workspace"))
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(13.0))
                            .rounded(px(1.5))
                            .bg(tokens.cursor_color),
                    ),
            )
        })
        .into_any_element()
}

fn is_right_default(seg: PromptSegment) -> bool {
    matches!(
        seg,
        PromptSegment::ExitStatus
            | PromptSegment::NodeVersion
            | PromptSegment::RustVersion
            | PromptSegment::PythonVenv
            | PromptSegment::Context
            | PromptSegment::Clock
            | PromptSegment::Host
            | PromptSegment::Shell
    )
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let dp = &defaults.prompt;
    let p = &settings.prompt;
    let c = &shell.settings_controls;
    let prompt_modified = p != dp;

    // ── 1. Live Prompt Preview ────────────────────────────────────────────
    let preview_status = if p.enabled {
        status_indicator("Zero-fork pure zsh", tokens.success, tokens)
    } else {
        status_indicator("Disabled", tokens.text_faint, tokens)
    };

    let preview_panel = section_panel(
        "Live Prompt Preview",
        Some("Applies automatically to new zsh panes and refreshes in-place with zero plugins."),
        Some(preview_status),
        render_prompt_live_preview(settings, tokens),
        tokens,
    );

    // ── 2. Prompt Engine ──────────────────────────────────────────────────
    let enabled_mod = p.enabled != dp.enabled;
    let blank_mod = p.blank_line != dp.blank_line;
    let icons_mod = p.icons != dp.icons;
    let glyph_mod = p.custom_prompt_glyph != dp.custom_prompt_glyph;

    let engine_header_action = prompt_modified.then(|| {
        Button::new("prompt-reset-all")
            .ghost()
            .xsmall()
            .icon(IconName::RotateCcw)
            .label("Reset prompt")
            .on_click(cx.listener(|this, _, window, cx| {
                this.mutate_settings(|s| s.prompt = TerminalPromptSettings::default(), cx);
                let next = cx.global::<AppThemeState>().settings.clone();
                this.settings_controls.sync_from_settings(&next, window, cx);
            }))
            .into_any_element()
    });

    let glyph_controls = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(QUICK_GLYPHS.iter().map(|&g| {
                    let active = p.custom_prompt_glyph == g;
                    choice_chip(
                        format!("prompt-quick-glyph-{g}"),
                        g,
                        active,
                        tokens,
                        move |this, window, cx| {
                            this.mutate_settings(
                                |s| s.prompt.custom_prompt_glyph = g.to_string(),
                                cx,
                            );
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                })),
        )
        .child(
            div()
                .w(px(96.0))
                .child(Input::new(&c.prompt_glyph_input).small()),
        )
        .into_any_element();

    let engine_section = section_group(
        "Prompt Engine",
        None::<&str>,
        engine_header_action,
        vec![
            setting_row_ex(
                "Enable native prompt",
                Some("Writes TermEmu's pure-zsh prompt config and env automatically on save."),
                enabled_mod,
                enabled_mod.then(|| {
                    let def_enabled = dp.enabled;
                    inline_reset_button(
                        "reset-prompt-enabled",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.enabled = def_enabled, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-native-prompt")
                    .checked(p.enabled)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.prompt.enabled = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Blank line before prompt",
                Some("Insert a vertical breathing line between command output and the next prompt."),
                blank_mod,
                blank_mod.then(|| {
                    let def_blank = dp.blank_line;
                    inline_reset_button(
                        "reset-prompt-blank",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.blank_line = def_blank, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-prompt-blank")
                    .checked(p.blank_line)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.prompt.blank_line = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Show Nerd icons",
                Some("Display OS and git Nerd Font glyphs beside prompt segments."),
                icons_mod,
                icons_mod.then(|| {
                    let def_icons = dp.icons;
                    inline_reset_button(
                        "reset-prompt-icons",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.icons = def_icons, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-prompt-icons")
                    .checked(p.icons)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.prompt.icons = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Custom prompt glyph",
                Some("Pick a quick glyph or type up to 8 custom characters (blank uses default)."),
                glyph_mod,
                glyph_mod.then(|| {
                    inline_reset_button(
                        "reset-prompt-glyph",
                        |this, window, cx| {
                            this.mutate_settings(|s| s.prompt.custom_prompt_glyph.clear(), cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                glyph_controls,
            ),
        ],
        tokens,
    );

    // ── 3. Presets ────────────────────────────────────────────────────────
    let preset_mod = p.preset != dp.preset;
    let default_preset = dp.preset;
    let hover_bg = tokens.hover_bg;
    let plate_bg = neutral_plate_bg(tokens);

    let preset_chips = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(PromptPreset::ALL.iter().copied().map(|preset| {
            let active = p.preset == preset;
            let spec = preset.defaults();
            let (dir_bg, dir_fg, git_bg, _, _, _, accent) = prompt_preview_colors(spec.colors);
            let dot_a = if spec.fill == PromptFill::Blocks {
                dir_bg
            } else {
                dir_fg
            };
            let dot_b = if spec.fill == PromptFill::Blocks {
                git_bg
            } else {
                accent
            };
            div()
                .id(SharedString::from(format!("prompt-preset-{}", preset.label())))
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .cursor(CursorStyle::PointingHand)
                .bg(if active {
                    plate_bg
                } else {
                    recessed_bg(tokens)
                })
                .border_1()
                .border_color(if active {
                    tokens.border_strong
                } else {
                    tokens.border_subtle
                })
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .gap(px(6.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_settings(|s| s.prompt.apply_preset(preset), cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.5))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_a))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_b)),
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
                        .child(preset.label()),
                )
        }))
        .into_any_element();

    let presets_section = section_panel(
        "Presets",
        Some("14 curated prompt styles configuring colors, fill, shape, framing, and git format."),
        preset_mod.then(|| {
            inline_reset_button(
                "reset-prompt-preset",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.prompt.apply_preset(default_preset), cx);
                },
                cx,
            )
        }),
        preset_chips,
        tokens,
    );

    // ── 4. Style & Structure ──────────────────────────────────────────────
    let colors_mod = p.colors != dp.colors;
    let fill_mod = p.fill != dp.fill;
    let shape_mod = p.shape != dp.shape;
    let frame_mod = p.frame != dp.frame;
    let sep_mod = p.separators != dp.separators;
    let dir_mod = p.directory_style != dp.directory_style;
    let git_mod = p.git_style != dp.git_style;
    let clock_mod = p.clock_style != dp.clock_style;

    let color_scheme_row = div()
        .w_full()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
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
                        .child("Color scheme"),
                )
                .when(colors_mod, |el| {
                    el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(tokens.accent))
                })
                .when(colors_mod, |el| {
                    let def_col = dp.colors;
                    el.child(inline_reset_button(
                        "reset-prompt-colors",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.colors = def_col, cx);
                        },
                        cx,
                    ))
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(5.0))
                .children(PromptColorScheme::ALL.iter().copied().map(|scheme| {
                    let active = p.colors == scheme;
                    let (_, _, _, _, _, _, swatch) = prompt_preview_colors(scheme);
                    div()
                        .id(SharedString::from(format!("prompt-col-{}", scheme.label())))
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if active {
                            plate_bg
                        } else {
                            Hsla::transparent_black()
                        })
                        .border_1()
                        .border_color(if active {
                            tokens.border_strong
                        } else {
                            tokens.border_subtle
                        })
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(5.5))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(|s| s.prompt.colors = scheme, cx);
                        }))
                        .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(swatch))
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
                                .child(scheme.label()),
                        )
                })),
        )
        .into_any_element();

    let shape_chips = div()
        .max_w(px(410.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .children(PromptShape::ALL.iter().copied().map(|shape| {
            choice_chip(
                format!("prompt-shape-{}", shape.label()),
                shape.label(),
                p.shape == shape,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.prompt.shape = shape, cx);
                },
                cx,
            )
        }))
        .into_any_element();

    let git_chips = div()
        .max_w(px(380.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .children(PromptGitStyle::ALL.iter().copied().map(|git_style| {
            choice_chip(
                format!("prompt-git-{}", git_style.label()),
                git_style.label(),
                p.git_style == git_style,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.prompt.git_style = git_style, cx);
                },
                cx,
            )
        }))
        .into_any_element();

    let style_section = section_group(
        "Style & Structure",
        None::<&str>,
        None,
        vec![
            color_scheme_row,
            setting_row_ex(
                "Fill",
                Some("Render segments as filled powerline blocks or clean colored text."),
                fill_mod,
                fill_mod.then(|| {
                    let def_fill = dp.fill;
                    inline_reset_button(
                        "reset-prompt-fill",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.fill = def_fill, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "prompt-fill",
                    [
                        ("Blocks", p.fill == PromptFill::Blocks),
                        ("Text", p.fill == PromptFill::Text),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let fill = if idx == 0 {
                            PromptFill::Blocks
                        } else {
                            PromptFill::Text
                        };
                        this.mutate_settings(|s| s.prompt.fill = fill, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Shape",
                Some("Segment cap style when Fill is set to Blocks."),
                shape_mod,
                shape_mod.then(|| {
                    let def_shape = dp.shape;
                    inline_reset_button(
                        "reset-prompt-shape",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.shape = def_shape, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                shape_chips,
            ),
            setting_row_ex(
                "Frame",
                Some("Optional two-line box connectors joining info and input lines."),
                frame_mod,
                frame_mod.then(|| {
                    let def_frame = dp.frame;
                    inline_reset_button(
                        "reset-prompt-frame",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.frame = def_frame, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "prompt-frame",
                    [
                        ("None", p.frame == PromptFrame::None),
                        ("Rounded", p.frame == PromptFrame::Rounded),
                        ("Square", p.frame == PromptFrame::Square),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let frame = match idx {
                            0 => PromptFrame::None,
                            1 => PromptFrame::Rounded,
                            _ => PromptFrame::Square,
                        };
                        this.mutate_settings(|s| s.prompt.frame = frame, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Separators",
                Some("Delimiter placed between adjacent text segments."),
                sep_mod,
                sep_mod.then(|| {
                    let def_sep = dp.separators;
                    inline_reset_button(
                        "reset-prompt-sep",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.separators = def_sep, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "prompt-sep",
                    [
                        ("Space", p.separators == PromptSeparator::Space),
                        ("Words", p.separators == PromptSeparator::Words),
                        ("Dot", p.separators == PromptSeparator::Dot),
                        ("Bar", p.separators == PromptSeparator::Bar),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let sep = match idx {
                            0 => PromptSeparator::Space,
                            1 => PromptSeparator::Words,
                            2 => PromptSeparator::Dot,
                            _ => PromptSeparator::Bar,
                        };
                        this.mutate_settings(|s| s.prompt.separators = sep, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Directory style",
                None::<&str>,
                dir_mod,
                dir_mod.then(|| {
                    let def_dir = dp.directory_style;
                    inline_reset_button(
                        "reset-prompt-dir",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.directory_style = def_dir, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "prompt-dir",
                    [
                        ("Full path", p.directory_style == PromptDirectoryStyle::FullPath),
                        ("From repo", p.directory_style == PromptDirectoryStyle::FromRepo),
                        ("Last 3", p.directory_style == PromptDirectoryStyle::LastThree),
                        ("Folder", p.directory_style == PromptDirectoryStyle::LastOnly),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let ds = match idx {
                            0 => PromptDirectoryStyle::FullPath,
                            1 => PromptDirectoryStyle::FromRepo,
                            2 => PromptDirectoryStyle::LastThree,
                            _ => PromptDirectoryStyle::LastOnly,
                        };
                        this.mutate_settings(|s| s.prompt.directory_style = ds, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Git style",
                None::<&str>,
                git_mod,
                git_mod.then(|| {
                    let def_git = dp.git_style;
                    inline_reset_button(
                        "reset-prompt-git",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.git_style = def_git, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                git_chips,
            ),
            setting_row_ex(
                "Clock style",
                None::<&str>,
                clock_mod,
                clock_mod.then(|| {
                    let def_clock = dp.clock_style;
                    inline_reset_button(
                        "reset-prompt-clock",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.prompt.clock_style = def_clock, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "prompt-clock",
                    [
                        ("24h", p.clock_style == PromptClockStyle::Hour24),
                        (
                            "24h:ss",
                            p.clock_style == PromptClockStyle::Hour24WithSeconds,
                        ),
                        ("12h", p.clock_style == PromptClockStyle::Hour12),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let cs = match idx {
                            0 => PromptClockStyle::Hour24,
                            1 => PromptClockStyle::Hour24WithSeconds,
                            _ => PromptClockStyle::Hour12,
                        };
                        this.mutate_settings(|s| s.prompt.clock_style = cs, cx);
                    },
                    cx,
                ),
            ),
        ],
        tokens,
    );

    // ── 5. Segments ───────────────────────────────────────────────────────
    let segs_mod = p.left_segments != dp.left_segments || p.right_segments != dp.right_segments;
    let default_left = dp.left_segments.clone();
    let default_right = dp.right_segments.clone();

    let render_seg_group = |group_label: &'static str,
                            on_right: bool,
                            cx: &mut Context<ShellView>|
     -> AnyElement {
        let chips: Vec<AnyElement> = PromptSegment::ALL
            .iter()
            .copied()
            .filter(|&seg| is_right_default(seg) == on_right)
            .map(|seg| {
                let active = p.left_segments.contains(&seg) || p.right_segments.contains(&seg);
                choice_chip(
                    format!("prompt-seg-{}", seg.label()),
                    seg.label(),
                    active,
                    tokens,
                    move |this, _, cx| {
                        this.mutate_settings(|s| s.prompt.toggle_segment(seg, on_right), cx);
                    },
                    cx,
                )
            })
            .collect();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_faint)
                    .child(group_label),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .children(chips),
            )
            .into_any_element()
    };

    let left_group = render_seg_group("Left prompt", false, cx);
    let right_group = render_seg_group("Right prompt", true, cx);

    let segments_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_panel(
            "Segments",
            Some("Click any segment to toggle it on or off."),
            segs_mod.then(|| {
                inline_reset_button(
                    "reset-prompt-segments",
                    move |this, _, cx| {
                        let l = default_left.clone();
                        let r = default_right.clone();
                        this.mutate_settings(
                            |s| {
                                s.prompt.left_segments = l;
                                s.prompt.right_segments = r;
                            },
                            cx,
                        );
                    },
                    cx,
                )
            }),
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(left_group)
                .child(right_group)
                .into_any_element(),
            tokens,
        ))
        .child(section_footnote(
            "Prompt configuration syncs immediately to ~/.config/term-emu/prompt.env for zero-latency zsh reloads.",
            tokens,
        ))
        .into_any_element();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(preview_panel)
        .child(engine_section)
        .child(presets_section)
        .child(style_section)
        .child(segments_section)
        .into_any_element()
}
