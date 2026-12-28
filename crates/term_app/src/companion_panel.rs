use crate::file_preview_pane::language_icon_and_color;
use crate::theme::{ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, CursorStyle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use term_core::SessionCheckpointStore;

static CHECKPOINTS_SECTION_EXPANDED: AtomicBool = AtomicBool::new(true);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompanionPanelTab {
    #[default]
    Git,
    Changes,
    Files,
}

impl CompanionPanelTab {
    fn label(self) -> &'static str {
        match self {
            Self::Git => "Git",
            Self::Changes => "Changes",
            Self::Files => "Files",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Git => IconName::GitBranch,
            Self::Changes => IconName::FileDiff,
            Self::Files => IconName::Files,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanionChangesAction {
    OpenDiffReview { path: Option<String> },
    KeepFile(PathBuf),
    RejectFile(PathBuf),
    KeepAll,
    RejectAll,
    RestoreTurn(usize),
}

pub fn render_companion_tab_bar<F>(
    active: CompanionPanelTab,
    git_dirty: usize,
    agent_changes_count: usize,
    tokens: &ThemeTokens,
    on_select: F,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement
where
    F: Fn(CompanionPanelTab, &mut Window, &mut App) + 'static,
{
    let on_select = Rc::new(on_select);
    let hover_bg = tokens.hover_bg;
    let tabs = [
        (CompanionPanelTab::Git, git_dirty),
        (CompanionPanelTab::Changes, agent_changes_count),
        (CompanionPanelTab::Files, 0),
    ];

    div()
        .w_full()
        .h(px(34.0))
        .px(px(8.0))
        .flex_none()
        .border_b_1()
        .border_color(tokens.border_subtle)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .p(px(2.0))
                .rounded(px(7.0))
                .bg(tokens.pane_bg.opacity(if tokens.is_dark { 0.50 } else { 0.65 }))
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .gap(px(2.0))
                .children(tabs.into_iter().map(|(tab, count)| {
                    let is_active = active == tab;
                    let on_select = Rc::clone(&on_select);
                    div()
                        .id(SharedString::from(format!("companion-tab-{:?}", tab)))
                        .flex_1()
                        .min_w_0()
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(5.0))
                        .cursor(CursorStyle::PointingHand)
                        .when(is_active, |d| {
                            d.bg(tokens.active_bg)
                                .border_1()
                                .border_color(tokens.border_subtle)
                        })
                        .when(!is_active, |d| d.hover(move |s| s.bg(hover_bg)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.5))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            on_select(tab, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            Icon::new(tab.icon())
                                .size(px(11.0))
                                .flex_none()
                                .text_color(if is_active {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active {
                                    tokens.text
                                } else {
                                    tokens.text_muted
                                })
                                .child(tab.label()),
                        )
                        .when(count > 0, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(4.5))
                                    .rounded_full()
                                    .bg(tokens.accent.opacity(0.20))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.accent)
                                    .child(count.to_string()),
                            )
                        })
                })),
        )
        .child(
            div()
                .id("companion-panel-close")
                .w(px(21.0))
                .h(px(21.0))
                .rounded(px(5.0))
                .flex_none()
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(|w, cx| Tooltip::new("Hide Companion Panel").build(w, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    on_close(window, cx);
                    cx.stop_propagation();
                })
                .child(
                    Icon::new(IconName::X)
                        .size(px(11.5))
                        .text_color(tokens.text_muted),
                ),
        )
        .into_any_element()
}

pub fn render_agent_changes_body<F>(
    store: Option<&SessionCheckpointStore>,
    tokens: &ThemeTokens,
    on_action: F,
) -> AnyElement
where
    F: Fn(CompanionChangesAction, &mut Window, &mut App) + 'static,
{
    let Some(store) = store else {
        return div()
            .w_full()
            .flex_1()
            .min_h_0()
            .p(px(18.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(34.0))
                    .h(px(34.0))
                    .rounded_full()
                    .bg(tokens.pane_bg.opacity(0.6))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::FileDiff)
                            .size(px(16.0))
                            .text_color(tokens.text_faint),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text)
                    .child("No active Agent session"),
            )
            .child(
                div()
                    .max_w(px(240.0))
                    .text_center()
                    .text_size(px(11.0))
                    .text_color(tokens.text_muted)
                    .child("Focus an Agent pane to review its edits and turn checkpoints"),
            )
            .into_any_element();
    };

    let on_action = Rc::new(on_action);
    let hover_bg = tokens.hover_bg;
    let (file_count, added_lines, removed_lines) = store.total_unreviewed_stats();
    let has_reviews = file_count > 0;

    let open_diff_cb = Rc::clone(&on_action);
    let keep_all_cb = Rc::clone(&on_action);
    let reject_all_cb = Rc::clone(&on_action);

    let summary_bar = div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .flex_none()
        .border_b_1()
        .border_color(tokens.border_subtle)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(format!(
                                    "{file_count} {}",
                                    if file_count == 1 { "file" } else { "files" }
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(tokens.text_faint)
                                .child("·"),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(rgb_hex(0x5EB878))
                                .child(format!("+{added_lines}")),
                        )
                        .child(
                            div()
                                .font_family(tokens.ui_mono.clone())
                                .text_size(px(10.5))
                                .text_color(rgb_hex(0xE06C75))
                                .child(format!("−{removed_lines}")),
                        ),
                )
                .child(
                    Button::new("companion-open-diff")
                        .icon(IconName::FileDiff)
                        .label("Open Diff")
                        .xsmall()
                        .outline()
                        .disabled(!has_reviews)
                        .on_click(move |_, window, cx| {
                            open_diff_cb(
                                CompanionChangesAction::OpenDiffReview { path: None },
                                window,
                                cx,
                            );
                        }),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    Button::new("companion-keep-all")
                        .icon(IconName::Check)
                        .label("Keep All")
                        .xsmall()
                        .primary()
                        .disabled(!has_reviews)
                        .on_click(move |_, window, cx| {
                            keep_all_cb(CompanionChangesAction::KeepAll, window, cx);
                        }),
                )
                .child(
                    Button::new("companion-reject-all")
                        .icon(IconName::X)
                        .label("Reject All")
                        .xsmall()
                        .danger()
                        .disabled(!has_reviews)
                        .on_click(move |_, window, cx| {
                            reject_all_cb(CompanionChangesAction::RejectAll, window, cx);
                        }),
                ),
        );

    let review_rows: Vec<AnyElement> = store
        .reviews
        .iter()
        .enumerate()
        .map(|(idx, (rel_path, review))| {
            let path_str = rel_path.to_string_lossy().into_owned();
            let (file_name, parent_dir) = split_path_parts(rel_path);
            let (icon_name, icon_color) = language_icon_and_color(&file_name, tokens);
            let hunks = review.hunks();
            let hunk_count = hunks.len();
            let (added, removed) = review.stats();

            let open_cb = Rc::clone(&on_action);
            let keep_cb = Rc::clone(&on_action);
            let reject_cb = Rc::clone(&on_action);
            let open_path = path_str.clone();
            let keep_path = rel_path.clone();
            let reject_path = rel_path.clone();

            div()
                .id(SharedString::from(format!("companion-review-{idx}-{path_str}")))
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .cursor(CursorStyle::PointingHand)
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .on_click(move |_, window, cx| {
                    open_cb(
                        CompanionChangesAction::OpenDiffReview {
                            path: Some(open_path.clone()),
                        },
                        window,
                        cx,
                    );
                })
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
                                .gap(px(5.0))
                                .child(
                                    Icon::new(icon_name)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(icon_color),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.text)
                                        .child(file_name),
                                )
                                .when(review.created, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .px(px(4.0))
                                            .rounded(px(3.0))
                                            .bg(rgb_hex(0x5EB878).opacity(0.16))
                                            .text_size(px(8.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb_hex(0x5EB878))
                                            .child("NEW"),
                                    )
                                })
                                .when(review.deleted, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .px(px(4.0))
                                            .rounded(px(3.0))
                                            .bg(rgb_hex(0xE06C75).opacity(0.16))
                                            .text_size(px(8.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb_hex(0xE06C75))
                                            .child("DEL"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .pl(px(17.0))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .when(!parent_dir.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(10.0))
                                            .text_color(tokens.text_faint)
                                            .child(parent_dir),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .px(px(4.5))
                                        .rounded_full()
                                        .bg(tokens.pane_header_bg)
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(9.0))
                                        .text_color(tokens.text_muted)
                                        .child(format!(
                                            "{hunk_count} {}",
                                            if hunk_count == 1 { "hunk" } else { "hunks" }
                                        )),
                                )
                                .when(added > 0, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(rgb_hex(0x5EB878))
                                            .child(format!("+{added}")),
                                    )
                                })
                                .when(removed > 0, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(rgb_hex(0xE06C75))
                                            .child(format!("−{removed}")),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("companion-keep-{idx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("Keep file changes").build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    keep_cb(
                                        CompanionChangesAction::KeepFile(keep_path.clone()),
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })
                                .child(
                                    Icon::new(IconName::Check)
                                        .size(px(11.5))
                                        .text_color(rgb_hex(0x5EB878)),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("companion-reject-{idx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("Reject and revert file").build(w, cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    reject_cb(
                                        CompanionChangesAction::RejectFile(reject_path.clone()),
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(11.5))
                                        .text_color(rgb_hex(0xE06C75)),
                                ),
                        ),
                )
                .into_any_element()
        })
        .collect();

    let checkpoints_open = CHECKPOINTS_SECTION_EXPANDED.load(Ordering::Relaxed);
    let checkpoint_count = store.checkpoints.len();

    let checkpoints_header = div()
        .id("companion-checkpoints-toggle")
        .w_full()
        .mt(px(8.0))
        .h(px(26.0))
        .px(px(10.0))
        .border_t_1()
        .border_color(tokens.border_subtle)
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hover_bg))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .on_click(|_, window, _| {
            CHECKPOINTS_SECTION_EXPANDED.fetch_xor(true, Ordering::Relaxed);
            window.refresh();
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    Icon::new(if checkpoints_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(11.0))
                    .text_color(tokens.text_faint),
                )
                .child(
                    Icon::new(IconName::Clock)
                        .size(px(11.5))
                        .text_color(tokens.text_muted),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text_muted)
                        .child("Turn Checkpoints"),
                ),
        )
        .child(
            div()
                .px(px(5.0))
                .rounded_full()
                .bg(tokens.pane_header_bg)
                .font_family(tokens.ui_mono.clone())
                .text_size(px(9.5))
                .text_color(tokens.text_faint)
                .child(checkpoint_count.to_string()),
        );

    let checkpoint_rows: Vec<AnyElement> = if checkpoints_open {
        store
            .checkpoints
            .iter()
            .rev()
            .map(|cp| {
                let turn_idx = cp.turn_idx;
                let file_n = cp.files.len();
                let label = if cp.label.trim().is_empty() {
                    "Agent edits".to_string()
                } else {
                    cp.label.trim().to_string()
                };
                let restore_cb = Rc::clone(&on_action);

                div()
                    .id(SharedString::from(format!("companion-cp-{turn_idx}")))
                    .mx(px(8.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(tokens.pane_bg.opacity(0.45))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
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
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.accent)
                                            .child(format!("Turn #{turn_idx}")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .child(label),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_faint)
                                    .child(format!(
                                        "{file_n} {}",
                                        if file_n == 1 { "file" } else { "files" }
                                    )),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("companion-restore-{turn_idx}")))
                            .icon(IconName::RotateCcw)
                            .label("Restore")
                            .xsmall()
                            .ghost()
                            .tooltip("Restore files to before this turn")
                            .on_click(move |_, window, cx| {
                                restore_cb(
                                    CompanionChangesAction::RestoreTurn(turn_idx),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    } else {
        Vec::new()
    };

    let scroll_body = div()
        .id("companion-agent-changes-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py(px(6.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .when(review_rows.is_empty(), |d| {
            d.child(
                div()
                    .mx(px(8.0))
                    .mt(px(4.0))
                    .p(px(12.0))
                    .rounded(px(8.0))
                    .bg(tokens.pane_bg.opacity(0.4))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Icon::new(IconName::Check)
                            .size(px(15.0))
                            .text_color(rgb_hex(0x5EB878)),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text_muted)
                            .child("No unreviewed agent edits"),
                    ),
            )
        })
        .children(review_rows)
        .child(checkpoints_header)
        .when(checkpoints_open && checkpoint_rows.is_empty(), |d| {
            d.child(
                div()
                    .mx(px(10.0))
                    .py(px(6.0))
                    .text_size(px(10.5))
                    .text_color(tokens.text_faint)
                    .child("Checkpoints are saved automatically when the agent edits files."),
            )
        })
        .when(checkpoints_open && !checkpoint_rows.is_empty(), |d| {
            d.child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .children(checkpoint_rows),
            )
        });

    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(summary_bar)
        .child(scroll_body)
        .into_any_element()
}

fn split_path_parts(path: &Path) -> (String, String) {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let parent = path
        .parent()
        .and_then(|d| d.to_str())
        .filter(|d| !d.is_empty() && *d != ".")
        .unwrap_or("")
        .to_string();
    (file_name, parent)
}
