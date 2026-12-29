//! Keyboard settings page — Apple / Geist Editorial design.
//!
//! Covers:
//! - Flat bottom-hairline shortcut filter bar, modified count, and 2-step guarded Reset all
//! - Code Editor Keybindings (Direct Edit, Vim, Emacs, Helix, Nano)
//! - Category-grouped shortcut rows with conflict detection, modified dots, inline Reset,
//!   and flat 5px-radius mono keycap chips

use super::components::{
    choice_chip, inline_reset_button, neutral_plate_bg, recessed_bg, section_footnote,
    section_group, setting_row_ex, status_indicator,
};
use crate::actions::{SHORTCUT_DEFS, ShortcutDef, effective_binding, format_keystroke_display};
use crate::shell::ShellView;
use crate::theme::{ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div,
};
use std::collections::HashMap;
use term_core::{AppSettings, EditorKeymap};

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let query = shell.shortcut_search_query.trim().to_lowercase();
    let recording_id = shell.recording_shortcut_id;
    let overrides = &settings.keybinding_overrides;
    let override_count = overrides.len();

    // Detect duplicate bindings within the same key context across all shortcuts.
    let mut binding_counts: HashMap<(Option<&'static str>, String), usize> = HashMap::new();
    for def in SHORTCUT_DEFS {
        let eff = effective_binding(def, overrides).trim().to_ascii_lowercase();
        if !eff.is_empty() {
            *binding_counts.entry((def.context, eff)).or_insert(0) += 1;
        }
    }
    let conflict_count = SHORTCUT_DEFS
        .iter()
        .filter(|def| {
            let eff = effective_binding(def, overrides).trim().to_ascii_lowercase();
            !eff.is_empty()
                && binding_counts
                    .get(&(def.context, eff))
                    .copied()
                    .unwrap_or(0)
                    > 1
        })
        .count();

    let accent = tokens.accent;
    let danger = tokens.danger;
    let chip_bg = recessed_bg(tokens);
    let chip_hover = neutral_plate_bg(tokens);
    let border_subtle = tokens.border_subtle;

    // ── Top flat bottom-hairline filter bar + modified count + guarded Reset all ──
    let reset_all_control: Option<AnyElement> = if override_count == 0 {
        None
    } else if shell.settings_ui.confirm_reset_shortcuts {
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(danger)
                        .child("Reset all?"),
                )
                .child(
                    Button::new("kb-reset-all-confirm")
                        .danger()
                        .xsmall()
                        .label("Confirm")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_ui.confirm_reset_shortcuts = false;
                            this.reset_all_shortcuts(cx);
                        })),
                )
                .child(
                    Button::new("kb-reset-all-cancel")
                        .ghost()
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_ui.confirm_reset_shortcuts = false;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    } else {
        Some(
            Button::new("kb-reset-all")
                .ghost()
                .xsmall()
                .icon(IconName::RotateCcw)
                .label("Reset all shortcuts")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_ui.confirm_reset_shortcuts = true;
                    cx.notify();
                }))
                .into_any_element(),
        )
    };

    let filter_bar = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .pb(px(8.0))
                .border_b_1()
                .border_color(border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&shell.settings_controls.shortcut_search_input)
                            .small()
                            .appearance(false)
                            .cleanable(true)
                            .prefix(
                                Icon::new(IconName::Search)
                                    .size(px(12.5))
                                    .text_color(tokens.text_faint),
                            ),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .when(conflict_count > 0, |d| {
                            d.child(status_indicator(
                                format!(
                                    "{conflict_count} conflict{}",
                                    if conflict_count == 1 { "" } else { "s" }
                                ),
                                danger,
                                tokens,
                            ))
                        })
                        .when(override_count > 0, |d| {
                            d.child(
                                div()
                                    .h(px(22.0))
                                    .px(px(7.5))
                                    .rounded(px(5.0))
                                    .bg(chip_bg)
                                    .border_1()
                                    .border_color(border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .child(format!("{override_count} modified")),
                                    ),
                            )
                        })
                        .when_some(reset_all_control, |d, ctrl| d.child(ctrl)),
                ),
        )
        .child(if recording_id.is_some() {
            div()
                .px(px(2.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent)
                .child("Listening — press your new key combination now (Esc cancels · Backspace unbinds).")
                .into_any_element()
        } else {
            section_footnote(
                "Click any keycap to record a custom shortcut. Changes apply immediately and sync to Command Palette.",
                tokens,
            )
        });

    // ── Code Editor Keybindings (preserved from legacy keyboard page) ────
    let show_editor_keymap = query.is_empty()
        || "code editor keybindings vim emacs helix nano direct".contains(&query)
        || EditorKeymap::ALL.iter().any(|km| {
            km.label().to_lowercase().contains(&query)
                || km.description().to_lowercase().contains(&query)
        });

    let editor_keymap_section = show_editor_keymap.then(|| {
        let active_km = settings.editor_keymap;
        let km_modified = active_km != defaults.editor_keymap;
        let default_km = defaults.editor_keymap;
        let chips: Vec<AnyElement> = EditorKeymap::ALL
            .iter()
            .copied()
            .map(|km| {
                choice_chip(
                    format!("kb-editor-km-{}", km.short_label()),
                    km.label(),
                    active_km == km,
                    tokens,
                    move |this, _, cx| {
                        this.mutate_settings(|s| s.editor_keymap = km, cx);
                        this.show_toast(format!("Editor bindings: {}", km.label()), cx);
                    },
                    cx,
                )
            })
            .collect();

        section_group(
            "Code Editor Keybindings",
            Some("Switch the built-in code editor between Direct Edit, Vim, Emacs, Helix, and Nano."),
            None,
            vec![setting_row_ex(
                "Editor keymap",
                Some(active_km.description()),
                km_modified,
                km_modified.then(|| {
                    inline_reset_button(
                        "kb-editor-km-reset",
                        move |this, _, cx| {
                            this.mutate_settings(|s| s.editor_keymap = default_km, cx);
                        },
                        cx,
                    )
                }),
                tokens,
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(5.0))
                    .children(chips)
                    .into_any_element(),
            )],
            tokens,
        )
    });

    // ── Grouped shortcuts by category ────────────────────────────────────
    let mut group_order: Vec<&'static str> = Vec::new();
    let mut grouped: HashMap<&'static str, Vec<&'static ShortcutDef>> = HashMap::new();
    for def in SHORTCUT_DEFS {
        let eff = effective_binding(def, overrides);
        let disp = format_keystroke_display(eff).to_lowercase();
        let matches = query.is_empty()
            || def.label.to_lowercase().contains(&query)
            || def.group.to_lowercase().contains(&query)
            || eff.to_lowercase().contains(&query)
            || disp.contains(&query);
        if !matches {
            continue;
        }
        if !grouped.contains_key(def.group) {
            group_order.push(def.group);
        }
        grouped.entry(def.group).or_default().push(def);
    }

    let group_sections: Vec<AnyElement> = group_order
        .into_iter()
        .filter_map(|group_name| {
            let defs = grouped.remove(group_name)?;
            let rows: Vec<AnyElement> = defs
                .into_iter()
                .map(|def| {
                    let eff = effective_binding(def, overrides);
                    let is_recording = recording_id == Some(def.id);
                    let is_modified = overrides.contains_key(def.id);
                    let is_unbound = eff.trim().is_empty();
                    let is_conflict = !is_unbound
                        && binding_counts
                            .get(&(def.context, eff.trim().to_ascii_lowercase()))
                            .copied()
                            .unwrap_or(0)
                            > 1;
                    let display = format_keystroke_display(eff);
                    let def_id = def.id;

                    let keycap = div()
                        .id(SharedString::from(format!("kb-bind-{}", def.id)))
                        .h(px(26.0))
                        .min_w(px(68.0))
                        .px(px(9.0))
                        .rounded(px(5.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if is_recording {
                            accent.opacity(0.14)
                        } else if is_conflict {
                            danger.opacity(0.10)
                        } else {
                            chip_bg
                        })
                        .border_1()
                        .border_color(if is_recording {
                            accent
                        } else if is_conflict {
                            danger.opacity(0.55)
                        } else {
                            border_subtle
                        })
                        .when(!is_recording, |d| d.hover(move |s| s.bg(chip_hover)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.5))
                        .font_weight(if is_recording {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_recording {
                            accent
                        } else if is_conflict {
                            danger
                        } else if is_unbound {
                            tokens.text_faint
                        } else {
                            tokens.text
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_recording_shortcut(def_id, window, cx);
                        }))
                        .child(if is_recording {
                            "Press keys…".to_string()
                        } else {
                            display
                        });

                    div()
                        .id(SharedString::from(format!("kb-row-{}", def.id)))
                        .w_full()
                        .min_h(px(38.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(def.label),
                                )
                                .when(is_modified, |d| {
                                    d.child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(accent))
                                        .child(inline_reset_button(
                                            format!("kb-reset-{}", def.id),
                                            move |this, _, cx| {
                                                this.reset_shortcut_override(def_id, cx);
                                            },
                                            cx,
                                        ))
                                })
                                .when(is_conflict, |d| {
                                    d.child(status_indicator("Conflict", danger, tokens))
                                }),
                        )
                        .child(div().flex_none().child(keycap))
                        .into_any_element()
                })
                .collect();

            Some(section_group(group_name, None::<&str>, None, rows, tokens))
        })
        .collect();

    let empty_state = (group_sections.is_empty() && editor_keymap_section.is_none()).then(|| {
        div()
            .w_full()
            .py(px(28.0))
            .flex()
            .justify_center()
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .child(format!(
                "No shortcuts match \"{}\".",
                shell.shortcut_search_query.trim()
            ))
            .into_any_element()
    });

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(filter_bar)
        .when_some(editor_keymap_section, |d, sec| d.child(sec))
        .children(group_sections)
        .when_some(empty_state, |d, el| d.child(el))
        .into_any_element()
}
