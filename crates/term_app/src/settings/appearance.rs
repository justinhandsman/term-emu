//! Apple / Geist Editorial **Appearance** settings page.
//!
//! Layout hierarchy (quick controls first, heavy galleries collapsible):
//! 1. **Theme & Window** — Appearance Mode (Dark/Light/System), Window Material, Accent Color swatches, UI Density, Interface Scale
//! 2. **Workspace Layout** — 5 layout modes with crisp mini-wireframes + conditional Rail side, width, and collapse toggle
//! 3. **Color Schemes** (collapsible, open by default) — Follow OMP theme, Import/Reload custom themes, hover live preview, 3-column swatch grid
//! 4. **Design Presets** (collapsible, collapsed by default) — compact 2-column preset cards computed dynamically from live settings
//! 5. **Surface & Geometry** — flat hairline-separated slider & toggle rows (zero nested slider tiles)
//! 6. **Background Image** — wallpaper picker, fit mode, opacity, and readability scrim
//! 7. **Color Calibration** (collapsible, collapsed by default) — 6 hairline-separated sliders + Reset

use crate::settings::ThemeFilter;
use crate::settings::components::{
    choice_chip, collapsible_section, dim_if, inline_reset_button, neutral_plate_bg, recessed_bg,
    row_hairline, section_group, segmented_control, segmented_control_disabled, setting_row_ex,
    setting_slider_row,
};
use crate::shell::ShellView;
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, DesignSchema, DynamicThemePack, ThemeSource, ThemeTokens,
    active_design_schema_id, all_available_themes, design_schema_by_id, mix_hsla, px,
    resolve_effective_theme_pack, rgb_hex, theme_pack_by_id,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
};
use std::path::Path;
use term_core::{
    AccentPreset, AppSettings, AppearanceMode, BackgroundFit, ColorAdjustments, LayoutMode,
    RailSide, UiDensity, WindowMaterial,
};

fn approx_ne(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() > eps
}

fn render_layout_wireframe(
    layout: LayoutMode,
    rail_side: RailSide,
    bg: Hsla,
    chrome: Hsla,
    accent: Hsla,
    border: Hsla,
    w: f32,
    h: f32,
) -> AnyElement {
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(px(5.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .p(px(3.5))
        .child(match layout {
            LayoutMode::Rail if rail_side == RailSide::Right => div()
                .size_full()
                .flex()
                .gap(px(2.5))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.45)))
                .child(div().w(px(w * 0.24)).h_full().rounded(px(2.0)).bg(chrome)),
            LayoutMode::Rail => div()
                .size_full()
                .flex()
                .gap(px(2.5))
                .child(div().w(px(w * 0.24)).h_full().rounded(px(2.0)).bg(chrome))
                .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.45))),
            LayoutMode::Float => div()
                .size_full()
                .relative()
                .rounded(px(2.0))
                .bg(chrome.opacity(0.42))
                .child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .w(px(w * 0.44))
                                .h(px(4.5))
                                .rounded_full()
                                .bg(accent.opacity(0.82)),
                        ),
                ),
            LayoutMode::Studio => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(div().w_full().h(px(5.0)).rounded(px(1.5)).bg(chrome))
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .flex()
                        .gap(px(2.5))
                        .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.48)))
                        .child(div().flex_1().h_full().rounded(px(2.0)).bg(chrome.opacity(0.32))),
                ),
            LayoutMode::Dock => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(div().w_full().flex_1().rounded(px(2.0)).bg(chrome.opacity(0.42)))
                .child(
                    div()
                        .w_full()
                        .h(px(6.0))
                        .rounded(px(2.0))
                        .bg(accent.opacity(0.68)),
                ),
            LayoutMode::Focus => div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().w_full().flex_1().rounded(px(2.0)).bg(chrome.opacity(0.40)))
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded(px(1.0))
                        .bg(chrome)
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .px(px(2.0))
                        .child(div().w(px(9.0)).h(px(2.0)).rounded_full().bg(accent.opacity(0.85)))
                        .child(div().w(px(7.0)).h(px(2.0)).rounded_full().bg(chrome)),
                ),
        })
        .into_any_element()
}

fn render_theme_swatch_card(
    pack: &DynamicThemePack,
    active: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let bg = rgb_hex(pack.term_bg);
    let fg = rgb_hex(pack.term_fg);
    let accent = rgb_hex(pack.accent_rgb);
    let is_dark = pack.appearance.is_dark(tokens.is_dark);
    let strip_border = if is_dark {
        Hsla::white().opacity(0.10)
    } else {
        Hsla::black().opacity(0.10)
    };
    let source_pill: Option<&'static str> = match pack.source {
        ThemeSource::BuiltIn => None,
        ThemeSource::Omp => Some("OMP"),
        ThemeSource::CustomJson | ThemeSource::Imported => Some("Custom"),
    };
    let id_hover = pack.id.clone();
    let id_click = pack.id.clone();

    div()
        .id(SharedString::from(format!("theme-card-{}", pack.id)))
        .flex_1()
        .min_w_0()
        .p(px(8.0))
        .rounded(px(8.0))
        .cursor(CursorStyle::PointingHand)
        .border_1()
        .border_color(if active {
            tokens.border_strong
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            active_bg
        } else {
            recessed_bg(tokens)
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .flex_col()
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
        // Compact terminal palette preview strip
        .child(
            div()
                .w_full()
                .h(px(36.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .bg(bg)
                .border_1()
                .border_color(strip_border)
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.5))
                                .children([1, 2, 3, 4, 5, 6].into_iter().map(|idx| {
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .rounded_full()
                                        .bg(rgb_hex(pack.ansi[idx]))
                                })),
                        )
                        .child(
                            div()
                                .w(px(5.0))
                                .h(px(8.0))
                                .rounded(px(1.0))
                                .bg(rgb_hex(pack.cursor_rgb)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(8.5))
                        .line_height(px(10.0))
                        .overflow_hidden()
                        .child(div().text_color(rgb_hex(pack.ansi[2])).child("❯"))
                        .child(div().text_color(rgb_hex(pack.ansi[4])).child("~/app"))
                        .child(div().text_color(fg).truncate().child("main")),
                ),
        )
        // Theme name + optional source pill + check + subtitle
        .child(
            div()
                .px(px(1.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .flex_none()
                                        .bg(accent),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .font_weight(if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(tokens.text)
                                        .child(pack.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when_some(source_pill, |el, tag| {
                                    el.child(
                                        div()
                                            .px(px(4.5))
                                            .py(px(0.5))
                                            .rounded(px(4.0))
                                            .bg(recessed_bg(tokens))
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(8.5))
                                            .text_color(tokens.text_faint)
                                            .child(tag),
                                    )
                                })
                                .when(active, |el| {
                                    el.child(
                                        Icon::new(IconName::Check)
                                            .size(px(12.0))
                                            .text_color(tokens.accent),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.0))
                        .text_color(tokens.text_muted)
                        .child(pack.subtitle.clone()),
                ),
        )
        .into_any_element()
}

fn render_design_preset_card(
    schema: &'static DesignSchema,
    active: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let pack = theme_pack_by_id(schema.theme_id);
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let is_dark = schema.appearance.is_dark(tokens.is_dark);
    let term_bg = rgb_hex(pack.term_bg);
    let accent = rgb_hex(pack.accent_rgb());
    let chrome = if is_dark {
        mix_hsla(term_bg, Hsla::white(), 0.22)
    } else {
        mix_hsla(term_bg, Hsla::black(), 0.16)
    };
    let wire_border = if is_dark {
        Hsla::white().opacity(0.14)
    } else {
        Hsla::black().opacity(0.14)
    };

    div()
        .id(SharedString::from(format!("preset-card-{}", schema.id)))
        .flex_1()
        .min_w_0()
        .p(px(10.0))
        .rounded(px(8.0))
        .cursor(CursorStyle::PointingHand)
        .border_1()
        .border_color(if active {
            tokens.border_strong
        } else {
            tokens.border_subtle
        })
        .bg(if active {
            active_bg
        } else {
            recessed_bg(tokens)
        })
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .gap(px(10.0))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.apply_design_schema(schema.id, window, cx);
        }))
        .child(render_layout_wireframe(
            schema.layout,
            schema.rail_side,
            term_bg,
            chrome,
            accent,
            wire_border,
            60.0,
            40.0,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(tokens.text)
                                .child(schema.name),
                        )
                        .when(active, |el| {
                            el.child(
                                Icon::new(IconName::Check)
                                    .size(px(12.0))
                                    .text_color(tokens.accent),
                            )
                        }),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child(format!(
                            "{} · {} · {}",
                            schema.layout.label(),
                            schema.material.label(),
                            pack.name
                        )),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .child(schema.tagline),
                ),
        )
        .into_any_element()
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let active_pack = resolve_effective_theme_pack(settings, None, tokens.is_dark);
    let c = &shell.settings_controls;
    let is_solid = settings.window_material == WindowMaterial::Solid;

    // ── 1. Theme & Window ─────────────────────────────────────────────────
    let mode_mod = settings.appearance_mode != defaults.appearance_mode;
    let mat_mod = settings.window_material != defaults.window_material;
    let accent_mod = settings.accent_preset != defaults.accent_preset;
    let density_mod = settings.ui_density != defaults.ui_density;
    let zoom_mod = approx_ne(settings.app_zoom, defaults.app_zoom, 0.005);

    let accent_swatches = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(AccentPreset::ALL.iter().copied().map(|preset| {
                    let selected = settings.accent_preset == preset;
                    let swatch = rgb_hex(preset.swatch_rgb().unwrap_or(active_pack.accent_rgb));
                    let hover_bg = tokens.hover_bg;
                    let ring_color = if selected {
                        tokens.text.opacity(0.85)
                    } else {
                        Hsla::transparent_black()
                    };
                    div()
                        .id(SharedString::from(format!("accent-swatch-{}", preset.label())))
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded_full()
                        .cursor(CursorStyle::PointingHand)
                        .border_1()
                        .border_color(ring_color)
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(|s| s.accent_preset = preset, cx);
                        }))
                        .child(
                            div()
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded_full()
                                .bg(swatch)
                                .border_1()
                                .border_color(if tokens.is_dark {
                                    Hsla::white().opacity(0.18)
                                } else {
                                    Hsla::black().opacity(0.16)
                                }),
                        )
                })),
        )
        .child(
            div()
                .min_w(px(52.0))
                .text_right()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text_muted)
                .child(settings.accent_preset.label()),
        )
        .into_any_element();

    let theme_window_section = section_group(
        "Theme & Window",
        None::<&str>,
        None,
        vec![
            setting_row_ex(
                "Appearance mode",
                Some("Follows macOS in System mode and remembers paired dark and light color schemes."),
                mode_mod,
                mode_mod.then(|| {
                    inline_reset_button(
                        "reset-appearance-mode",
                        move |this, _, cx| this.set_appearance_mode(defaults.appearance_mode, cx),
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "app-appearance-mode",
                    [
                        ("Dark", settings.appearance_mode == AppearanceMode::Dark),
                        ("Light", settings.appearance_mode == AppearanceMode::Light),
                        ("System", settings.appearance_mode == AppearanceMode::System),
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
            ),
            setting_row_ex(
                "Window material",
                Some("Liquid Glass uses macOS vibrancy; Solid uses the opaque zero-compositing fast path."),
                mat_mod,
                mat_mod.then(|| {
                    inline_reset_button(
                        "reset-window-material",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.window_material = defaults.window_material, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "app-window-material",
                    [
                        (
                            "Liquid Glass",
                            settings.window_material == WindowMaterial::LiquidGlass,
                        ),
                        ("Clear", settings.window_material == WindowMaterial::Clear),
                        ("Solid", settings.window_material == WindowMaterial::Solid),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let mat = match idx {
                            0 => WindowMaterial::LiquidGlass,
                            1 => WindowMaterial::Clear,
                            _ => WindowMaterial::Solid,
                        };
                        this.mutate_settings(|s| s.window_material = mat, cx);
                    },
                    cx,
                ),
            ),
            setting_row_ex(
                "Accent color",
                Some("Override the theme's signature highlight for focus rings and active states."),
                accent_mod,
                accent_mod.then(|| {
                    inline_reset_button(
                        "reset-accent-preset",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.accent_preset = defaults.accent_preset, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                accent_swatches,
            ),
            setting_row_ex(
                "UI density",
                Some("Adjusts chrome height and spacing rhythm across tabs and panels."),
                density_mod,
                density_mod.then(|| {
                    inline_reset_button(
                        "reset-ui-density",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.ui_density = defaults.ui_density, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                segmented_control(
                    "app-ui-density",
                    [
                        ("Compact", settings.ui_density == UiDensity::Compact),
                        ("Comfortable", settings.ui_density == UiDensity::Comfortable),
                        ("Spacious", settings.ui_density == UiDensity::Spacious),
                    ],
                    tokens,
                    |idx, this, _, cx| {
                        let density = match idx {
                            0 => UiDensity::Compact,
                            1 => UiDensity::Comfortable,
                            _ => UiDensity::Spacious,
                        };
                        this.mutate_settings(|s| s.ui_density = density, cx);
                    },
                    cx,
                ),
            ),
            setting_slider_row(
                "Interface scale",
                Some("Scales UI chrome, labels, and spacing from 80% to 130%."),
                format!("{:.0}%", settings.app_zoom * 100.0),
                &c.app_zoom,
                zoom_mod,
                zoom_mod.then(|| {
                    inline_reset_button(
                        "reset-app-zoom",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.app_zoom = defaults.app_zoom, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                false,
                tokens,
            ),
        ],
        tokens,
    );

    // ── 2. Workspace Layout ───────────────────────────────────────────────
    let layout_mod = settings.layout != defaults.layout;
    let rail_side_mod = settings.rail_side != defaults.rail_side;
    let wire_chrome = if tokens.is_dark {
        Hsla::white().opacity(0.18)
    } else {
        Hsla::black().opacity(0.16)
    };
    let hover_bg = tokens.hover_bg;
    let plate_bg = neutral_plate_bg(tokens);
    let accent = tokens.accent;

    let layout_picker_row = div()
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
                .gap(px(12.0))
                .child(
                    div()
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
                                        .child("Layout mode"),
                                )
                                .when(layout_mod, |el| {
                                    el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                                })
                                .when(layout_mod, |el| {
                                    el.child(inline_reset_button(
                                        "reset-layout-mode",
                                        move |this, _, cx| {
                                            this.set_layout_mode(defaults.layout, cx);
                                        },
                                        cx,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(settings.layout.description()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_faint)
                        .child("⌃⌘L"),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap(px(8.0))
                .children(LayoutMode::ALL.iter().copied().map(|mode| {
                    let selected = settings.layout == mode;
                    div()
                        .id(SharedString::from(format!("layout-opt-{}", mode.label())))
                        .flex_1()
                        .min_w_0()
                        .py(px(8.0))
                        .px(px(6.0))
                        .rounded(px(7.0))
                        .cursor(CursorStyle::PointingHand)
                        .border_1()
                        .border_color(if selected {
                            tokens.border_strong
                        } else {
                            tokens.border_subtle
                        })
                        .bg(if selected {
                            plate_bg
                        } else {
                            recessed_bg(tokens)
                        })
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_layout_mode(mode, cx);
                        }))
                        .child(render_layout_wireframe(
                            mode,
                            settings.rail_side,
                            tokens.term_bg,
                            wire_chrome,
                            accent,
                            if selected {
                                tokens.border_strong
                            } else {
                                tokens.border_subtle
                            },
                            68.0,
                            40.0,
                        ))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                })
                                .child(mode.label()),
                        )
                })),
        )
        .into_any_element();

    let mut layout_rows = vec![layout_picker_row];
    if settings.layout == LayoutMode::Rail {
        let rail_width_mod = approx_ne(settings.rail_width, defaults.rail_width, 0.5);
        let rail_collapsed_mod = settings.rail_collapsed != defaults.rail_collapsed;

        layout_rows.push(setting_row_ex(
            "Rail position",
            Some("Anchor the vertical workspace sidebar to the left or right edge."),
            rail_side_mod,
            rail_side_mod.then(|| {
                inline_reset_button(
                    "reset-rail-side",
                    move |this, _, cx| this.set_rail_side(defaults.rail_side, cx),
                    cx,
                )
            }),
            tokens,
            segmented_control(
                "app-rail-side",
                [
                    ("Left", settings.rail_side == RailSide::Left),
                    ("Right", settings.rail_side == RailSide::Right),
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
        ));

        layout_rows.push(setting_slider_row(
            "Rail width",
            Some("Width of the vertical workspace sidebar (160–380 px)."),
            format!("{:.0} px", settings.rail_width),
            &c.rail_width_slider,
            rail_width_mod,
            rail_width_mod.then(|| {
                inline_reset_button(
                    "reset-rail-width",
                    move |this, window, cx| {
                        this.mutate_settings(|s| s.rail_width = defaults.rail_width, cx);
                        let next = cx.global::<AppThemeState>().settings.clone();
                        this.settings_controls.sync_from_settings(&next, window, cx);
                    },
                    cx,
                )
            }),
            false,
            tokens,
        ));

        layout_rows.push(setting_row_ex(
            "Collapse rail (⌘B)",
            Some("Collapse the vertical sidebar into a slim edge toggle for extra canvas width."),
            rail_collapsed_mod,
            rail_collapsed_mod.then(|| {
                inline_reset_button(
                    "reset-rail-collapsed",
                    move |this, _, cx| {
                        if cx.global::<AppThemeState>().settings.rail_collapsed
                            != defaults.rail_collapsed
                        {
                            this.toggle_rail_collapsed(cx);
                        }
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("toggle-rail-collapsed")
                .checked(settings.rail_collapsed)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    if cx.global::<AppThemeState>().settings.rail_collapsed != *checked {
                        this.toggle_rail_collapsed(cx);
                    }
                }))
                .into_any_element(),
        ));
    }

    let layout_section = section_group(
        "Workspace Layout",
        None::<&str>,
        None,
        layout_rows,
        tokens,
    );

    // ── 3. Collapsible Color Schemes Gallery ──────────────────────────────
    let theme_filter = shell.settings_theme_filter;
    let all_themes = all_available_themes();
    let filtered_packs: Vec<&DynamicThemePack> = all_themes
        .iter()
        .filter(|p| theme_filter.matches_dynamic(p))
        .collect();

    let default_theme_id = defaults.active_theme_id(tokens.is_dark).to_string();
    let active_paired_id = settings.active_theme_id(tokens.is_dark);
    let follow_omp_mod = settings.follow_omp_theme != defaults.follow_omp_theme;
    let theme_mod =
        !active_paired_id.eq_ignore_ascii_case(&default_theme_id) || settings.follow_omp_theme;

    let follow_omp_row = setting_row_ex(
        "Follow OMP theme",
        Some("Sync active color scheme automatically with ~/.omp/agent/config.yml."),
        follow_omp_mod,
        follow_omp_mod.then(|| {
            inline_reset_button(
                "reset-follow-omp-theme",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.follow_omp_theme = defaults.follow_omp_theme, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("toggle-follow-omp-theme")
            .checked(settings.follow_omp_theme)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                let v = *checked;
                this.mutate_settings(|s| s.follow_omp_theme = v, cx);
            }))
            .into_any_element(),
    );

    let filter_bar = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0))
                .children(ThemeFilter::ALL_FILTERS.iter().copied().map(|f| {
                    choice_chip(
                        format!("theme-filter-{}", f.label()),
                        f.label(),
                        f == theme_filter,
                        tokens,
                        move |this, _, cx| {
                            this.settings_theme_filter = f;
                            cx.notify();
                        },
                        cx,
                    )
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    Button::new("theme-import-btn")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Upload)
                        .label("Import Theme…")
                        .tooltip("Import TermEmu JSON, OMP JSON, Ghostty, or Alacritty .toml theme")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.import_theme_file_dialog(cx);
                        })),
                )
                .child(
                    Button::new("theme-reload-btn")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("Reload")
                        .tooltip("Rescan custom & OMP themes from disk")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reload_custom_themes(cx);
                        })),
                )
                .when(theme_mod, |el| {
                    let def_id = default_theme_id.clone();
                    el.child(inline_reset_button(
                        "reset-theme-pack",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.follow_omp_theme = false, cx);
                            this.apply_theme_pack(&def_id, cx);
                        },
                        cx,
                    ))
                }),
        );

    let import_status_line = shell.theme_import_status.as_ref().map(|msg| {
        div()
            .px(px(2.0))
            .text_size(px(11.0))
            .text_color(tokens.text_muted)
            .child(msg.clone())
            .into_any_element()
    });

    let theme_grid_rows: Vec<AnyElement> = if filtered_packs.is_empty() {
        vec![
            div()
                .w_full()
                .py(px(16.0))
                .text_size(px(11.5))
                .text_color(tokens.text_muted)
                .child("No themes in this filter yet. Click Import Theme… to import a JSON, Ghostty, or Alacritty .toml palette.")
                .into_any_element(),
        ]
    } else {
        filtered_packs
            .chunks(3)
            .map(|row| {
                let missing = 3usize.saturating_sub(row.len());
                div()
                    .w_full()
                    .flex()
                    .gap(px(8.0))
                    .children(row.iter().map(|p| {
                        render_theme_swatch_card(
                            p,
                            active_pack.id.eq_ignore_ascii_case(&p.id),
                            tokens,
                            cx,
                        )
                    }))
                    .children((0..missing).map(|_| div().flex_1().min_w_0()))
                    .into_any_element()
            })
            .collect()
    };

    let themes_disclosure = collapsible_section(
        "appearance-themes",
        "Color Schemes",
        active_pack.name.clone(),
        shell.settings_ui.is_open("appearance-themes"),
        usize::from(theme_mod),
        tokens,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(follow_omp_row)
            .child(row_hairline(tokens))
            .child(filter_bar)
            .when_some(import_status_line, |el, note| el.child(note))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(theme_grid_rows),
            )
            .into_any_element(),
        cx,
    );

    // ── 4. Collapsible Design Presets Gallery ─────────────────────────────
    let active_schema_id = active_design_schema_id(settings);
    let active_schema_name = active_schema_id
        .and_then(design_schema_by_id)
        .map(|s| s.name);
    let preset_summary = active_schema_name.unwrap_or("Curated workspace presets");

    let preset_rows: Vec<AnyElement> = DESIGN_SCHEMAS
        .chunks(2)
        .map(|pair| {
            div()
                .w_full()
                .flex()
                .gap(px(8.0))
                .children(pair.iter().map(|schema| {
                    render_design_preset_card(
                        schema,
                        active_schema_id == Some(schema.id),
                        tokens,
                        cx,
                    )
                }))
                .when(pair.len() == 1, |d| d.child(div().flex_1().min_w_0()))
                .into_any_element()
        })
        .collect();

    let presets_disclosure = collapsible_section(
        "appearance-presets",
        "Design Presets",
        preset_summary,
        shell.settings_ui.is_open("appearance-presets"),
        0,
        tokens,
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(preset_rows)
            .into_any_element(),
        cx,
    );

    // ── 5. Surface & Geometry ─────────────────────────────────────────────
    let win_op_mod = approx_ne(settings.window_opacity, defaults.window_opacity, 0.005);
    let pane_op_mod = approx_ne(settings.pane_opacity, defaults.pane_opacity, 0.005);
    let unfoc_op_mod = approx_ne(
        settings.unfocused_pane_opacity,
        defaults.unfocused_pane_opacity,
        0.005,
    );
    let contrast_mod = approx_ne(settings.chrome_contrast, defaults.chrome_contrast, 0.005);
    let radius_mod = approx_ne(settings.pane_radius, defaults.pane_radius, 0.05);
    let pad_x_mod = approx_ne(settings.pane_padding, defaults.pane_padding, 0.05);
    let pad_y_mod = approx_ne(settings.pane_padding_y, defaults.pane_padding_y, 0.05);
    let margin_mod = approx_ne(settings.pane_margin, defaults.pane_margin, 0.05);
    let motion_mod = settings.reduce_motion != defaults.reduce_motion;

    let surface_geometry_section = section_group(
        "Surface & Geometry",
        None::<&str>,
        None,
        vec![
            setting_slider_row(
                "Window opacity",
                Some(if is_solid {
                    "Inactive in Solid material (opaque fast path)."
                } else {
                    "Background translucency for window chrome and sidebars."
                }),
                format!("{:.0}%", settings.window_opacity * 100.0),
                &c.window_opacity,
                win_op_mod,
                win_op_mod.then(|| {
                    inline_reset_button(
                        "reset-window-opacity",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.window_opacity = defaults.window_opacity, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                is_solid,
                tokens,
            ),
            setting_slider_row(
                "Pane opacity",
                Some("Surface translucency behind terminal and editor panes."),
                format!("{:.0}%", settings.pane_opacity * 100.0),
                &c.pane_opacity,
                pane_op_mod,
                pane_op_mod.then(|| {
                    inline_reset_button(
                        "reset-pane-opacity",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.pane_opacity = defaults.pane_opacity, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                is_solid,
                tokens,
            ),
            setting_slider_row(
                "Unfocused pane opacity",
                Some("Subtle dimming applied to inactive split panes."),
                format!("{:.0}%", settings.unfocused_pane_opacity * 100.0),
                &c.unfocused_opacity,
                unfoc_op_mod,
                unfoc_op_mod.then(|| {
                    inline_reset_button(
                        "reset-unfocused-opacity",
                        move |this, window, cx| {
                            this.mutate_settings(
                                |s| s.unfocused_pane_opacity = defaults.unfocused_pane_opacity,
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
            setting_slider_row(
                "Chrome contrast",
                Some("Controls visibility of hairline borders and UI dividers."),
                format!("{:.0}%", settings.chrome_contrast * 100.0),
                &c.chrome_contrast,
                contrast_mod,
                contrast_mod.then(|| {
                    inline_reset_button(
                        "reset-chrome-contrast",
                        move |this, window, cx| {
                            this.mutate_settings(
                                |s| s.chrome_contrast = defaults.chrome_contrast,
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
            setting_slider_row(
                "Corner radius",
                Some("Corner rounding for panes, popovers, and chrome (0 px = square)."),
                format!("{:.0} px", settings.pane_radius),
                &c.pane_radius,
                radius_mod,
                radius_mod.then(|| {
                    inline_reset_button(
                        "reset-pane-radius",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.pane_radius = defaults.pane_radius, cx);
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
                "Horizontal padding",
                Some("Left and right inset inside terminal panes."),
                format!("{:.0} px", settings.pane_padding),
                &c.pane_padding,
                pad_x_mod,
                pad_x_mod.then(|| {
                    inline_reset_button(
                        "reset-pane-padding",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.pane_padding = defaults.pane_padding, cx);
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
                "Vertical padding",
                Some("Top and bottom inset inside terminal panes."),
                format!("{:.0} px", settings.pane_padding_y),
                &c.pane_padding_y,
                pad_y_mod,
                pad_y_mod.then(|| {
                    inline_reset_button(
                        "reset-pane-padding-y",
                        move |this, window, cx| {
                            this.mutate_settings(
                                |s| s.pane_padding_y = defaults.pane_padding_y,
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
            setting_slider_row(
                "Split gap",
                Some("Spacing between adjacent split panes in any layout (0 px = seamless)."),
                format!("{:.0} px", settings.pane_margin),
                &c.pane_margin,
                margin_mod,
                margin_mod.then(|| {
                    inline_reset_button(
                        "reset-pane-margin",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.pane_margin = defaults.pane_margin, cx);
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
                "Reduce motion",
                Some("Disable spring and slide transitions across panels and overlays."),
                motion_mod,
                motion_mod.then(|| {
                    inline_reset_button(
                        "reset-reduce-motion",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.reduce_motion = defaults.reduce_motion, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                Switch::new("toggle-reduce-motion")
                    .checked(settings.reduce_motion)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        let v = *checked;
                        this.mutate_settings(|s| s.reduce_motion = v, cx);
                    }))
                    .into_any_element(),
            ),
        ],
        tokens,
    );

    // ── 6. Background Image / Wallpaper ───────────────────────────────────
    let bg_img = &settings.background_image;
    let def_bg = &defaults.background_image;
    let has_wallpaper = !bg_img.path.trim().is_empty();
    let wallpaper_label = if has_wallpaper {
        Path::new(bg_img.path.trim())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(bg_img.path.trim())
            .to_string()
    } else {
        "None".to_string()
    };
    let bg_fit_mod = bg_img.fit != def_bg.fit;
    let bg_op_mod = approx_ne(bg_img.opacity, def_bg.opacity, 0.005);
    let bg_scrim_mod = approx_ne(bg_img.scrim, def_bg.scrim, 0.005);

    let wallpaper_controls = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .max_w(px(160.0))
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
                .child(wallpaper_label),
        )
        .child(
            Button::new("wallpaper-choose-btn")
                .ghost()
                .xsmall()
                .icon(IconName::FolderOpen)
                .label("Choose Image…")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.pick_wallpaper_image_dialog(cx);
                })),
        )
        .when(has_wallpaper, |el| {
            el.child(
                Button::new("wallpaper-clear-btn")
                    .ghost()
                    .xsmall()
                    .label("Clear")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_wallpaper_image(window, cx);
                    })),
            )
        })
        .into_any_element();

    let wallpaper_section = section_group(
        "Background Image",
        Some("Optional wallpaper rendered beneath translucent terminal panes."),
        None,
        vec![
            setting_row_ex(
                "Wallpaper",
                Some("PNG, JPEG, or WebP image decoded once on disk."),
                has_wallpaper,
                None,
                tokens,
                wallpaper_controls,
            ),
            dim_if(
                !has_wallpaper,
                setting_row_ex(
                    "Fit",
                    Some("Cover fills the window edge to edge; Contain fits the whole image."),
                    has_wallpaper && bg_fit_mod,
                    (has_wallpaper && bg_fit_mod).then(|| {
                        let def_fit = def_bg.fit;
                        inline_reset_button(
                            "reset-bg-fit",
                            move |this, _, cx| {
                                this.mutate_settings(|s| s.background_image.fit = def_fit, cx);
                            },
                            cx,
                        )
                    }),
                    tokens,
                    segmented_control_disabled(
                        "app-bg-fit",
                        [
                            ("Cover", bg_img.fit == BackgroundFit::Cover),
                            ("Contain", bg_img.fit == BackgroundFit::Contain),
                        ],
                        !has_wallpaper,
                        tokens,
                        |idx, this, _, cx| {
                            let fit = if idx == 0 {
                                BackgroundFit::Cover
                            } else {
                                BackgroundFit::Contain
                            };
                            this.mutate_settings(|s| s.background_image.fit = fit, cx);
                        },
                        cx,
                    ),
                ),
            ),
            setting_slider_row(
                "Image opacity",
                Some("Visibility of the background wallpaper image (0–100%)."),
                format!("{:.0}%", bg_img.opacity * 100.0),
                &c.bg_opacity_slider,
                has_wallpaper && bg_op_mod,
                (has_wallpaper && bg_op_mod).then(|| {
                    let def_op = def_bg.opacity;
                    inline_reset_button(
                        "reset-bg-opacity",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.background_image.opacity = def_op, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                !has_wallpaper,
                tokens,
            ),
            setting_slider_row(
                "Readability scrim",
                Some("Theme-tinted veil layered over wallpaper to keep terminal text crisp (0–95%)."),
                format!("{:.0}%", bg_img.scrim * 100.0),
                &c.bg_scrim_slider,
                has_wallpaper && bg_scrim_mod,
                (has_wallpaper && bg_scrim_mod).then(|| {
                    let def_scrim = def_bg.scrim;
                    inline_reset_button(
                        "reset-bg-scrim",
                        move |this, window, cx| {
                            this.mutate_settings(|s| s.background_image.scrim = def_scrim, cx);
                            let next = cx.global::<AppThemeState>().settings.clone();
                            this.settings_controls.sync_from_settings(&next, window, cx);
                        },
                        cx,
                    )
                }),
                !has_wallpaper,
                tokens,
            ),
        ],
        tokens,
    );

    // ── 6. Collapsible Color Calibration ──────────────────────────────────
    let adj = settings.color_adjustments;
    let def_adj = ColorAdjustments::default();
    let bright_mod = approx_ne(adj.brightness, def_adj.brightness, 0.005);
    let contr_mod = approx_ne(adj.contrast, def_adj.contrast, 0.005);
    let gamma_mod = approx_ne(adj.gamma, def_adj.gamma, 0.005);
    let sat_mod = approx_ne(adj.saturation, def_adj.saturation, 0.005);
    let vib_mod = approx_ne(adj.vibrance, def_adj.vibrance, 0.005);
    let warm_mod = approx_ne(adj.warmth, def_adj.warmth, 0.005);

    let cal_modified_count = usize::from(bright_mod)
        + usize::from(contr_mod)
        + usize::from(gamma_mod)
        + usize::from(sat_mod)
        + usize::from(vib_mod)
        + usize::from(warm_mod);
    let cal_summary = if cal_modified_count == 0 {
        "Default".to_string()
    } else {
        format!("{cal_modified_count} adjusted")
    };

    let cal_rows = [
        setting_slider_row(
            "Brightness",
            None::<&str>,
            format!("{:+.2}", adj.brightness),
            &c.brightness,
            bright_mod,
            bright_mod.then(|| {
                inline_reset_button(
                    "reset-cal-brightness",
                    move |this, window, cx| {
                        this.mutate_settings(
                            |s| s.color_adjustments.brightness = def_adj.brightness,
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
        setting_slider_row(
            "Contrast",
            None::<&str>,
            format!("{:+.2}", adj.contrast),
            &c.contrast,
            contr_mod,
            contr_mod.then(|| {
                inline_reset_button(
                    "reset-cal-contrast",
                    move |this, window, cx| {
                        this.mutate_settings(
                            |s| s.color_adjustments.contrast = def_adj.contrast,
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
        setting_slider_row(
            "Gamma",
            None::<&str>,
            format!("{:.2}", adj.gamma),
            &c.gamma,
            gamma_mod,
            gamma_mod.then(|| {
                inline_reset_button(
                    "reset-cal-gamma",
                    move |this, window, cx| {
                        this.mutate_settings(|s| s.color_adjustments.gamma = def_adj.gamma, cx);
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
            "Saturation",
            None::<&str>,
            format!("{:+.2}", adj.saturation),
            &c.saturation,
            sat_mod,
            sat_mod.then(|| {
                inline_reset_button(
                    "reset-cal-saturation",
                    move |this, window, cx| {
                        this.mutate_settings(
                            |s| s.color_adjustments.saturation = def_adj.saturation,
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
        setting_slider_row(
            "Vibrance",
            None::<&str>,
            format!("{:+.2}", adj.vibrance),
            &c.vibrance,
            vib_mod,
            vib_mod.then(|| {
                inline_reset_button(
                    "reset-cal-vibrance",
                    move |this, window, cx| {
                        this.mutate_settings(
                            |s| s.color_adjustments.vibrance = def_adj.vibrance,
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
        setting_slider_row(
            "Warmth",
            None::<&str>,
            format!("{:+.2}", adj.warmth),
            &c.warmth,
            warm_mod,
            warm_mod.then(|| {
                inline_reset_button(
                    "reset-cal-warmth",
                    move |this, window, cx| {
                        this.mutate_settings(|s| s.color_adjustments.warmth = def_adj.warmth, cx);
                        let next = cx.global::<AppThemeState>().settings.clone();
                        this.settings_controls.sync_from_settings(&next, window, cx);
                    },
                    cx,
                )
            }),
            false,
            tokens,
        ),
    ];

    let mut spaced_cal_rows: Vec<AnyElement> = Vec::with_capacity(cal_rows.len() * 2);
    for (idx, row) in cal_rows.into_iter().enumerate() {
        if idx > 0 {
            spaced_cal_rows.push(row_hairline(tokens));
        }
        spaced_cal_rows.push(row);
    }

    let calibration_disclosure = collapsible_section(
        "appearance-calibration",
        "Color Calibration",
        cal_summary,
        shell.settings_ui.is_open("appearance-calibration"),
        cal_modified_count,
        tokens,
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(spaced_cal_rows)
            .when(!adj.is_default(), |el| {
                el.child(row_hairline(tokens)).child(
                    div()
                        .pt(px(8.0))
                        .flex()
                        .justify_end()
                        .child(
                            Button::new("reset-color-adj")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RotateCcw)
                                .label("Reset calibration")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.mutate_settings(
                                        |s| s.color_adjustments = ColorAdjustments::default(),
                                        cx,
                                    );
                                    let next = cx.global::<AppThemeState>().settings.clone();
                                    this.settings_controls.sync_from_settings(&next, window, cx);
                                })),
                        ),
                )
            })
            .into_any_element(),
        cx,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(theme_window_section)
        .child(layout_section)
        .child(themes_disclosure)
        .child(presets_disclosure)
        .child(surface_geometry_section)
        .child(wallpaper_section)
        .child(calibration_disclosure)
        .into_any_element()
}
