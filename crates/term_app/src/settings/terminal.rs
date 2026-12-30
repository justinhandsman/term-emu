//! Apple / Geist Editorial **Terminal** settings page.
//!
//! Organized into 4 focused hairline-separated sections:
//! 1. **Typography** — Font family input + curated mono chips, font size, line height, bold bright
//! 2. **Cursor, Input & Links** — Cursor shape & blink, Option/Alt, clipboard & paste, word boundaries, ⌘-click links
//! 3. **Scrolling & History** — Scroll speed, scrollbar visibility, scroll-on-input, scrollback buffer
//! 4. **Shell & Lifecycle** — Default shell, startup directory with Browse, bell behavior, exit & close policy

use crate::settings::components::{
    choice_chip, dim_if, inline_reset_button, neutral_plate_bg, section_footnote, section_group,
    segmented_control, setting_row_ex, setting_slider_row,
};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, px, resolve_mono_font_family};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
};
use term_core::{
    AppSettings, BellBehavior, CloseOnExit, CursorStyleSetting, DEFAULT_SEMANTIC_ESCAPE_CHARS,
    PointerShape, ScrollbarVisibility,
};

const CURATED_MONO_FONTS: &[&str] = &[
    "Geist Mono",
    "JetBrains Mono",
    "SF Mono",
    "Menlo",
    "Fira Code",
    "Cascadia Code",
    "MesloLGS NF",
    "Iosevka",
];

const SCROLLBACK_PRESETS: &[(&str, usize)] = &[
    ("2,000", 2_000),
    ("5,000", 5_000),
    ("10,000", 10_000),
    ("25,000", 25_000),
    ("50,000", 50_000),
];

fn approx_ne(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() > eps
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let c = &shell.settings_controls;
    let active_font = settings.font_family.as_str();

    // ── 1. Typography ─────────────────────────────────────────────────────
    let font_mod = !settings
        .font_family
        .eq_ignore_ascii_case(&defaults.font_family);
    let size_mod = approx_ne(settings.font_size, defaults.font_size, 0.05);
    let lh_mod = approx_ne(
        settings.line_height_multiplier,
        defaults.line_height_multiplier,
        0.005,
    );
    let ligatures_mod = settings.font_ligatures != defaults.font_ligatures;
    let bold_mod = settings.bold_is_bright != defaults.bold_is_bright;
    let hover_bg = tokens.hover_bg;
    let plate_bg = neutral_plate_bg(tokens);

    let default_font_family = defaults.font_family.clone();
    let font_family_block = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .pb(px(6.0))
        .child(setting_row_ex(
            "Font family",
            Some("Enter any installed macOS monospace family or pick a curated font below."),
            font_mod,
            font_mod.then(|| {
                let def_font = default_font_family.clone();
                inline_reset_button(
                    "reset-font-family",
                    move |this, window, cx| {
                        let target = def_font.clone();
                        this.mutate_settings(|s| s.font_family = target, cx);
                        let next = cx.global::<AppThemeState>().settings.clone();
                        this.settings_controls.sync_from_settings(&next, window, cx);
                    },
                    cx,
                )
            }),
            tokens,
            div()
                .w(px(220.0))
                .child(Input::new(&c.font_family_input).small())
                .into_any_element(),
        ))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .children(CURATED_MONO_FONTS.iter().map(|&fam| {
                    let active = active_font.eq_ignore_ascii_case(fam);
                    let border_col = if active {
                        tokens.border_strong
                    } else {
                        tokens.border_subtle
                    };
                    div()
                        .id(SharedString::from(format!("term-font-{fam}")))
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if active {
                            plate_bg
                        } else {
                            Hsla::transparent_black()
                        })
                        .border_1()
                        .border_color(border_col)
                        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .font_family(resolve_mono_font_family(fam))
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
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.mutate_settings(|s| s.font_family = fam.to_string(), cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        }))
                        .child(fam)
                })),
        )
        .into_any_element();

    let typography_section = section_group(
        "Typography",
        None::<&str>,
        None,
        vec![
            font_family_block,
            setting_slider_row(
                "Font size",
                Some("Terminal grid font size (9–26 pt)."),
                format!("{:.1} pt", settings.font_size),
                &c.font_size,
                size_mod,
                size_mod.then(|| {
                    inline_reset_button(
                        "reset-font-size",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.font_size = defaults.font_size, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                false,
                tokens,
            ),
            setting_slider_row(
                "Line height",
                Some("Vertical row spacing multiplier (1.05–1.70×)."),
                format!("{:.2}×", settings.line_height_multiplier),
                &c.line_height,
                lh_mod,
                lh_mod.then(|| {
                    inline_reset_button(
                        "reset-line-height",
                        move |this, window, cx| {
                            this.mutate_settings(
                                |s| s.line_height_multiplier = defaults.line_height_multiplier,
                                cx,
                            );
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                false,
                tokens,
            ),
            setting_row_ex(
                "Programming ligatures",
                Some("Enable contextual operator ligatures (->, !=, ===) when supported by the font."),
                ligatures_mod,
                ligatures_mod.then(|| {
                    inline_reset_button(
                        "reset-font-ligatures",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.font_ligatures = defaults.font_ligatures, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-font-ligatures")
                    .checked(settings.font_ligatures)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.font_ligatures = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Bold uses bright colors",
                Some("Map ANSI bold text onto the bright 8–15 palette variants."),
                bold_mod,
                bold_mod.then(|| {
                    inline_reset_button(
                        "reset-bold-bright",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.bold_is_bright = defaults.bold_is_bright, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-bold-bright")
                    .checked(settings.bold_is_bright)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.bold_is_bright = v, cx);
                    }))
                    .into_any_element(),
            ),
        ],
        tokens,
    );

    // ── 2. Cursor, Input & Links ──────────────────────────────────────────
    let cursor_mod = settings.cursor_shape != defaults.cursor_shape;
    let blink_mod = settings.cursor_blink != defaults.cursor_blink;
    let smooth_blink_mod = settings.cursor_smooth_blink != defaults.cursor_smooth_blink;
    let glide_mod = settings.cursor_glide != defaults.cursor_glide;
    let lock_cursor_mod = settings.cursor_programs_lock != defaults.cursor_programs_lock;
    let pointer_mod = settings.pointer_shape != defaults.pointer_shape;
    let opt_alt_mod = settings.option_as_meta != defaults.option_as_meta;
    let copy_sel_mod = settings.copy_on_select != defaults.copy_on_select;
    let trim_mod = settings.trim_trailing_whitespace != defaults.trim_trailing_whitespace;
    let paste_mod = settings.confirm_multiline_paste != defaults.confirm_multiline_paste;
    let sem_mod = settings.semantic_escape_chars != DEFAULT_SEMANTIC_ESCAPE_CHARS;

    let cursor_input_section = section_group(
        "Cursor, Input & Links",
        Some("Hold ⌘ over any URL or file:line path in terminal output to preview and click to open."),
        None,
        vec![
            setting_row_ex(
                "Cursor shape",
                None::<&str>,
                cursor_mod,
                cursor_mod.then(|| {
                    inline_reset_button(
                        "reset-cursor-shape",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.cursor_shape = defaults.cursor_shape, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "term-cursor-shape",
                    [
                        ("Block", settings.cursor_shape == CursorStyleSetting::Block),
                        ("Soft", settings.cursor_shape == CursorStyleSetting::SoftBlock),
                        ("Beam", settings.cursor_shape == CursorStyleSetting::Beam),
                        (
                            "Underline",
                            settings.cursor_shape == CursorStyleSetting::Underline,
                        ),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let shape = match idx {
                            0 => CursorStyleSetting::Block,
                            1 => CursorStyleSetting::SoftBlock,
                            2 => CursorStyleSetting::Beam,
                            _ => CursorStyleSetting::Underline,
                        };
                        this.mutate_settings(|s| s.cursor_shape = shape, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Blink cursor",
                Some("Gentle 530ms blink when focused; automatically pauses after 10s idle."),
                blink_mod,
                blink_mod.then(|| {
                    inline_reset_button(
                        "reset-cursor-blink",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.cursor_blink = defaults.cursor_blink, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-cursor-blink")
                    .checked(settings.cursor_blink)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.cursor_blink = v, cx);
                    }))
                    .into_any_element(),
            ),
            dim_if(
                !settings.cursor_blink,
                setting_row_ex(
                    "Smooth fade blink",
                    Some("Fade cursor opacity smoothly instead of hard on/off stepping."),
                    settings.cursor_blink && smooth_blink_mod,
                    (settings.cursor_blink && smooth_blink_mod).then(|| {
                        inline_reset_button(
                            "reset-cursor-smooth-blink",
                            move |this, _, cx| {
                                this.mutate_settings(
                                    |s| s.cursor_smooth_blink = defaults.cursor_smooth_blink,
                                    cx,
                                );
                            },
                            cx,
                        )
                    }),
                    tokens,
                    Switch::new("toggle-cursor-smooth-blink")
                        .checked(settings.cursor_smooth_blink)
                        .disabled(!settings.cursor_blink)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.cursor_smooth_blink = v, cx);
                        }))
                        .into_any_element(),
                ),
            ),
            setting_row_ex(
                "Cursor glide",
                Some("Smoothly animate cursor travel between cells while typing and navigating."),
                glide_mod,
                glide_mod.then(|| {
                    inline_reset_button(
                        "reset-cursor-glide",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.cursor_glide = defaults.cursor_glide, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-cursor-glide")
                    .checked(settings.cursor_glide)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.cursor_glide = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Lock cursor shape",
                Some("Block TUI applications and shells from overriding cursor shape via DECSCUSR."),
                lock_cursor_mod,
                lock_cursor_mod.then(|| {
                    inline_reset_button(
                        "reset-cursor-programs-lock",
                        move |this, _, cx| {
                            this.mutate_settings(
                                |s| s.cursor_programs_lock = defaults.cursor_programs_lock,
                                cx,
                            );
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-cursor-programs-lock")
                    .checked(settings.cursor_programs_lock)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.cursor_programs_lock = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Mouse pointer",
                Some("Cursor icon shown when hovering over terminal grids."),
                pointer_mod,
                pointer_mod.then(|| {
                    inline_reset_button(
                        "reset-pointer-shape",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.pointer_shape = defaults.pointer_shape, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "term-pointer-shape",
                    [
                        ("I-Beam", settings.pointer_shape == PointerShape::IBeam),
                        ("Arrow", settings.pointer_shape == PointerShape::Arrow),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let shape = if idx == 0 {
                            PointerShape::IBeam
                        } else {
                            PointerShape::Arrow
                        };
                        this.mutate_settings(|s| s.pointer_shape = shape, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Option as Alt",
                Some("Send Escape prefix sequences when holding Option."),
                opt_alt_mod,
                opt_alt_mod.then(|| {
                    inline_reset_button(
                        "reset-option-alt",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.option_as_meta = defaults.option_as_meta, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-option-meta")
                    .checked(settings.option_as_meta)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.option_as_meta = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Copy on select",
                Some("Automatically copy highlighted text to the system clipboard."),
                copy_sel_mod,
                copy_sel_mod.then(|| {
                    inline_reset_button(
                        "reset-copy-on-select",
                        move |this, _, cx| {
                            this.mutate_settings(
                                |s| s.copy_on_select = defaults.copy_on_select,
                                cx,
                            );
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-copy-on-select")
                    .checked(settings.copy_on_select)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.copy_on_select = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Trim trailing spaces on copy",
                Some("Strip trailing whitespace at the end of each copied terminal line."),
                trim_mod,
                trim_mod.then(|| {
                    inline_reset_button(
                        "reset-trim-copy",
                        move |this, _, cx| {
                            this.mutate_settings(
                                |s| s.trim_trailing_whitespace = defaults.trim_trailing_whitespace,
                                cx,
                            );
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-trim-copy")
                    .checked(settings.trim_trailing_whitespace)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.trim_trailing_whitespace = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Confirm multi-line paste",
                Some("Show a quick preview bar before pasting multi-line commands into a shell."),
                paste_mod,
                paste_mod.then(|| {
                    inline_reset_button(
                        "reset-confirm-paste",
                        move |this, _, cx| {
                            this.mutate_settings(
                                |s| s.confirm_multiline_paste = defaults.confirm_multiline_paste,
                                cx,
                            );
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-confirm-paste")
                    .checked(settings.confirm_multiline_paste)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.confirm_multiline_paste = v, cx);
                    }))
                    .into_any_element(),
            ),
            setting_row_ex(
                "Semantic word characters",
                Some("Boundary characters that stop double-click word selection."),
                sem_mod,
                sem_mod.then(|| {
                    inline_reset_button(
                        "reset-semantic-chars",
                        |this, window, cx| {
                            this.mutate_settings(
                                |s| {
                                    s.semantic_escape_chars =
                                        DEFAULT_SEMANTIC_ESCAPE_CHARS.to_string()
                                },
                                cx,
                            );
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                div()
                    .w(px(220.0))
                    .child(Input::new(&c.semantic_chars_input).small())
                    .into_any_element(),
            ),
        ],
        tokens,
    );

    // ── 3. Scrolling & History ────────────────────────────────────────────
    let speed_mod = settings.scroll_speed_percent != defaults.scroll_speed_percent;
    let bar_mod = settings.scrollbar_visibility != defaults.scrollbar_visibility;
    let scroll_input_mod = settings.scroll_to_bottom_on_input != defaults.scroll_to_bottom_on_input;
    let scrollback_mod = settings.scrollback_lines != defaults.scrollback_lines;

    let scrollback_chips = div()
        .max_w(px(360.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .children(SCROLLBACK_PRESETS.iter().map(|&(label, lines)| {
            choice_chip(
                format!("term-scrollback-{lines}"),
                label,
                settings.scrollback_lines == lines,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.scrollback_lines = lines, cx);
                },
                cx,
            )
        }))
        .into_any_element();

    let scrolling_section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_group(
            "Scrolling & History",
            None::<&str>,
            None,
            vec![
                setting_slider_row(
                    "Scroll speed",
                    Some("Wheel and trackpad scrolling multiplier (50–250%)."),
                    format!("{}%", settings.scroll_speed_percent),
                    &c.scroll_speed,
                    speed_mod,
                    speed_mod.then(|| {
                        inline_reset_button(
                            "reset-scroll-speed",
                            move |this, window, cx| {
                                this.mutate_settings(
                                    |s| s.scroll_speed_percent = defaults.scroll_speed_percent,
                                    cx,
                                );
                                let next = cx.global::<AppThemeState>().settings.clone();
                                this.settings_controls.sync_from_settings(&next, window, cx);
                            },
                            cx,
                        )
                    }),
                    false,
                    tokens,
                ),
                setting_row_ex(
                    "Scrollbar visibility",
                    Some("Draggable overlay scrollbar along the right edge of each pane."),
                    bar_mod,
                    bar_mod.then(|| {
                        inline_reset_button(
                            "reset-scrollbar-vis",
                            move |this, _, cx| {
                                this.mutate_settings(
                                    |s| s.scrollbar_visibility = defaults.scrollbar_visibility,
                                    cx,
                                );
                            },
                            cx,
                        )
                    }),
                    tokens,
                    segmented_control(
                        "term-scrollbar-vis",
                        [
                            (
                                "Automatic",
                                settings.scrollbar_visibility == ScrollbarVisibility::Automatic,
                            ),
                            (
                                "Always",
                                settings.scrollbar_visibility == ScrollbarVisibility::Always,
                            ),
                            (
                                "Never",
                                settings.scrollbar_visibility == ScrollbarVisibility::Never,
                            ),
                        ],
                        tokens,
                        |idx, this, _, cx| {
                            let vis = match idx {
                                0 => ScrollbarVisibility::Automatic,
                                1 => ScrollbarVisibility::Always,
                                _ => ScrollbarVisibility::Never,
                            };
                            this.mutate_settings(|s| s.scrollbar_visibility = vis, cx);
                        },
                        cx,
                    ),
                ),
                setting_row_ex(
                    "Scrollback buffer",
                    Some("Live in-memory lines retained per terminal pane."),
                    scrollback_mod,
                    scrollback_mod.then(|| {
                        inline_reset_button(
                            "reset-scrollback",
                            move |this, _, cx| {
                                this.mutate_settings(
                                    |s| s.scrollback_lines = defaults.scrollback_lines,
                                    cx,
                                );
                            },
                            cx,
                        )
                    }),
                    tokens,
                    scrollback_chips,
                ),
                setting_row_ex(
                    "Scroll to bottom on input",
                    Some("Jump back to the active prompt immediately when typing."),
                    scroll_input_mod,
                    scroll_input_mod.then(|| {
                        inline_reset_button(
                            "reset-scroll-input",
                            move |this, _, cx| {
                                this.mutate_settings(
                                    |s| {
                                        s.scroll_to_bottom_on_input =
                                            defaults.scroll_to_bottom_on_input
                                    },
                                    cx,
                                );
                            },
                            cx,
                        )
                    }),
                    tokens,
                    Switch::new("toggle-scroll-input")
                        .checked(settings.scroll_to_bottom_on_input)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let v = *checked;
                            this.mutate_settings(|s| s.scroll_to_bottom_on_input = v, cx);
                        }))
                        .into_any_element(),
                ),
            ],
            tokens,
        ))
        .child(section_footnote(
            "Lines beyond the live scrollback cap spill automatically into a compressed paged overflow archive.",
            tokens,
        ))
        .into_any_element();

    // ── 4. Shell & Lifecycle ──────────────────────────────────────────────
    let shell_mod = settings.default_shell != defaults.default_shell;
    let dir_mod = settings.startup_directory != defaults.startup_directory;
    let bell_mod = settings.bell_behavior != defaults.bell_behavior;
    let exit_mod = settings.close_on_exit != defaults.close_on_exit;
    let close_mod = settings.confirm_close_running != defaults.confirm_close_running;

    let shell_lifecycle_section = section_group(
        "Shell & Lifecycle",
        None::<&str>,
        None,
        vec![
            setting_row_ex(
                "Default shell",
                Some("Leave blank to use $SHELL (e.g. /bin/zsh or /opt/homebrew/bin/fish)."),
                shell_mod,
                shell_mod.then(|| {
                    inline_reset_button(
                        "reset-default-shell",
                        |this, window, cx| {
                            this.mutate_settings(|s| s.default_shell = None, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                div()
                    .w(px(220.0))
                    .child(Input::new(&c.default_shell_input).small())
                    .into_any_element(),
            ),
            setting_row_ex(
                "Startup directory",
                Some("Default working directory for new launches (supports ~)."),
                dir_mod,
                dir_mod.then(|| {
                    inline_reset_button(
                        "reset-startup-dir",
                        |this, window, cx| {
                            this.mutate_settings(|s| s.startup_directory.clear(), cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w(px(180.0))
                            .child(Input::new(&c.startup_dir_input).small()),
                    )
                    .child(
                        Button::new("term-browse-startup-dir")
                            .ghost()
                            .xsmall()
                            .icon(IconName::FolderOpen)
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.prompt_browse_startup_directory(window, cx);
                            })),
                    )
                    .into_any_element(),
            ),
            setting_row_ex(
                "Bell behavior",
                Some("How terminal BEL alerts appear across active and background panes."),
                bell_mod,
                bell_mod.then(|| {
                    inline_reset_button(
                        "reset-bell-behavior",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.bell_behavior = defaults.bell_behavior, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "term-bell-behavior",
                    [
                        ("Flash", settings.bell_behavior == BellBehavior::VisualFlash),
                        ("Badge", settings.bell_behavior == BellBehavior::BadgeOnly),
                        ("Silent", settings.bell_behavior == BellBehavior::Silent),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let bell = match idx {
                            0 => BellBehavior::VisualFlash,
                            1 => BellBehavior::BadgeOnly,
                            _ => BellBehavior::Silent,
                        };
                        this.mutate_settings(|s| s.bell_behavior = bell, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "On shell exit",
                Some("Decide whether panes close automatically when their shell exits."),
                exit_mod,
                exit_mod.then(|| {
                    inline_reset_button(
                        "reset-close-on-exit",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.close_on_exit = defaults.close_on_exit, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "term-close-on-exit",
                    [
                        ("Clean", settings.close_on_exit == CloseOnExit::CloseIfClean),
                        ("Always", settings.close_on_exit == CloseOnExit::AlwaysClose),
                        ("Keep open", settings.close_on_exit == CloseOnExit::KeepOpen),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let mode = match idx {
                            0 => CloseOnExit::CloseIfClean,
                            1 => CloseOnExit::AlwaysClose,
                            _ => CloseOnExit::KeepOpen,
                        };
                        this.mutate_settings(|s| s.close_on_exit = mode, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Confirm before closing active pane",
                Some("Require a second ⌘W press within 3 seconds when a pane has active input."),
                close_mod,
                close_mod.then(|| {
                    inline_reset_button(
                        "reset-confirm-close",
                        move |this, _, cx| {
                            this.mutate_settings(
                                |s| s.confirm_close_running = defaults.confirm_close_running,
                                cx,
                            );
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-confirm-close")
                    .checked(settings.confirm_close_running)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.confirm_close_running = v, cx);
                    }))
                    .into_any_element(),
            ),
        ],
        tokens,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(typography_section)
        .child(cursor_input_section)
        .child(scrolling_section)
        .child(shell_lifecycle_section)
        .into_any_element()
}
