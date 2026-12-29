//! OMP Config settings page (Apple / Geist Editorial).
//!
//! Live dynamic schema browser for all OMP settings synced with `omp config list --json`
//! and `~/.omp/agent/config.yml`, featuring a flat bottom-hairline search bar, modified-only
//! & type filter chips, hairline-separated namespace groups, and inline value editing.

use super::components::{
    choice_chip, inline_reset_button, neutral_plate_bg, recessed_bg, row_hairline,
    section_footnote, section_panel,
};
use crate::shell::ShellView;
use crate::theme::{ThemeTokens, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div,
};
use std::collections::BTreeMap;
use term_core::{AppSettings, OmpConfigEntry, OmpValueType, resolve_omp_binary};

const MAX_AUTO_EXPANDED_ROWS: usize = 160;

const TYPE_FILTERS: &[(Option<OmpValueType>, &str)] = &[
    (None, "Any"),
    (Some(OmpValueType::Boolean), "bool"),
    (Some(OmpValueType::Number), "num"),
    (Some(OmpValueType::Enum), "enum"),
    (Some(OmpValueType::String), "str"),
    (Some(OmpValueType::Array), "array"),
    (Some(OmpValueType::Record), "record"),
];

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp_ok = resolve_omp_binary(settings.agent_omp_binary.as_deref()).is_some();
    let entries = &shell.omp_live_config.entries;
    let total_count = entries.len();
    let modified_count = entries.iter().filter(|e| e.is_overridden).count();
    let query = shell.omp_all_search_query.trim().to_lowercase();
    let only_modified = shell.omp_all_only_modified;
    let type_filter = shell.omp_all_type_filter;
    let auto_expand = !query.is_empty() || only_modified || type_filter.is_some();
    let config_path = shell.omp_live_config.config_path.clone();

    let mut groups: BTreeMap<&str, Vec<&OmpConfigEntry>> = BTreeMap::new();
    let mut matched_count = 0usize;
    for entry in entries {
        if only_modified && !entry.is_overridden {
            continue;
        }
        if let Some(tf) = type_filter
            && entry.value_type != tf
        {
            continue;
        }
        if !query.is_empty()
            && !entry.key.to_lowercase().contains(&query)
            && !entry.description.to_lowercase().contains(&query)
        {
            continue;
        }
        matched_count += 1;
        groups.entry(entry.namespace.as_str()).or_default().push(entry);
    }

    let hover_bg = tokens.hover_bg;

    // Top bar: flat bottom-hairline search + Modified only chip + Type filter chips.
    let filter_bar = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(200.0))
                        .pb(px(4.0))
                        .border_b_1()
                        .border_color(tokens.border_subtle)
                        .whitespace_nowrap()
                        .child(
                            Input::new(&shell.settings_controls.omp_all_search_input)
                                .small()
                                .appearance(false)
                                .cleanable(true)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .size(px(12.0))
                                        .text_color(tokens.text_faint),
                                ),
                        ),
                )
                .child(choice_chip(
                    "omp-all-filter-modified",
                    if modified_count > 0 {
                        format!("Modified only ({modified_count})")
                    } else {
                        "Modified only".to_string()
                    },
                    only_modified,
                    tokens,
                    |this, _, cx| {
                        this.omp_all_only_modified = !this.omp_all_only_modified;
                        cx.notify();
                    },
                    cx,
                )),
        )
        .child(
            div()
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
                        .gap(px(4.5))
                        .children(TYPE_FILTERS.iter().map(|&(tf, label)| {
                            choice_chip(
                                format!("omp-all-type-{label}"),
                                label,
                                type_filter == tf,
                                tokens,
                                move |this, _, cx| {
                                    this.omp_all_type_filter = tf;
                                    cx.notify();
                                },
                                cx,
                            )
                        })),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.8))
                        .text_color(tokens.text_faint)
                        .child(format!(
                            "{matched_count} / {total_count} keys · {} groups",
                            groups.len()
                        )),
                ),
        );

    // Hairline-separated expandable namespace groups (zero card-in-card nesting).
    let mut group_els: Vec<AnyElement> = Vec::with_capacity(groups.len() * 2);
    let mut rendered_rows = 0usize;

    for (idx, (ns, items)) in groups.into_iter().enumerate() {
        if idx > 0 {
            group_els.push(row_hairline(tokens));
        }
        let ns_owned = ns.to_string();
        let ns_mod = items.iter().filter(|e| e.is_overridden).count();
        let expanded = shell.omp_all_expanded_groups.contains(ns)
            || (auto_expand && rendered_rows < MAX_AUTO_EXPANDED_ROWS);
        if expanded {
            rendered_rows += items.len();
        }
        let ns_toggle = ns_owned.clone();

        let mut group_block = div()
            .id(SharedString::from(format!("omp-ns-{ns_owned}")))
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("omp-ns-hdr-{ns_owned}")))
                    .cursor(CursorStyle::PointingHand)
                    .h(px(36.0))
                    .px(px(4.0))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.omp_all_expanded_groups.remove(&ns_toggle) {
                            this.omp_all_expanded_groups.insert(ns_toggle.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(ns_owned.clone()),
                            )
                            .when(ns_mod > 0, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.5))
                                        .child(
                                            div()
                                                .w(px(5.0))
                                                .h(px(5.0))
                                                .rounded_full()
                                                .bg(tokens.accent),
                                        )
                                        .child(
                                            div()
                                                .font_family(tokens.ui_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(tokens.text_muted)
                                                .child(format!("{ns_mod} modified")),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child(format!("{}", items.len())),
                    ),
            );

        if expanded {
            let mut entry_rows: Vec<AnyElement> = Vec::with_capacity(items.len() * 2);
            for (r_idx, entry) in items.into_iter().enumerate() {
                if r_idx > 0 {
                    entry_rows.push(row_hairline(tokens));
                }
                entry_rows.push(render_omp_dynamic_entry_row(
                    shell, entry, omp_ok, tokens, cx,
                ));
            }
            group_block = group_block.child(
                div()
                    .w_full()
                    .pl(px(18.0))
                    .pb(px(4.0))
                    .flex()
                    .flex_col()
                    .children(entry_rows),
            );
        }

        group_els.push(group_block.into_any_element());
    }

    let list_body = if total_count == 0 {
        div()
            .py(px(24.0))
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .child(if omp_ok {
                "Click Refresh to load all OMP settings from `omp config list --json`."
            } else {
                "OMP binary not found. Configure the OMP binary path under Agents & Chat."
            })
            .into_any_element()
    } else if group_els.is_empty() {
        div()
            .py(px(24.0))
            .text_size(px(12.0))
            .text_color(tokens.text_muted)
            .child("No OMP settings match the current filter.")
            .into_any_element()
    } else {
        div()
            .w_full()
            .pt(px(4.0))
            .border_t_1()
            .border_color(tokens.border_subtle.opacity(0.75))
            .flex()
            .flex_col()
            .children(group_els)
            .when(auto_expand && rendered_rows >= MAX_AUTO_EXPANDED_ROWS, |d| {
                d.child(
                    div()
                        .pt(px(8.0))
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint)
                        .child("Narrow your search or expand individual namespaces to view more matches."),
                )
            })
            .into_any_element()
    };

    let header_action = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .when_some(config_path.clone(), |el, path| {
            el.child(
                Button::new("omp-all-open-yml")
                    .ghost()
                    .xsmall()
                    .icon(IconName::FilePen)
                    .label("config.yml")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if path.is_file() {
                            this.open_file_in_viewer(path.clone(), window, cx);
                        }
                    })),
            )
        })
        .child(
            Button::new("omp-all-refresh")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .label(if shell.omp_config_loading {
                    "Loading…"
                } else {
                    "Refresh"
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.refresh_agent_config_async(window, cx);
                })),
        )
        .into_any_element();

    let mut page = div().w_full().flex().flex_col().gap(px(16.0));

    // Live status line / toast for OMP writes, resets, and validation errors.
    if let Some((msg, is_err)) = shell.omp_config_status.clone() {
        let dot_col = if is_err {
            tokens.danger
        } else {
            tokens.success
        };
        page = page.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(recessed_bg(tokens))
                .border_1()
                .border_color(if is_err {
                    tokens.danger.opacity(0.35)
                } else {
                    tokens.border_subtle
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_col))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(if is_err { tokens.danger } else { tokens.text })
                                .child(msg),
                        ),
                )
                .child(
                    Button::new("omp-all-status-dismiss")
                        .icon(IconName::X)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.omp_config_status = None;
                            cx.notify();
                        })),
                ),
        );
    }

    page = page.child(section_panel(
        "All OMP Settings",
        Some("Live schema loaded directly from `omp config list --json` and `~/.omp/agent/config.yml`. Click any value to edit or reset to default."),
        Some(header_action),
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(filter_bar)
            .child(list_body)
            .into_any_element(),
        tokens,
    ));

    if let Some(path) = config_path {
        page = page.child(section_footnote(
            format!("Config file: {}", path.display()),
            tokens,
        ));
    }

    page.into_any_element()
}

fn render_omp_dynamic_entry_row(
    shell: &ShellView,
    entry: &OmpConfigEntry,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let is_editing = shell.omp_all_editing_key.as_deref() == Some(entry.key.as_str());
    let key_for_bool = entry.key.clone();
    let key_for_edit = entry.key.clone();
    let key_for_reset = entry.key.clone();
    let key_for_save = entry.key.clone();
    let edit_val_init = entry.edit_value();
    let display_val = entry.display_value();
    let is_overridden = entry.is_overridden;
    let entry_type = entry.value_type;
    let hover_bg = tokens.hover_bg;

    let control: AnyElement = if entry_type == OmpValueType::Boolean {
        Switch::new(SharedString::from(format!("omp-dyn-sw-{}", entry.key)))
            .checked(entry.as_bool())
            .disabled(!omp_ok)
            .on_click(cx.listener(move |this, val: &bool, _, cx| {
                this.set_omp_dynamic_setting(
                    key_for_bool.clone(),
                    if *val { "true" } else { "false" }.to_string(),
                    cx,
                );
            }))
            .into_any_element()
    } else {
        let key_open = key_for_edit.clone();
        let val_open = edit_val_init.clone();
        div()
            .id(SharedString::from(format!("omp-dyn-val-{}", entry.key)))
            .cursor(CursorStyle::PointingHand)
            .max_w(px(230.0))
            .h(px(25.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .bg(if is_editing {
                neutral_plate_bg(tokens)
            } else {
                recessed_bg(tokens)
            })
            .border_1()
            .border_color(if is_editing {
                tokens.border_strong
            } else {
                tokens.border_subtle
            })
            .when(!is_editing, |d| d.hover(move |s| s.bg(hover_bg)))
            .flex()
            .items_center()
            .gap(px(5.0))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !omp_ok {
                    return;
                }
                if this.omp_all_editing_key.as_deref() == Some(key_open.as_str()) {
                    this.omp_all_editing_key = None;
                    this.omp_all_edit_error = None;
                } else {
                    this.omp_all_editing_key = Some(key_open.clone());
                    this.omp_all_edit_error = None;
                    this.settings_controls.omp_all_edit_input.update(cx, |s, cx| {
                        s.set_value(val_open.clone(), window, cx);
                    });
                    if entry_type == OmpValueType::Enum {
                        this.probe_omp_enum_async(key_open.clone(), cx);
                    }
                }
                cx.notify();
            }))
            .child(
                div()
                    .truncate()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.8))
                    .text_color(tokens.text)
                    .child(display_val),
            )
            .child(
                Icon::new(if is_editing {
                    IconName::X
                } else {
                    IconName::Pencil
                })
                .size(px(10.0))
                .text_color(tokens.text_faint),
            )
            .into_any_element()
    };

    let mut row = div()
        .w_full()
        .py(px(7.5))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.5))
                                .child(
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.6))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(entry.key.clone()),
                                )
                                .child(
                                    div()
                                        .px(px(4.5))
                                        .py(px(0.5))
                                        .rounded(px(4.0))
                                        .bg(recessed_bg(tokens))
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.4))
                                        .text_color(tokens.text_faint)
                                        .child(entry_type.short_label()),
                                )
                                .when(is_overridden, |d| {
                                    d.child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(tokens.accent),
                                    )
                                    .child(inline_reset_button(
                                        format!("omp-dyn-rst-{}", entry.key),
                                        move |this, _, cx| {
                                            this.reset_omp_dynamic_setting(
                                                key_for_reset.clone(),
                                                cx,
                                            );
                                        },
                                        cx,
                                    ))
                                }),
                        )
                        .when(!entry.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(10.8))
                                    .text_color(tokens.text_muted)
                                    .child(entry.description.clone()),
                            )
                        }),
                )
                .child(div().flex_none().child(control)),
        );

    if is_editing {
        let enum_loading = shell.omp_enum_loading_keys.contains(&entry.key);
        let enum_opts = shell
            .omp_enum_options_cache
            .get(&entry.key)
            .cloned()
            .unwrap_or_default();
        let current_raw = entry.edit_value();
        let err_msg = shell.omp_all_edit_error.clone();
        let key_save_btn = key_for_save.clone();

        row = row.child(
            div()
                .w_full()
                .pt(px(2.0))
                .pl(px(10.0))
                .border_l_2()
                .border_color(tokens.border_strong)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when(entry_type == OmpValueType::Enum && enum_loading, |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(tokens.text_faint)
                            .child("Loading allowed values…"),
                    )
                })
                .when(!enum_opts.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.5))
                            .children(enum_opts.into_iter().map(|opt| {
                                let selected = current_raw.eq_ignore_ascii_case(&opt);
                                let key_opt = key_for_save.clone();
                                let opt_val = opt.clone();
                                choice_chip(
                                    format!("omp-dyn-opt-{}-{opt}", entry.key),
                                    opt,
                                    selected,
                                    tokens,
                                    move |this, _, cx| {
                                        this.set_omp_dynamic_setting(
                                            key_opt.clone(),
                                            opt_val.clone(),
                                            cx,
                                        );
                                    },
                                    cx,
                                )
                            })),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .border_b_1()
                                .border_color(tokens.border_subtle)
                                .whitespace_nowrap()
                                .child(
                                    Input::new(&shell.settings_controls.omp_all_edit_input)
                                        .small()
                                        .appearance(false),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "omp-dyn-save-{}",
                                entry.key
                            )))
                            .primary()
                            .xsmall()
                            .label("Save")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let val = this
                                    .settings_controls
                                    .omp_all_edit_input
                                    .read(cx)
                                    .value()
                                    .to_string();
                                this.set_omp_dynamic_setting(key_save_btn.clone(), val, cx);
                            })),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "omp-dyn-cancel-{}",
                                entry.key
                            )))
                            .ghost()
                            .xsmall()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.omp_all_editing_key = None;
                                this.omp_all_edit_error = None;
                                cx.notify();
                            })),
                        ),
                )
                .when_some(err_msg, |d, msg| {
                    d.child(
                        div()
                            .text_size(px(10.8))
                            .text_color(tokens.danger)
                            .child(msg),
                    )
                }),
        );
    }

    row.into_any_element()
}
