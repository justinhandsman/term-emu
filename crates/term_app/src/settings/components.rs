//! Apple / Geist Editorial design primitives for TermEmu Settings.
//!
//! Enforces strict visual discipline:
//! - Single quiet surface per section (zero card-in-card nesting)
//! - Crisp 1px hairline row separators (`tokens.border_subtle`)
//! - Geist sans typography for all UI labels; monospace strictly for numeric readouts,
//!   keycaps, file paths, and code tokens
//! - Subtle modified dot (`●`) + inline ghost `Reset` button on any customized setting
//! - Collapsible disclosures for visual galleries & dense reference tables

use crate::shell::ShellView;
use crate::theme::{ThemeTokens, mix_hsla, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, Entity, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
};

/// Single quiet container surface for a settings section (slightly lifted from `pane_bg`
/// without heavy glass blur, borders, or inner card stacking).
pub fn section_surface_bg(tokens: &ThemeTokens) -> Hsla {
    let base = mix_hsla(
        tokens.pane_bg,
        if tokens.is_dark {
            Hsla::white()
        } else {
            Hsla::black()
        },
        if tokens.is_dark { 0.026 } else { 0.014 },
    );
    if tokens.pane_bg.a >= 0.99 {
        base.opacity(1.0)
    } else {
        base.opacity((tokens.pane_bg.a * 0.78).clamp(0.42, 0.86))
    }
}

/// Subtle recessed fill used strictly for segmented tracks, search wells, and flat chips.
pub fn recessed_bg(tokens: &ThemeTokens) -> Hsla {
    if tokens.is_dark {
        Hsla::white().opacity(0.042)
    } else {
        Hsla::black().opacity(0.036)
    }
}

/// Neutral lifted selection plate (no accent wash on idle chrome / navigation items).
pub fn neutral_plate_bg(tokens: &ThemeTokens) -> Hsla {
    if tokens.is_dark {
        Hsla::white().opacity(0.085)
    } else {
        Hsla::black().opacity(0.065)
    }
}

/// Horizontal 1px hairline dividing sibling rows inside a single section surface.
pub fn row_hairline(tokens: &ThemeTokens) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(tokens.border_subtle.opacity(if tokens.is_dark { 0.72 } else { 0.85 }))
        .into_any_element()
}

/// Editorial section container: quiet title header + optional right action + single surface
/// holding hairline-separated rows (zero nested boxes inside).
pub fn section_group(
    title: impl Into<SharedString>,
    subtitle: Option<impl Into<SharedString>>,
    header_action: Option<AnyElement>,
    rows: Vec<AnyElement>,
    tokens: &ThemeTokens,
) -> AnyElement {
    let mut spaced_rows: Vec<AnyElement> = Vec::with_capacity(rows.len().saturating_mul(2));
    for (idx, row) in rows.into_iter().enumerate() {
        if idx > 0 {
            spaced_rows.push(row_hairline(tokens));
        }
        spaced_rows.push(row);
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .items_end()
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
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title.into()),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(sub.into()),
                            )
                        }),
                )
                .when_some(header_action, |el, act| el.child(act)),
        )
        .child(
            div()
                .w_full()
                .rounded(px(10.0))
                .bg(section_surface_bg(tokens))
                .border_1()
                .border_color(tokens.border_subtle)
                .px(px(14.0))
                .py(px(2.0))
                .flex()
                .flex_col()
                .children(spaced_rows),
        )
        .into_any_element()
}

/// Editorial section wrapping a free-form body (e.g., swatch grids, live previews, or tables)
/// inside the same single clean surface.
pub fn section_panel(
    title: impl Into<SharedString>,
    subtitle: Option<impl Into<SharedString>>,
    header_action: Option<AnyElement>,
    body: AnyElement,
    tokens: &ThemeTokens,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .px(px(2.0))
                .flex()
                .items_end()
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
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title.into()),
                        )
                        .when_some(subtitle, |el, sub| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_muted)
                                    .child(sub.into()),
                            )
                        }),
                )
                .when_some(header_action, |el, act| el.child(act)),
        )
        .child(
            div()
                .w_full()
                .rounded(px(10.0))
                .bg(section_surface_bg(tokens))
                .border_1()
                .border_color(tokens.border_subtle)
                .p(px(14.0))
                .child(body),
        )
        .into_any_element()
}

/// Collapsible disclosure section so heavy visual galleries (themes, design presets,
/// layout wireframes, color calibration, matrices) stay compact until needed.
#[allow(clippy::too_many_arguments)]
pub fn collapsible_section(
    key: &'static str,
    title: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    open: bool,
    modified_count: usize,
    tokens: &ThemeTokens,
    body: AnyElement,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let accent = tokens.accent;
    let summary_str: SharedString = summary.into();

    div()
        .w_full()
        .rounded(px(10.0))
        .bg(section_surface_bg(tokens))
        .border_1()
        .border_color(tokens.border_subtle)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("settings-disc-{key}")))
                .w_full()
                .min_h(px(42.0))
                .px(px(14.0))
                .py(px(9.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_ui.toggle_disclosure(key);
                    cx.notify();
                }))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(13.0))
                            .text_color(tokens.text_faint),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(title.into()),
                        )
                        .when(modified_count > 0, |el| {
                            el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(tokens.text_muted)
                        .child(summary_str),
                ),
        )
        .when(open, |el| {
            el.child(row_hairline(tokens))
                .child(div().w_full().p(px(14.0)).child(body))
        })
        .into_any_element()
}

/// Core editorial setting row: left label + optional description, subtle modified dot
/// + inline ghost reset button when modified, right-aligned interactive control.
pub fn setting_row(
    label: impl Into<SharedString>,
    description: Option<impl Into<SharedString>>,
    tokens: &ThemeTokens,
    control: AnyElement,
) -> AnyElement {
    setting_row_ex(label, description, false, None, tokens, control)
}

/// Setting row with explicit modified indicator and optional inline 1-click Reset button.
pub fn setting_row_ex(
    label: impl Into<SharedString>,
    description: Option<impl Into<SharedString>>,
    modified: bool,
    reset_btn: Option<AnyElement>,
    tokens: &ThemeTokens,
    control: AnyElement,
) -> AnyElement {
    let accent = tokens.accent;
    div()
        .w_full()
        .min_h(px(40.0))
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
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(label.into()),
                        )
                        .when(modified, |el| {
                            el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                        })
                        .when_some(reset_btn, |el, btn| el.child(btn)),
                )
                .when_some(description, |el, desc| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(desc.into()),
                    )
                }),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// Compact inline ghost Reset icon/label button shown next to modified settings.
pub fn inline_reset_button(
    id: impl Into<SharedString>,
    on_reset: impl Fn(&mut ShellView, &mut gpui_kit::Window, &mut Context<ShellView>) + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    Button::new(id.into())
        .label("Reset")
        .ghost()
        .xsmall()
        .on_click(cx.listener(move |this, _, window, cx| {
            on_reset(this, window, cx);
        }))
        .into_any_element()
}

/// Clean horizontal slider row inside a hairline-separated section (zero inner tile boxes!).
#[allow(clippy::too_many_arguments)]
pub fn setting_slider_row(
    label: impl Into<SharedString>,
    description: Option<impl Into<SharedString>>,
    value_label: impl Into<SharedString>,
    slider: &Entity<SliderState>,
    modified: bool,
    reset_btn: Option<AnyElement>,
    dimmed: bool,
    tokens: &ThemeTokens,
) -> AnyElement {
    let accent = tokens.accent;
    div()
        .w_full()
        .min_h(px(40.0))
        .py(px(8.0))
        .when(dimmed, |d| d.opacity(0.45).cursor_default())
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
                                .child(label.into()),
                        )
                        .when(modified, |el| {
                            el.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                        })
                        .when_some(reset_btn, |el, btn| el.child(btn)),
                )
                .when_some(description, |el, desc| {
                    el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(desc.into()),
                    )
                }),
        )
        .child(
            div()
                .w(px(210.0))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .when(dimmed, |d| d.cursor_default())
                        .child(Slider::new(slider).disabled(dimmed)),
                )
                .child(
                    div()
                        .w(px(52.0))
                        .flex_none()
                        .text_right()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child(value_label.into()),
                ),
        )
        .into_any_element()
}

/// Dims an inapplicable row or section visually while keeping default cursor semantics.
pub fn dim_if(dimmed: bool, el: AnyElement) -> AnyElement {
    if dimmed {
        div()
            .w_full()
            .opacity(0.45)
            .cursor_default()
            .child(el)
            .into_any_element()
    } else {
        el
    }
}

/// Flat editorial segmented control using neutral lifted active plate (no harsh accent fill).
pub fn segmented_control<const N: usize>(
    id_prefix: &'static str,
    options: [(&'static str, bool); N],
    tokens: &ThemeTokens,
    on_select: impl Fn(usize, &mut ShellView, &mut gpui_kit::Window, &mut Context<ShellView>) + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    segmented_control_disabled(id_prefix, options, false, tokens, on_select, cx)
}

/// Flat editorial segmented control with an explicit `disabled` state that strips click handlers.
pub fn segmented_control_disabled<const N: usize>(
    id_prefix: &'static str,
    options: [(&'static str, bool); N],
    disabled: bool,
    tokens: &ThemeTokens,
    on_select: impl Fn(usize, &mut ShellView, &mut gpui_kit::Window, &mut Context<ShellView>) + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let on_select = std::rc::Rc::new(on_select);
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let text_col = tokens.text;
    let muted_col = tokens.text_muted;
    let border_subtle = tokens.border_subtle;

    div()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(recessed_bg(tokens))
        .border_1()
        .border_color(border_subtle)
        .flex()
        .items_center()
        .gap(px(2.0))
        .children(options.into_iter().enumerate().map(|(idx, (lbl, active))| {
            let cb = std::rc::Rc::clone(&on_select);
            div()
                .id(SharedString::from(format!("{id_prefix}-{idx}")))
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(5.0))
                .cursor(if disabled {
                    CursorStyle::Arrow
                } else {
                    CursorStyle::PointingHand
                })
                .when(active, |d| {
                    d.bg(active_bg)
                        .border_1()
                        .border_color(border_subtle)
                })
                .when(!active && !disabled, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { text_col } else { muted_col })
                .when(!disabled, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| {
                        cb(idx, this, window, cx);
                    }))
                })
                .child(lbl)
        }))
        .into_any_element()
}

/// Flat 6px-radius choice chip (strictly no 999px capsule bubbles for text labels).
pub fn choice_chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    tokens: &ThemeTokens,
    on_click: impl Fn(&mut ShellView, &mut gpui_kit::Window, &mut Context<ShellView>) + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    choice_chip_disabled(id, label, active, false, tokens, on_click, cx)
}

/// Flat 6px-radius choice chip with explicit `disabled` state that strips click/hover handlers.
pub fn choice_chip_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    disabled: bool,
    tokens: &ThemeTokens,
    on_click: impl Fn(&mut ShellView, &mut gpui_kit::Window, &mut Context<ShellView>) + 'static,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let active_bg = neutral_plate_bg(tokens);
    let border_col = if active {
        tokens.border_strong
    } else {
        tokens.border_subtle
    };
    div()
        .id(id.into())
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .cursor(if disabled {
            CursorStyle::Arrow
        } else {
            CursorStyle::PointingHand
        })
        .bg(if active { active_bg } else { Hsla::transparent_black() })
        .border_1()
        .border_color(border_col)
        .when(!active && !disabled, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .gap(px(5.0))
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
        .when(!disabled, |d| {
            d.on_click(cx.listener(move |this, _, window, cx| {
                on_click(this, window, cx);
            }))
        })
        .child(label.into())
        .into_any_element()
}

/// Compact inline status indicator (colored dot + flat text, zero capsule border).
pub fn status_indicator(
    label: impl Into<SharedString>,
    dot_color: Hsla,
    tokens: &ThemeTokens,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.5))
        .text_size(px(11.2))
        .text_color(tokens.text_muted)
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
        .child(label.into())
        .into_any_element()
}

/// Clean footnote / explanatory caption placed gently below a section.
pub fn section_footnote(text: impl Into<SharedString>, tokens: &ThemeTokens) -> AnyElement {
    div()
        .px(px(2.0))
        .text_size(px(11.0))
        .text_color(tokens.text_faint)
        .child(text.into())
        .into_any_element()
}

/// OMP boolean toggle row synced directly with `~/.omp/agent/config.yml`.
pub fn omp_switch_row(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    key: &'static str,
    checked: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    setting_row(
        label,
        Some(description),
        tokens,
        Switch::new(id)
            .checked(checked)
            .on_click(cx.listener(move |this, next: &bool, _, cx| {
                this.set_omp_setting(key, next.to_string(), label, cx);
            }))
            .into_any_element(),
    )
}

/// OMP multi-choice chip group synced directly with `~/.omp/agent/config.yml`.
pub fn omp_choice_row(
    id_prefix: &'static str,
    label: &'static str,
    description: &'static str,
    key: &'static str,
    current: &str,
    options: &[(&'static str, &'static str)],
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let chips: Vec<AnyElement> = options
        .iter()
        .map(|&(val, lbl)| {
            let active = current.eq_ignore_ascii_case(val);
            choice_chip(
                format!("{id_prefix}-{val}"),
                lbl,
                active,
                tokens,
                move |this, _, cx| {
                    this.set_omp_setting(key, val.to_string(), label, cx);
                },
                cx,
            )
        })
        .collect();

    setting_row(
        label,
        Some(description),
        tokens,
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

pub fn format_tokens_short(tokens: u32) -> String {
    if tokens >= 1_000 {
        if tokens.is_multiple_of(1_000) {
            format!("{}k", tokens / 1_000)
        } else {
            format!("{:.1}k", tokens as f32 / 1_000.0)
        }
    } else {
        format!("{tokens}")
    }
}

pub fn format_delay_ms(ms: u32) -> String {
    if ms >= 1_000 {
        if ms.is_multiple_of(1_000) {
            format!("{}s", ms / 1_000)
        } else {
            format!("{:.1}s", ms as f32 / 1_000.0)
        }
    } else {
        format!("{ms}ms")
    }
}
