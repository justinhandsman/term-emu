use crate::views::settings_studio;
use crate::workspace_view::{
    LayoutsModalTab, OverlayKind, PaletteAction, PaletteCategory, PaletteEntry, WorkspaceView,
    build_palette_entries,
};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _, frame_shadows};
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Status as _, status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Axis, Context, Focusable as _, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, PathPromptOptions, SharedString, StatefulInteractiveElement,
    Styled, Window, deferred, div, relative,
};
use crate::theme::px;
use term_core::{LayoutPaneTemplate, SavedWorkspaceLayout, now_unix_ms};

pub fn render_overlay(
    workspace: &WorkspaceView,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> Option<AnyElement> {
    let bt = BezelTheme::of(cx).clone();
    let content = match &workspace.overlay {
        OverlayKind::None => return None,
        OverlayKind::NewSpace {
            create_worktree,
            connect_ssh,
            error,
        } => render_new_space_modal(
            workspace,
            *create_worktree,
            *connect_ssh,
            error.as_deref(),
            &bt,
            window,
            cx,
        ),
        OverlayKind::CommandPalette { selected_idx } => {
            render_command_palette(workspace, *selected_idx, &bt, cx)
        }
        OverlayKind::Notifications => render_notifications_popover(workspace, &bt, cx),
        OverlayKind::Settings => settings_studio::render_settings_studio(workspace, window, cx),
        OverlayKind::LayoutsModal { active_tab } => {
            render_layouts_modal(workspace, *active_tab, &bt, window, cx)
        }
    };

    Some(deferred(content).with_priority(1).into_any_element())
}

fn render_new_space_modal(
    workspace: &WorkspaceView,
    create_worktree: bool,
    connect_ssh: bool,
    error: Option<&str>,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let dir_label = if connect_ssh {
        "Remote Directory (optional)"
    } else {
        "Working Directory"
    };
    let hover_bg = bt.element_hover;

    div()
        .id("modal-backdrop-new-space")
        .key_context("Overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_overlay(window, cx);
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .id("modal-new-space-card")
                .w(px(444.0))
                .max_w(relative(0.92))
                .rounded(px(BezelTheme::surface_radius()))
                .bg(bt.surface_dialog)
                .border_1()
                .border_color(bt.border)
                .shadow(frame_shadows())
                .font_family(bt.font_sans.clone())
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Header
                .child(
                    div()
                        .h(px(44.0))
                        .px(px(16.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    bicons::icon(glyph::Layers)
                                        .size(px(14.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_style(TextStyle::Headline)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("New Space"),
                                ),
                        )
                        .child(
                            div()
                                .id("new-space-close-x")
                                .size(px(24.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_overlay(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(13.0))
                                        .text_color(bt.text_muted),
                                ),
                        ),
                )
                // Body
                .child(
                    div()
                        .w_full()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(bezel_field_row(
                            "Space Name",
                            None,
                            false,
                            workspace.new_space_name_input.focus_handle(cx).is_focused(window),
                            workspace.new_space_name_input.clone().into_any_element(),
                            None,
                            bt,
                        ))
                        .child(bezel_field_row(
                            dir_label,
                            None,
                            false,
                            workspace.new_space_dir_input.focus_handle(cx).is_focused(window),
                            workspace.new_space_dir_input.clone().into_any_element(),
                            (!connect_ssh).then(|| {
                                bt.button("Browse…", ButtonStyle::Secondary, None)
                                    .id("new-space-browse-dir")
                                    .h(px(32.0))
                                    .flex_none()
                                    .on_click(cx.listener(|_this, _, _, cx| {
                                        let rx = cx.prompt_for_paths(PathPromptOptions {
                                            files: false,
                                            directories: true,
                                            multiple: false,
                                            prompt: Some("Choose Workspace Folder".into()),
                                        });
                                        cx.spawn(async move |this, cx| {
                                            if let Ok(Ok(Some(paths))) = rx.await
                                                && let Some(chosen) = paths.into_iter().next()
                                            {
                                                let path_str = chosen.display().to_string();
                                                let basename = chosen
                                                    .file_name()
                                                    .and_then(|n| n.to_str())
                                                    .filter(|s| !s.is_empty())
                                                    .map(str::to_string);
                                                let _ = this.update(cx, |ws, cx| {
                                                    let OverlayKind::NewSpace {
                                                        connect_ssh: false,
                                                        error,
                                                        ..
                                                    } = &mut ws.overlay
                                                    else {
                                                        return;
                                                    };
                                                    *error = None;
                                                    ws.new_space_dir_input.update(
                                                        cx,
                                                        |input, cx| {
                                                            input.set_value(path_str, cx);
                                                        },
                                                    );
                                                    if let Some(folder_name) = basename {
                                                        ws.new_space_name_input.update(
                                                            cx,
                                                            |input, cx| {
                                                                if input.value().trim().is_empty() {
                                                                    input.set_value(
                                                                        folder_name,
                                                                        cx,
                                                                    );
                                                                }
                                                            },
                                                        );
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                        cx.stop_propagation();
                                    }))
                                    .into_any_element()
                            }),
                            bt,
                        ))
                        // Remote SSH toggle
                        .child(
                            div()
                                .w_full()
                                .pt(px(10.0))
                                .border_t_1()
                                .border_color(bt.border_faint)
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(7.0))
                                                .child(
                                                    bicons::icon(glyph::Server)
                                                        .size(px(13.5))
                                                        .text_color(bt.text_muted),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(bt.text)
                                                        .child("Connect via Remote SSH"),
                                                ),
                                        )
                                        .child(
                                            bt.toggle(connect_ssh)
                                                .id("new-space-ssh-toggle")
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.toggle_new_space_ssh(window, cx);
                                                    cx.stop_propagation();
                                                })),
                                        ),
                                )
                                .when(connect_ssh, |el| {
                                    el.child(bezel_field_row(
                                        "SSH Host",
                                        Some("user@host or ~/.ssh/config alias"),
                                        true,
                                        workspace
                                            .new_space_ssh_host_input
                                            .focus_handle(cx)
                                            .is_focused(window),
                                        workspace
                                            .new_space_ssh_host_input
                                            .clone()
                                            .into_any_element(),
                                        None,
                                        bt,
                                    ))
                                }),
                        )
                        // Git worktree toggle (local only)
                        .when(!connect_ssh, |el| {
                            el.child(
                                div()
                                    .w_full()
                                    .pt(px(10.0))
                                    .border_t_1()
                                    .border_color(bt.border_faint)
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        bicons::icon(glyph::GitBranch)
                                                            .size(px(13.5))
                                                            .text_color(bt.text_muted),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(bt.text)
                                                            .child("Create Isolated Git Worktree"),
                                                    ),
                                            )
                                            .child(
                                                bt.toggle(create_worktree)
                                                    .id("new-space-worktree-toggle")
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.toggle_new_space_worktree(window, cx);
                                                        cx.stop_propagation();
                                                    })),
                                            ),
                                    )
                                    .when(create_worktree, |inner| {
                                        inner.child(bezel_field_row(
                                            "Branch Name",
                                            Some("creates sibling worktree directory"),
                                            true,
                                            workspace
                                                .new_space_branch_input
                                                .focus_handle(cx)
                                                .is_focused(window),
                                            workspace
                                                .new_space_branch_input
                                                .clone()
                                                .into_any_element(),
                                            None,
                                            bt,
                                        ))
                                    }),
                            )
                        })
                        .when_some(error, |el, message| {
                            el.child(bt.error_strip(message.to_string()).mt(px(0.0)))
                        }),
                )
                // Recessed Footer
                .child(
                    div()
                        .w_full()
                        .px(px(16.0))
                        .py(px(11.0))
                        .bg(bt.band)
                        .border_t_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child("Tab to switch · Enter to create"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    bt.button("Cancel", ButtonStyle::Secondary, None)
                                        .id("new-space-cancel")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_overlay(window, cx);
                                            cx.stop_propagation();
                                        })),
                                )
                                .child(
                                    bt.button("Create Space", ButtonStyle::Prominent, None)
                                        .id("new-space-confirm")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.submit_new_space(window, cx);
                                            cx.stop_propagation();
                                        })),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn bezel_field_row(
    label: &str,
    hint: Option<&str>,
    highlighted: bool,
    focused: bool,
    input: AnyElement,
    trailing: Option<AnyElement>,
    bt: &BezelTheme,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text_muted)
                        .child(label.to_string()),
                )
                .when_some(hint, |el, h| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child(h.to_string()),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(BezelTheme::button_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(if focused {
                            bt.ring
                        } else if highlighted {
                            bt.border_strong
                        } else {
                            bt.border
                        })
                        .flex()
                        .items_center()
                        .child(input),
                )
                .when_some(trailing, |el, extra| el.child(extra)),
        )
}

fn palette_section_label(entry: &PaletteEntry) -> &'static str {
    match entry.category {
        PaletteCategory::Space | PaletteCategory::Tab => "Spaces & Tabs",
        PaletteCategory::File => "Files",
        PaletteCategory::Command => match &entry.action {
            PaletteAction::NewAgent(_) => "Agents",
            PaletteAction::OpenDiffSplit
            | PaletteAction::OpenFileExplorerSplit
            | PaletteAction::OpenWorktreesSplit
            | PaletteAction::OpenKanbanSplit
            | PaletteAction::OpenDesignStudioSplit
            | PaletteAction::OpenWhiteboardSplit
            | PaletteAction::OpenApiClientSplit
            | PaletteAction::OpenDbClientSplit
            | PaletteAction::OpenMarkdownSplit
            | PaletteAction::OpenBrowserSplit
            | PaletteAction::OpenScmSplit
            | PaletteAction::OpenCodeEditorSplit
            | PaletteAction::OpenProjectSearchSplit
            | PaletteAction::OpenInboxSplit
            | PaletteAction::OpenAutomationsSplit => "Views",
            PaletteAction::OpenExtension(_) => "Extensions",
            _ => "Commands",
        },
    }
}

fn render_command_palette(
    workspace: &WorkspaceView,
    selected_idx: usize,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let query = workspace.palette_input.read(cx).value().to_string();
    let entries = build_palette_entries(workspace, &query, cx);
    let clamped_selected = if entries.is_empty() {
        0
    } else {
        selected_idx.min(entries.len() - 1)
    };

    // Keep 1:1 direct-child index alignment with `entries` so `scroll_to_item(selected_idx)`
    // always scrolls to the exact selected entry while grouping under tracked uppercase headers.
    let mut last_section: Option<&'static str> = None;
    let rows: Vec<AnyElement> = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let is_selected = index == clamped_selected;
            let section = palette_section_label(&entry);
            let show_header = last_section != Some(section);
            let is_first_section = last_section.is_none();
            last_section = Some(section);
            let action = entry.action.clone();
            let row_el =
                render_palette_row(index, &entry, is_selected, bt, cx, move |this, window, cx| {
                    this.execute_palette_action(action.clone(), window, cx);
                });
            if show_header {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .child(
                        div()
                            .px(px(9.0))
                            .pt(if is_first_section { px(4.0) } else { px(9.0) })
                            .pb(px(3.0))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper(section)),
                    )
                    .child(row_el)
                    .into_any_element()
            } else {
                row_el
            }
        })
        .collect();

    div()
        .id("modal-backdrop-palette")
        .key_context("Overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .justify_center()
        .pt(px(72.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_overlay(window, cx);
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .id("command-palette-card")
                .w(px(540.0))
                .max_w(relative(0.92))
                .max_h(px(444.0))
                .rounded(px(BezelTheme::surface_radius()))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(bt.border)
                .shadow(frame_shadows())
                .font_family(bt.font_sans.clone())
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Clean search row
                .child(
                    div()
                        .w_full()
                        .h(px(44.0))
                        .px(px(14.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .child(
                            bicons::icon(glyph::Search)
                                .size(px(15.0))
                                .text_color(bt.text_faint),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(26.0))
                                .child(workspace.palette_input.clone()),
                        )
                        .child(popover::kbd_hint(bt, "Esc")),
                )
                // Results list wrapped in Bezel overlay scrollbar Viewport
                .child(
                    scroll::Viewport::new(
                        "palette-results-viewport",
                        div()
                            .id("palette-results")
                            .w_full()
                            .max_h(px(358.0))
                            .p(px(5.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.5))
                            .children(if rows.is_empty() {
                                vec![
                                    div()
                                        .px(px(12.0))
                                        .py(px(20.0))
                                        .text_size(px(12.5))
                                        .text_color(bt.text_muted)
                                        .child("No matching commands, spaces, or tabs")
                                        .into_any_element(),
                                ]
                            } else {
                                rows
                            }),
                        Axis::Vertical,
                    )
                    .track_scroll(&workspace.palette_scroll_handle)
                    .fill(),
                )
                // Recessed Bezel keyboard hints footer
                .child(
                    div()
                        .w_full()
                        .px(px(12.0))
                        .py(px(7.0))
                        .bg(bt.band)
                        .border_t_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .child(popover::key_hint_pair(
                            bt,
                            glyph::ArrowUp,
                            glyph::ArrowDown,
                            "Navigate",
                        ))
                        .child(popover::key_hint_text(bt, "↵", "Run"))
                        .child(popover::key_hint_text(bt, "esc", "Close")),
                ),
        )
        .into_any_element()
}

fn render_palette_row(
    index: usize,
    entry: &PaletteEntry,
    selected: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
    on_run: impl Fn(&mut WorkspaceView, &mut gpui::Window, &mut Context<WorkspaceView>) + 'static,
) -> AnyElement {
    let category_glyph = match entry.category {
        PaletteCategory::Command => glyph::Command,
        PaletteCategory::File => glyph::FileText,
        PaletteCategory::Space => glyph::Folder,
        PaletteCategory::Tab => glyph::Terminal,
    };
    let hover_bg = bt.element_hover;

    popover::menu_row(bt, selected, None)
        .id(("palette-row", index))
        .w_full()
        .justify_between()
        .when(!selected, |row| row.hover(move |s| s.bg(hover_bg)))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_run(this, window, cx);
            cx.stop_propagation();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.0))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(
                    bicons::icon(category_glyph)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(if selected { bt.text } else { bt.text_muted }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(280.0))
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if selected { bt.text } else { bt.text.opacity(0.9) })
                        .child(entry.label.clone()),
                )
                .when_some(entry.detail.clone(), |el, detail| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(bt.text_faint)
                            .child(detail),
                    )
                }),
        )
        .when_some(entry.shortcut.clone(), |el, shortcut| {
            el.child(popover::kbd_hint(bt, shortcut).flex_none())
        })
        .into_any_element()
}

fn format_relative_time(timestamp_ms: u64, now_ms: u64) -> String {
    let elapsed_secs = now_ms.saturating_sub(timestamp_ms) / 1000;
    if elapsed_secs < 10 {
        "just now".to_string()
    } else if elapsed_secs < 60 {
        format!("{elapsed_secs}s ago")
    } else if elapsed_secs < 3600 {
        format!("{}m ago", elapsed_secs / 60)
    } else if elapsed_secs < 86_400 {
        format!("{}h ago", elapsed_secs / 3600)
    } else {
        format!("{}d ago", elapsed_secs / 86_400)
    }
}

fn render_notifications_popover(
    workspace: &WorkspaceView,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    let unread_count = workspace.activity.unread_count();
    let now_ms = now_unix_ms();
    let items: Vec<AnyElement> = workspace
        .activity
        .notifications()
        .iter()
        .map(|notif| {
            let pane_id = notif.pane_id;
            let notif_key = notif.id.as_u64_pair().0;
            let notif_group = SharedString::from(format!("notif-row-grp-{notif_key}"));
            let header = notif
                .title
                .clone()
                .unwrap_or_else(|| "Terminal Attention".to_string());
            let body = notif.message.clone();
            let rel_time = format_relative_time(notif.timestamp_ms, now_ms);
            let unread = !notif.read;

            div()
                .id(("notif-item", notif_key))
                .group(notif_group.clone())
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(BezelTheme::button_radius()))
                .when(unread, |el| el.bg(bt.element_hover))
                .hover(move |s| s.bg(if unread { active_bg } else { hover_bg }))
                .flex()
                .items_start()
                .gap(px(9.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.jump_to_pane(pane_id, window, cx);
                    this.close_overlay(window, cx);
                    cx.stop_propagation();
                }))
                .child(div().flex_none().mt(px(5.0)).child(status_dot(if unread {
                    bt.warning
                } else {
                    bt.text_faint
                })))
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
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .child(header),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .font_family(bt.font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text_faint)
                                                .whitespace_nowrap()
                                                .child(rel_time),
                                        )
                                        .when(unread_count > 0, |el| {
                                            if unread {
                                                el.child(
                                                    div()
                                                        .id(("notif-mark-read", notif_key))
                                                        .size(px(18.0))
                                                        .rounded(px(4.5))
                                                        .flex_none()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .opacity(0.0)
                                                        .group_hover(notif_group, |s| {
                                                            s.opacity(1.0)
                                                        })
                                                        .hover(move |s| s.bg(active_bg))
                                                        .tooltip(|window, cx| {
                                                            Tooltip::text(
                                                                "Mark as read",
                                                                window,
                                                                cx,
                                                            )
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.activity.mark_focused(pane_id);
                                                                cx.notify();
                                                                cx.stop_propagation();
                                                            },
                                                        ))
                                                        .child(
                                                            bicons::icon(glyph::Check)
                                                                .size(px(10.5))
                                                                .text_color(bt.text_muted),
                                                        ),
                                                )
                                            } else {
                                                el.child(div().size(px(18.0)).flex_none())
                                            }
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(bt.text_muted)
                                .child(body),
                        ),
                )
                .into_any_element()
        })
        .collect();

    div()
        .id("popover-backdrop-notifs")
        .key_context("Overlay")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_overlay(window, cx);
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .id("popover-notifs-card")
                .absolute()
                .top(px(44.0))
                .right(px(12.0))
                .w(px(344.0))
                .max_h(px(410.0))
                .rounded(px(BezelTheme::surface_radius()))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(bt.border)
                .shadow(frame_shadows())
                .font_family(bt.font_sans.clone())
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex_none()
                        .py(px(6.0))
                        .px(px(13.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    bicons::icon(glyph::Bell)
                                        .size(px(13.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Notifications"),
                                )
                                .child(div().flex_1())
                                .child(
                                    bt.button("Open Inbox", ButtonStyle::Ghost, None)
                                        .id("open-notification-inbox")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_notification_inbox(window, cx);
                                            cx.stop_propagation();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when(unread_count > 0, |el| {
                                    el.child(
                                        bt.button("Mark all read", ButtonStyle::Ghost, None)
                                            .id("mark-all-read-notifs-btn")
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.activity.mark_all_read();
                                                cx.notify();
                                                cx.stop_propagation();
                                            })),
                                    )
                                })
                                .child(
                                    bt.button(format!("Clear all ({})", items.len()), ButtonStyle::Ghost, None)
                                        .id("clear-notifs-btn")
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.activity.clear_notifications();
                                            cx.notify();
                                            cx.stop_propagation();
                                        })),
                                ),
                        ),
                )
                .child(
                    scroll::Viewport::new(
                        "notifs-scroll-viewport",
                        div()
                            .id("notifs-scroll")
                            .w_full()
                            .max_h(px(322.0))
                            .p(px(5.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(if items.is_empty() {
                                vec![
                                    bt.empty_state(
                                        glyph::Check,
                                        "All caught up",
                                        "No attention alerts yet.",
                                    )
                                    .into_any_element(),
                                ]
                            } else {
                                items
                            }),
                        Axis::Vertical,
                    )
                    .track_scroll(&workspace.notifications_scroll_handle)
                    .fill(),
                ),
        )
        .into_any_element()
}

fn render_layouts_modal(
    workspace: &WorkspaceView,
    active_tab: LayoutsModalTab,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let active_space_label = workspace
        .model
        .active_space()
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "Workspace".to_string());

    let layouts_count = workspace.layouts_list.len();
    let tasks_count = workspace.quick_tasks.len();
    let tmux_count = workspace.tmux_sessions.len();

    let body_children: Vec<AnyElement> = match active_tab {
        LayoutsModalTab::Layouts => render_layouts_tab_content(workspace, bt, window, cx),
        LayoutsModalTab::QuickTasks => render_quick_tasks_tab_content(workspace, bt, cx),
        LayoutsModalTab::Tmux => render_tmux_tab_content(workspace, bt, cx),
    };

    let tab_pill = |id: &'static str,
                    label: String,
                    tab: LayoutsModalTab,
                    icon_glyph: &'static [u8]| {
        let selected = active_tab == tab;
        div()
            .id(id)
            .h(px(28.0))
            .px(px(11.0))
            .rounded(px(BezelTheme::control_radius()))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .when(selected, |el| {
                el.bg(bt.accent.opacity(0.16))
                    .border_1()
                    .border_color(bt.accent.opacity(0.45))
            })
            .when(!selected, |el| {
                el.border_1()
                    .border_color(gpui::transparent_black())
                    .hover(move |s| s.bg(hover_bg))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_layouts_modal_tab(tab, cx);
                cx.stop_propagation();
            }))
            .child(
                bicons::icon(icon_glyph)
                    .size(px(12.5))
                    .text_color(if selected { bt.accent } else { bt.text_muted }),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if selected { bt.text } else { bt.text_muted })
                    .child(label),
            )
    };

    div()
        .id("modal-backdrop-layouts")
        .key_context("Overlay")
        .absolute()
        .inset_0()
        .occlude()
        .bg(bt.scrim())
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.close_overlay(window, cx);
                cx.stop_propagation();
            }),
        )
        .child(
            div()
                .id("modal-layouts-card")
                .w(px(620.0))
                .max_w(relative(0.92))
                .h(px(510.0))
                .max_h(relative(0.86))
                .rounded(px(BezelTheme::surface_radius()))
                .bg(bt.surface_dialog)
                .border_1()
                .border_color(bt.border)
                .shadow(frame_shadows())
                .font_family(bt.font_sans.clone())
                .overflow_hidden()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Header
                .child(
                    div()
                        .h(px(46.0))
                        .px(px(16.0))
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .min_w_0()
                                .child(
                                    bicons::icon(glyph::Columns2)
                                        .size(px(14.5))
                                        .text_color(bt.accent),
                                )
                                .child(
                                    div()
                                        .text_style(TextStyle::Headline)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Workspace Launcher"),
                                )
                                .child(bt.badge(active_space_label)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bt.button("Refresh", ButtonStyle::Ghost, None)
                                        .id("layouts-modal-refresh")
                                        .h(px(24.0))
                                        .px(px(8.0))
                                        .text_size(px(11.5))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_layouts_modal_data(cx);
                                            cx.stop_propagation();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("layouts-modal-close-x")
                                        .size(px(24.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_overlay(window, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            bicons::icon(glyph::X)
                                                .size(px(13.0))
                                                .text_color(bt.text_muted),
                                        ),
                                ),
                        ),
                )
                // Tab bar
                .child(
                    div()
                        .w_full()
                        .px(px(16.0))
                        .py(px(8.0))
                        .bg(bt.band)
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(tab_pill(
                            "layouts-tab-layouts",
                            format!("Layouts ({layouts_count})"),
                            LayoutsModalTab::Layouts,
                            glyph::Columns2,
                        ))
                        .child(tab_pill(
                            "layouts-tab-tasks",
                            format!("Quick Tasks ({tasks_count})"),
                            LayoutsModalTab::QuickTasks,
                            glyph::Zap,
                        ))
                        .child(tab_pill(
                            "layouts-tab-tmux",
                            format!("Tmux ({tmux_count})"),
                            LayoutsModalTab::Tmux,
                            glyph::Terminal,
                        )),
                )
                // Scrollable body (Viewport::fill() directly inside flex_col with flex_1().min_h_0() child)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            scroll::Viewport::new(
                                "layouts-modal-viewport",
                                div()
                                    .id("layouts-modal-scroll")
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .p(px(14.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .children(body_children),
                                Axis::Vertical,
                            )
                            .track_scroll(&workspace.layouts_scroll_handle)
                            .fill(),
                        ),
                )
                // Recessed footer
                .child(
                    div()
                        .w_full()
                        .px(px(16.0))
                        .py(px(8.0))
                        .bg(bt.band)
                        .border_t_1()
                        .border_color(bt.border_faint)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child("Custom layouts saved to .term-emu/layouts.json"),
                        )
                        .child(popover::key_hint_text(bt, "esc", "Close")),
                ),
        )
        .into_any_element()
}

fn render_layouts_tab_content(
    workspace: &WorkspaceView,
    bt: &BezelTheme,
    window: &Window,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let mut items: Vec<AnyElement> = Vec::new();
    let input_focused = workspace.layouts_name_input.focus_handle(cx).is_focused(window);

    // Inline Save Current Tab as Layout bar
    items.push(
        div()
            .w_full()
            .p(px(11.0))
            .rounded(px(BezelTheme::control_radius() + 2.0))
            .bg(bt.band)
            .border_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("Save Current Tab as Layout"),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(bt.text_faint)
                            .child("Captures exact split ratios & pane types"),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(BezelTheme::button_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(if input_focused { bt.ring } else { bt.border })
                            .flex()
                            .items_center()
                            .child(workspace.layouts_name_input.clone()),
                    )
                    .child(
                        bt.button("Save", ButtonStyle::Prominent, None)
                            .id("save-current-layout-btn")
                            .h(px(30.0))
                            .flex_none()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_current_tab_as_layout(window, cx);
                                cx.stop_propagation();
                            })),
                    ),
            )
            .when_some(workspace.layouts_status.clone(), |el, msg| {
                el.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.accent)
                        .child(msg),
                )
            })
            .into_any_element(),
    );

    if workspace.layouts_loading && workspace.layouts_list.is_empty() {
        items.push(
            div()
                .py(px(20.0))
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child("Loading saved layouts…")
                .into_any_element(),
        );
        return items;
    }

    let builtins: Vec<&SavedWorkspaceLayout> = workspace
        .layouts_list
        .iter()
        .filter(|l| l.builtin)
        .collect();
    let customs: Vec<&SavedWorkspaceLayout> = workspace
        .layouts_list
        .iter()
        .filter(|l| !l.builtin)
        .collect();

    if !customs.is_empty() {
        items.push(
            div()
                .pt(px(4.0))
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_faint)
                .child(popover::tracked_upper("Saved Custom Layouts"))
                .into_any_element(),
        );
        for (idx, layout) in customs.into_iter().enumerate() {
            items.push(render_layout_card(layout, idx, true, bt, cx));
        }
    }

    items.push(
        div()
            .pt(px(4.0))
            .text_size(px(10.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(bt.text_faint)
            .child(popover::tracked_upper("Built-in Presets"))
            .into_any_element(),
    );
    for (idx, layout) in builtins.into_iter().enumerate() {
        items.push(render_layout_card(layout, idx, false, bt, cx));
    }

    items
}

fn render_layout_card(
    layout: &SavedWorkspaceLayout,
    idx: usize,
    is_custom: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let mut panes: Vec<LayoutPaneTemplate> = Vec::new();
    layout.root.collect_templates(&mut panes);
    let layout_for_apply = layout.clone();
    let layout_id_for_delete = layout.id.clone();
    let hover_bg = bt.element_hover;

    div()
        .id((
            if is_custom {
                "custom-layout-card"
            } else {
                "builtin-layout-card"
            },
            idx,
        ))
        .w_full()
        .p(px(11.0))
        .rounded(px(BezelTheme::control_radius() + 2.0))
        .bg(bt.surface_overlay)
        .border_1()
        .border_color(bt.border_faint)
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
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(layout.name.clone()),
                        )
                        .child(bt.badge(if layout.builtin { "Built-in" } else { "Custom" })),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(bt.text_muted)
                        .child(layout.description.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .pt(px(2.0))
                        .children(panes.into_iter().map(|tpl| {
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(bt.band)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(bt.font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_muted)
                                .child(tpl.label())
                        })),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(is_custom, |el| {
                    el.child(
                        div()
                            .id(("delete-custom-layout", idx))
                            .size(px(28.0))
                            .rounded(px(BezelTheme::button_radius()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Delete layout", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_custom_layout(layout_id_for_delete.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(
                                bicons::icon(glyph::Trash)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                })
                .child(
                    bt.button("Apply Layout", ButtonStyle::Secondary, None)
                        .id((
                            if is_custom {
                                "apply-custom-layout"
                            } else {
                                "apply-builtin-layout"
                            },
                            idx,
                        ))
                        .h(px(28.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_saved_layout(layout_for_apply.clone(), window, cx);
                            cx.stop_propagation();
                        })),
                ),
        )
        .into_any_element()
}

fn render_quick_tasks_tab_content(
    workspace: &WorkspaceView,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    if workspace.quick_tasks_loading && workspace.quick_tasks.is_empty() {
        return vec![
            div()
                .py(px(24.0))
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child("Scanning project for Cargo, package.json, Makefile & Justfile tasks…")
                .into_any_element(),
        ];
    }

    if workspace.quick_tasks.is_empty() {
        return vec![
            bt.empty_state(
                glyph::Zap,
                "No quick tasks discovered",
                "Add a Cargo.toml, package.json, Makefile, or Justfile in this workspace root.",
            )
            .into_any_element(),
        ];
    }

    workspace
        .quick_tasks
        .iter()
        .enumerate()
        .map(|(idx, task)| {
            let task_for_run = task.clone();
            div()
                .id(("quick-task-row", idx))
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(BezelTheme::control_radius() + 2.0))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(task.label.clone()),
                                )
                                .child(bt.badge(task.source.clone())),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_family(bt.font_mono.clone())
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(task.command.clone()),
                        ),
                )
                .child(
                    bt.button("Run in Terminal", ButtonStyle::Secondary, None)
                        .id(("run-quick-task-btn", idx))
                        .h(px(28.0))
                        .flex_none()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_quick_task_in_terminal(task_for_run.clone(), window, cx);
                            cx.stop_propagation();
                        })),
                )
                .into_any_element()
        })
        .collect()
}

fn render_tmux_tab_content(
    workspace: &WorkspaceView,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> Vec<AnyElement> {
    let mut items: Vec<AnyElement> = Vec::new();

    if let Some(err) = &workspace.tmux_error {
        items.push(bt.error_strip(err.clone()).mt(px(0.0)).into_any_element());
    }

    if workspace.tmux_loading && workspace.tmux_available.is_none() {
        items.push(
            div()
                .py(px(24.0))
                .text_size(px(12.0))
                .text_color(bt.text_muted)
                .child("Checking for live tmux sessions…")
                .into_any_element(),
        );
        return items;
    }

    if workspace.tmux_available == Some(false) {
        items.push(
            bt.empty_state(
                glyph::Terminal,
                "tmux is not installed",
                "Install tmux (e.g. `brew install tmux`) to discover and attach to persistent terminal sessions.",
            )
            .into_any_element(),
        );
        return items;
    }

    if workspace.tmux_sessions.is_empty() {
        items.push(
            bt.empty_state(
                glyph::Terminal,
                "No running tmux sessions",
                "Start a session in any terminal with `tmux new -s dev`, then click Refresh.",
            )
            .into_any_element(),
        );
        return items;
    }

    for (idx, session) in workspace.tmux_sessions.iter().enumerate() {
        let session_name = session.name.clone();
        let win_word = if session.windows == 1 {
            "window"
        } else {
            "windows"
        };
        items.push(
            div()
                .id(("tmux-session-row", idx))
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(BezelTheme::control_radius() + 2.0))
                .bg(bt.surface_overlay)
                .border_1()
                .border_color(bt.border_faint)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_family(bt.font_mono.clone())
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child(session.name.clone()),
                                )
                                .child(bt.badge(format!("{} {win_word}", session.windows)))
                                .when(session.attached, |el| el.child(bt.badge("Attached"))),
                        )
                        .when(!session.created.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child(format!("Created {}", session.created)),
                            )
                        }),
                )
                .child(
                    bt.button("Attach", ButtonStyle::Prominent, None)
                        .id(("tmux-attach-btn", idx))
                        .h(px(28.0))
                        .flex_none()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.attach_tmux_session(session_name.clone(), window, cx);
                            cx.stop_propagation();
                        })),
                )
                .into_any_element(),
        );
    }

    items
}

#[cfg(test)]
mod tests {
    use super::{format_relative_time, palette_section_label};
    use crate::workspace_view::{PaletteAction, PaletteCategory, PaletteEntry};
    use term_core::{AgentBackend, SpaceId};

    #[test]
    fn formats_relative_timestamps_cleanly() {
        let now = 1_700_000_000_000;
        assert_eq!(format_relative_time(now - 3_000, now), "just now");
        assert_eq!(format_relative_time(now - 45_000, now), "45s ago");
        assert_eq!(format_relative_time(now - 12 * 60_000, now), "12m ago");
        assert_eq!(format_relative_time(now - 3 * 3_600_000, now), "3h ago");
        assert_eq!(format_relative_time(now - 2 * 86_400_000, now), "2d ago");
    }

    #[test]
    fn classifies_palette_sections() {
        let agent = PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Agent".into(),
            detail: None,
            shortcut: None,
            action: PaletteAction::NewAgent(AgentBackend::Emu),
        };
        assert_eq!(palette_section_label(&agent), "Agents");

        let view = PaletteEntry {
            category: PaletteCategory::Command,
            label: "Inbox".into(),
            detail: None,
            shortcut: None,
            action: PaletteAction::OpenInboxSplit,
        };
        assert_eq!(palette_section_label(&view), "Views");

        let cmd = PaletteEntry {
            category: PaletteCategory::Command,
            label: "New Tab".into(),
            detail: None,
            shortcut: None,
            action: PaletteAction::NewTab,
        };
        assert_eq!(palette_section_label(&cmd), "Commands");

        let space = PaletteEntry {
            category: PaletteCategory::Space,
            label: "term-emu".into(),
            detail: None,
            shortcut: None,
            action: PaletteAction::SelectSpace(SpaceId::new()),
        };
        assert_eq!(palette_section_label(&space), "Spaces & Tabs");
    }
}
