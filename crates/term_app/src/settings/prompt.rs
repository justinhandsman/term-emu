//! Apple / Geist Editorial **Native Prompt Studio** settings page.
//!
//! Dedicated page for TermEmu's zero-fork pure-zsh prompt engine:
//! 1. **Live Preview** — realistic interactive preview matching `settings.prompt` with status indicator
//! 2. **Prompt Engine** — enable toggle, blank line, Nerd icons, custom glyph input + quick chips
//! 3. **Presets** — compact selectable grid of all 14 `PromptPreset::ALL`
//! 4. **Style & Structure** — palette, fill, shape, frame, separators, directory, git, and clock styles
//! 5. **Segments** — toggleable chips for all `PromptSegment::ALL`

use crate::settings::components::{
    choice_chip, choice_chip_disabled, dim_if, inline_reset_button, neutral_plate_bg, recessed_bg,
    section_footnote, section_group, section_panel, segmented_control_disabled, setting_row_ex,
    status_indicator,
};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, detected_nerd_font_fallbacks, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, div,
};
use term_core::prompt_render::prompt_scheme_palette;
use term_core::{
    AppSettings, PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill,
    PromptFrame, PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, PromptShape,
    TerminalPromptSettings,
};

const QUICK_GLYPHS: &[&str] = &["❯", "λ", "›", "$", "➜"];

#[inline]
fn rgb_u8((r, g, b): (u8, u8, u8)) -> Hsla {
    rgb_hex(((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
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

struct PreviewSegment {
    icon: Option<IconName>,
    text: String,
    bg: Hsla,
    fg: Hsla,
}

fn render_prompt_live_preview(settings: &AppSettings, tokens: &ThemeTokens) -> AnyElement {
    let p = &settings.prompt;
    let pal = prompt_scheme_palette(p.colors, Some(tokens.prompt_theme_accents()));
    let dir_bg = rgb_u8(pal.dir_bg);
    let dir_fg = rgb_u8(pal.dir_fg);
    let git_bg = rgb_u8(pal.git_bg);
    let git_fg = rgb_u8(pal.git_fg);
    let dur_bg = rgb_u8(pal.dur_bg);
    let dur_fg = rgb_u8(pal.dur_fg);
    let lang_bg = rgb_u8(pal.lang_bg);
    let lang_fg = rgb_u8(pal.lang_fg);
    let accent = rgb_u8(pal.accent_fg);
    let ok_fg = rgb_u8(pal.ok_fg);
    let muted_fg = rgb_u8(pal.muted_fg);
    let os_fg = rgb_u8(pal.os_fg);

    let is_blocks = p.fill == PromptFill::Blocks;
    let has_nerd_font = detected_nerd_font_fallbacks().is_some();

    let dir_label = match p.directory_style {
        PromptDirectoryStyle::FullPath => "~/Projects/term-emu",
        PromptDirectoryStyle::FromRepo => "term-emu/crates/term_app",
        PromptDirectoryStyle::LastThree => "Projects/term-emu",
        PromptDirectoryStyle::LastOnly => "term-emu",
    };
    let git_label = match p.git_style {
        PromptGitStyle::Counts => "main *2 +1",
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

    let render_seg = |seg: PromptSegment| -> PreviewSegment {
        match seg {
            PromptSegment::OsIcon => PreviewSegment {
                icon: None,
                text: if p.icons { "" } else { "mac" }.to_string(),
                bg: lang_bg,
                fg: if is_blocks { os_fg } else { os_fg },
            },
            PromptSegment::Directory => PreviewSegment {
                icon: p.icons.then_some(IconName::Folder),
                text: dir_label.to_string(),
                bg: dir_bg,
                fg: if is_blocks {
                    dir_fg
                } else {
                    text_mode_ink(dir_bg, dir_fg, tokens.term_bg)
                },
            },
            PromptSegment::Git => PreviewSegment {
                icon: p.icons.then_some(IconName::GitBranch),
                text: git_label.to_string(),
                bg: git_bg,
                fg: if is_blocks {
                    git_fg
                } else {
                    text_mode_ink(git_bg, git_fg, tokens.term_bg)
                },
            },
            PromptSegment::CommandDuration => PreviewSegment {
                icon: None,
                text: "1.4s".to_string(),
                bg: dur_bg,
                fg: if is_blocks {
                    dur_fg
                } else {
                    text_mode_ink(dur_bg, dur_fg, tokens.term_bg)
                },
            },
            PromptSegment::NodeVersion => PreviewSegment {
                icon: None,
                text: if p.icons { "⬢ v22" } else { "v22" }.to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { ok_fg },
            },
            PromptSegment::RustVersion => PreviewSegment {
                icon: None,
                text: "1.86".to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { accent },
            },
            PromptSegment::PythonVenv => PreviewSegment {
                icon: None,
                text: "venv".to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { accent },
            },
            PromptSegment::Context => PreviewSegment {
                icon: None,
                text: "justin".to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { muted_fg },
            },
            PromptSegment::ExitStatus => PreviewSegment {
                icon: None,
                text: "✓".to_string(),
                bg: lang_bg,
                fg: ok_fg,
            },
            PromptSegment::Clock => PreviewSegment {
                icon: p.icons.then_some(IconName::Clock),
                text: clock_label.to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { muted_fg },
            },
            PromptSegment::Host => PreviewSegment {
                icon: None,
                text: "macbook".to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { muted_fg },
            },
            PromptSegment::Shell => PreviewSegment {
                icon: p.icons.then_some(IconName::Terminal),
                text: "zsh".to_string(),
                bg: lang_bg,
                fg: if is_blocks { lang_fg } else { muted_fg },
            },
        }
    };

    let render_seg_content = |item: &PreviewSegment| -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .when_some(item.icon, |el, ic| {
                el.child(Icon::new(ic).size(px(10.5)).text_color(item.fg))
            })
            .child(item.text.clone())
            .into_any_element()
    };

    let build_row_segs = |segs: &[PromptSegment], is_right: bool| -> Vec<AnyElement> {
        let items: Vec<PreviewSegment> = segs.iter().copied().map(render_seg).collect();
        if items.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !is_blocks {
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(
                        div()
                            .text_color(muted_fg)
                            .child(sep_str)
                            .into_any_element(),
                    );
                }
                out.push(
                    div()
                        .text_color(item.fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child(render_seg_content(item))
                        .into_any_element(),
                );
            }
            return out;
        }

        let last_idx = items.len() - 1;
        match p.shape {
            PromptShape::Square => {
                for item in &items {
                    out.push(
                        div()
                            .px(px(6.5))
                            .py(px(1.5))
                            .bg(item.bg)
                            .text_color(item.fg)
                            .font_weight(FontWeight::MEDIUM)
                            .child(render_seg_content(item))
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Chips => {
                for item in &items {
                    out.push(
                        div()
                            .px(px(6.5))
                            .py(px(1.5))
                            .rounded(px(3.5))
                            .bg(item.bg)
                            .border_1()
                            .border_color(item.fg.opacity(0.18))
                            .text_color(item.fg)
                            .font_weight(FontWeight::MEDIUM)
                            .child(render_seg_content(item))
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Rounded => {
                for (idx, item) in items.iter().enumerate() {
                    let is_first = idx == 0;
                    let is_last = idx == last_idx;
                    out.push(
                        div()
                            .px(px(7.5))
                            .py(px(1.5))
                            .when(is_first, |d| d.rounded_l(px(7.0)))
                            .when(is_last, |d| d.rounded_r(px(7.0)))
                            .bg(item.bg)
                            .text_color(item.fg)
                            .font_weight(FontWeight::MEDIUM)
                            .child(render_seg_content(item))
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Pill => {
                for item in &items {
                    out.push(
                        div()
                            .px(px(8.5))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(item.bg)
                            .text_color(item.fg)
                            .font_weight(FontWeight::MEDIUM)
                            .child(render_seg_content(item))
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Arrow => {
                let tri_right = if p.icons && has_nerd_font {
                    "\u{E0B0}"
                } else {
                    "▸"
                };
                let tri_left = if p.icons && has_nerd_font {
                    "\u{E0B2}"
                } else {
                    "◂"
                };
                if is_right {
                    for (idx, item) in items.iter().enumerate() {
                        let cap_bg = if idx == 0 {
                            Hsla::transparent_black()
                        } else {
                            items[idx - 1].bg
                        };
                        out.push(
                            div()
                                .py(px(1.5))
                                .bg(cap_bg)
                                .text_color(item.bg)
                                .child(tri_left)
                                .into_any_element(),
                        );
                        out.push(
                            div()
                                .px(px(6.5))
                                .py(px(1.5))
                                .bg(item.bg)
                                .text_color(item.fg)
                                .font_weight(FontWeight::MEDIUM)
                                .child(render_seg_content(item))
                                .into_any_element(),
                        );
                    }
                } else {
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            let prev = &items[idx - 1];
                            out.push(
                                div()
                                    .py(px(1.5))
                                    .bg(item.bg)
                                    .text_color(prev.bg)
                                    .child(tri_right)
                                    .into_any_element(),
                            );
                        }
                        out.push(
                            div()
                                .px(px(6.5))
                                .py(px(1.5))
                                .bg(item.bg)
                                .text_color(item.fg)
                                .font_weight(FontWeight::MEDIUM)
                                .child(render_seg_content(item))
                                .into_any_element(),
                        );
                    }
                    out.push(
                        div()
                            .py(px(1.5))
                            .text_color(items[last_idx].bg)
                            .child(tri_right)
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Slanted => {
                let slash = if p.icons && has_nerd_font {
                    if is_right { "\u{E0BA}" } else { "\u{E0B8}" }
                } else {
                    "/"
                };
                if is_right {
                    for (idx, item) in items.iter().enumerate() {
                        let cap_bg = if idx == 0 {
                            Hsla::transparent_black()
                        } else {
                            items[idx - 1].bg
                        };
                        out.push(
                            div()
                                .py(px(1.5))
                                .bg(cap_bg)
                                .text_color(item.bg)
                                .font_weight(FontWeight::BOLD)
                                .child(slash)
                                .into_any_element(),
                        );
                        out.push(
                            div()
                                .px(px(6.5))
                                .py(px(1.5))
                                .bg(item.bg)
                                .text_color(item.fg)
                                .font_weight(FontWeight::MEDIUM)
                                .child(render_seg_content(item))
                                .into_any_element(),
                        );
                    }
                } else {
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            let prev = &items[idx - 1];
                            out.push(
                                div()
                                    .py(px(1.5))
                                    .bg(item.bg)
                                    .text_color(prev.bg)
                                    .font_weight(FontWeight::BOLD)
                                    .child(slash)
                                    .into_any_element(),
                            );
                        }
                        out.push(
                            div()
                                .px(px(6.5))
                                .py(px(1.5))
                                .bg(item.bg)
                                .text_color(item.fg)
                                .font_weight(FontWeight::MEDIUM)
                                .child(render_seg_content(item))
                                .into_any_element(),
                        );
                    }
                    out.push(
                        div()
                            .py(px(1.5))
                            .text_color(items[last_idx].bg)
                            .font_weight(FontWeight::BOLD)
                            .child(slash)
                            .into_any_element(),
                    );
                }
            }
            PromptShape::Fade => {
                out.push(
                    div()
                        .py(px(1.5))
                        .text_color(items[0].bg)
                        .child("░▒▓")
                        .into_any_element(),
                );
                for item in &items {
                    out.push(
                        div()
                            .px(px(6.5))
                            .py(px(1.5))
                            .bg(item.bg)
                            .text_color(item.fg)
                            .font_weight(FontWeight::MEDIUM)
                            .child(render_seg_content(item))
                            .into_any_element(),
                    );
                }
                out.push(
                    div()
                        .py(px(1.5))
                        .text_color(items[last_idx].bg)
                        .child("▓▒░")
                        .into_any_element(),
                );
            }
        }
        out
    };

    let block_gap: f32 = if !is_blocks {
        0.0
    } else {
        match p.shape {
            PromptShape::Chips => 4.0,
            PromptShape::Pill => 5.0,
            PromptShape::Square
            | PromptShape::Rounded
            | PromptShape::Arrow
            | PromptShape::Slanted
            | PromptShape::Fade => 0.0,
        }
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
                            .gap(px(if is_blocks { block_gap.max(4.0) } else { 5.0 }))
                            .child(div().text_color(accent).font_weight(FontWeight::BOLD).child(glyph.clone()))
                            .children(build_row_segs(&p.left_segments, false))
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
                            .gap(px(block_gap))
                            .children(build_row_segs(&p.right_segments, true)),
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
                                .gap(px(block_gap))
                                .when(!top_frame.is_empty(), |f| {
                                    f.child(div().text_color(rgb_u8(pal.leader_fg)).child(top_frame))
                                })
                                .children(build_row_segs(&p.left_segments, false)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(block_gap))
                                .children(build_row_segs(&p.right_segments, true)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(!bot_frame.is_empty(), |f| {
                        f.child(div().text_color(rgb_u8(pal.leader_fg)).child(bot_frame))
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
    let theme_accents = tokens.prompt_theme_accents();
    let is_p10k = p.preset == PromptPreset::P10kConfig;

    let preset_chips = div()
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(PromptPreset::ALL.iter().copied().map(|preset| {
            let active = p.preset == preset;
            let spec = preset.defaults();
            let spec_pal = prompt_scheme_palette(spec.colors, Some(theme_accents));
            let dot_a = if spec.fill == PromptFill::Blocks {
                rgb_u8(spec_pal.dir_bg)
            } else {
                rgb_u8(spec_pal.dir_fg)
            };
            let dot_b = if spec.fill == PromptFill::Blocks {
                rgb_u8(spec_pal.git_bg)
            } else {
                rgb_u8(spec_pal.accent_fg)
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
                .when(colors_mod && !is_p10k, |el| {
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
                    let swatch = rgb_u8(
                        prompt_scheme_palette(scheme, Some(theme_accents)).accent_fg,
                    );
                    div()
                        .id(SharedString::from(format!("prompt-col-{}", scheme.label())))
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .cursor(if is_p10k {
                            CursorStyle::Arrow
                        } else {
                            CursorStyle::PointingHand
                        })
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
                        .when(!active && !is_p10k, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .gap(px(5.5))
                        .when(!is_p10k, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.mutate_settings(|s| s.prompt.colors = scheme, cx);
                            }))
                        })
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

    let shape_dimmed = is_p10k || p.fill == PromptFill::Text;
    let sep_dimmed = is_p10k || p.fill == PromptFill::Blocks;

    let shape_chips = div()
        .max_w(px(410.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .children(PromptShape::ALL.iter().copied().map(|shape| {
            choice_chip_disabled(
                format!("prompt-shape-{}", shape.label()),
                shape.label(),
                p.shape == shape,
                shape_dimmed,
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
            choice_chip_disabled(
                format!("prompt-git-{}", git_style.label()),
                git_style.label(),
                p.git_style == git_style,
                is_p10k,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.prompt.git_style = git_style, cx);
                },
                cx,
            )
        }))
        .into_any_element();

    let style_section = dim_if(
        is_p10k,
        section_group(
            "Style & Structure",
            is_p10k.then_some("Inactive while Powerlevel10k (~/.p10k.zsh) preset is selected."),
            None,
            vec![
                color_scheme_row,
                setting_row_ex(
                    "Fill",
                    Some("Render segments as filled powerline blocks or clean colored text."),
                    fill_mod,
                    (fill_mod && !is_p10k).then(|| {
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
                    segmented_control_disabled(
                        "prompt-fill",
                        [
                            ("Blocks", p.fill == PromptFill::Blocks),
                            ("Text", p.fill == PromptFill::Text),
                        ],
                        is_p10k,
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
                dim_if(
                    !is_p10k && p.fill == PromptFill::Text,
                    setting_row_ex(
                        "Shape",
                        Some("Segment cap style when Fill is set to Blocks."),
                        shape_mod && !shape_dimmed,
                        (shape_mod && !shape_dimmed).then(|| {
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
                ),
                setting_row_ex(
                    "Frame",
                    Some("Optional two-line box connectors joining info and input lines."),
                    frame_mod,
                    (frame_mod && !is_p10k).then(|| {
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
                    segmented_control_disabled(
                        "prompt-frame",
                        [
                            ("None", p.frame == PromptFrame::None),
                            ("Rounded", p.frame == PromptFrame::Rounded),
                            ("Square", p.frame == PromptFrame::Square),
                        ],
                        is_p10k,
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
                dim_if(
                    !is_p10k && p.fill == PromptFill::Blocks,
                    setting_row_ex(
                        "Separators",
                        Some("Delimiter placed between adjacent text segments (Fill = Text)."),
                        sep_mod && !sep_dimmed,
                        (sep_mod && !sep_dimmed).then(|| {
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
                        segmented_control_disabled(
                            "prompt-sep",
                            [
                                ("Space", p.separators == PromptSeparator::Space),
                                ("Words", p.separators == PromptSeparator::Words),
                                ("Dot", p.separators == PromptSeparator::Dot),
                                ("Bar", p.separators == PromptSeparator::Bar),
                            ],
                            sep_dimmed,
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
                ),
                setting_row_ex(
                    "Directory style",
                    None::<&str>,
                    dir_mod,
                    (dir_mod && !is_p10k).then(|| {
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
                    segmented_control_disabled(
                        "prompt-dir",
                        [
                            ("Full path", p.directory_style == PromptDirectoryStyle::FullPath),
                            ("From repo", p.directory_style == PromptDirectoryStyle::FromRepo),
                            ("Last 3", p.directory_style == PromptDirectoryStyle::LastThree),
                            ("Folder", p.directory_style == PromptDirectoryStyle::LastOnly),
                        ],
                        is_p10k,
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
                    (git_mod && !is_p10k).then(|| {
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
                    (clock_mod && !is_p10k).then(|| {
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
                    segmented_control_disabled(
                        "prompt-clock",
                        [
                            ("24h", p.clock_style == PromptClockStyle::Hour24),
                            (
                                "24h:ss",
                                p.clock_style == PromptClockStyle::Hour24WithSeconds,
                            ),
                            ("12h", p.clock_style == PromptClockStyle::Hour12),
                        ],
                        is_p10k,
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
        ),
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
                choice_chip_disabled(
                    format!("prompt-seg-{}", seg.label()),
                    seg.label(),
                    active,
                    is_p10k,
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
        .child(dim_if(
            is_p10k,
            section_panel(
                "Segments",
                Some(if is_p10k {
                    "Inactive while Powerlevel10k (~/.p10k.zsh) preset is selected."
                } else {
                    "Click any segment to toggle it on or off."
                }),
                (segs_mod && !is_p10k).then(|| {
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
            ),
        ))
        .child(section_footnote(
            "Prompt configuration syncs immediately to ~/.config/term-emu/native-prompt.zsh with live zero-fork reload in open shells.",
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
