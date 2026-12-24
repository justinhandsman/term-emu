use crate::theme::AppThemeState;
use crate::views::settings_studio::SettingsCategory;
use crate::workspace_view::{OverlayKind, PaneSurface, PrimaryViewKind, WorkspaceView};
use bezel::icons::{self as bicons, glyph};
use bezel::theme::Theme as BezelTheme;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, };
use crate::theme::px;
use term_core::{
    ActivityState, PaneDescriptor, RAIL_ITEM_SPECS, RailItemGroup, TaskColumn,
};

/// Fixed width of the far-left Slack-style vertical icon rail.
pub const ACTIVITY_RAIL_WIDTH: f32 = 52.0;

/// Maps a stable `RailItemSpec::id` to its Bezel Lucide glyph.
pub fn rail_item_glyph(id: &str) -> &'static [u8] {
    match id {
        "inbox" => glyph::Inbox,
        "notes" => glyph::FileText,
        "automations" => glyph::Zap,
        "kanban" => glyph::SquareKanban,
        "design" => glyph::Palette,
        "whiteboard" => glyph::Pencil,
        "api-client" => glyph::Send,
        "db-client" => glyph::Database,
        "agent" => glyph::Bot,
        "browser" => glyph::Globe,
        "editor" => glyph::Code,
        "files" => glyph::FolderTree,
        "builtin.scm" => glyph::GitCommitHorizontal,
        "search" => glyph::Search,
        _ => glyph::Puzzle,
    }
}

/// Maps a stable `RailItemSpec::id` to its corresponding built-in extension ID, if any.
pub fn rail_item_extension_id(id: &str) -> Option<&'static str> {
    match id {
        "inbox" => Some("builtin.inbox"),
        "notes" => Some("builtin.markdown"),
        "automations" => Some("builtin.automations"),
        "kanban" => Some("builtin.kanban"),
        "design" => Some("builtin.designs"),
        "whiteboard" => Some("builtin.whiteboard"),
        "api-client" => Some("builtin.api-client"),
        "db-client" => Some("builtin.db-client"),
        "agent" => Some("builtin.agent"),
        "browser" => Some("builtin.browser"),
        "editor" => Some("builtin.editor"),
        "files" => Some("builtin.files"),
        "builtin.scm" => Some("builtin.scm"),
        "search" => Some("builtin.search"),
        _ => None,
    }
}

/// Maps a stable `RailItemSpec::id` to its keyboard shortcut hint.
pub fn rail_item_shortcut(id: &str) -> Option<&'static str> {
    match id {
        "inbox" => Some("⌘⇧I"),
        "notes" => Some("⌘⇧M"),
        "automations" => Some("⌘⇧R"),
        "kanban" => Some("⌘⇧T"),
        "design" => Some("⌘⇧U"),
        "whiteboard" => Some("⌘⇧X"),
        "api-client" => Some("⌘⇧H"),
        "db-client" => Some("⌘⇧L"),
        "agent" => Some("⌘⇧A"),
        "browser" => Some("⌘⇧O"),
        "editor" => Some("⌘⇧C"),
        "files" => Some("⌘⇧E"),
        "builtin.scm" => Some("⌘⇧S"),
        "search" => Some("⌘⇧F"),
        _ => None,
    }
}

pub fn render_activity_rail(
    workspace: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let bt = BezelTheme::of(cx).clone();
    let settings = cx.global::<AppThemeState>().settings.clone();
    let active_primary = workspace.active_primary_view.clone();
    let sidebar_visible = workspace.model.sidebar_visible;
    let palette_active = matches!(workspace.overlay, OverlayKind::CommandPalette { .. });
    let settings_active = matches!(workspace.overlay, OverlayKind::Settings);

    let vibrant_shell = bt.vibrancy && settings.window_opacity < 0.99;
    let rail_bg = if vibrant_shell {
        gpui::transparent_black()
    } else {
        bt.surface
    };
    let rail_border = if vibrant_shell {
        bt.border_faint.opacity(0.35)
    } else {
        bt.border_faint
    };

    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    let workspace_home_active = active_primary.is_none();

    // Primary View icons (Inbox, Notes, Automations, Kanban, Design Studio, Whiteboard, API Client, DB Client)
    let mut primary_buttons: Vec<AnyElement> = Vec::new();
    for spec in RAIL_ITEM_SPECS
        .iter()
        .filter(|spec| spec.group == RailItemGroup::PrimaryViews)
    {
        if !settings.is_rail_item_visible(spec.id) {
            continue;
        }
        let Some(ext_id) = rail_item_extension_id(spec.id) else {
            continue;
        };
        if !settings.is_extension_enabled(ext_id) {
            continue;
        }
        let Some(kind) = PrimaryViewKind::from_extension_id(ext_id) else {
            continue;
        };
        let active = active_primary.as_ref() == Some(&kind);
        let badge_count = primary_view_badge_count(workspace, &kind, cx);
        let tip_label = SharedString::from(format!("{} (⌥+Click to split)", spec.label));
        let tip_key = rail_item_shortcut(spec.id).map(SharedString::from);

        primary_buttons.push(render_rail_slot(
            SharedString::from(format!("rail-item-{}", spec.id)),
            rail_item_glyph(spec.id),
            active,
            true,
            badge_count,
            &bt,
            move |window, cx| match tip_key.clone() {
                Some(key) => Tooltip::with_keystroke(tip_label.clone(), key, window, cx),
                None => Tooltip::text(tip_label.clone(), window, cx),
            },
            cx.listener(move |this, event: &ClickEvent, window, cx| {
                let force_split = matches!(event, ClickEvent::Mouse(m) if m.down.modifiers.alt);
                this.activate_rail_extension(ext_id, force_split, window, cx);
                cx.stop_propagation();
            }),
        ));
    }

    // Optional user-pinned Workspace Apps & Inspectors
    let mut app_buttons: Vec<AnyElement> = Vec::new();
    for spec in RAIL_ITEM_SPECS
        .iter()
        .filter(|spec| spec.group != RailItemGroup::PrimaryViews)
    {
        if !settings.is_rail_item_visible(spec.id) {
            continue;
        }

        let Some(ext_id) = rail_item_extension_id(spec.id) else {
            continue;
        };
        if !settings.is_extension_enabled(ext_id) {
            continue;
        }
        let active = if ext_id == "builtin.scm" {
            workspace.is_extension_open_in_active_tab(ext_id)
        } else {
            active_primary.as_ref() == Some(&PrimaryViewKind::from_rail_extension_id(ext_id))
        };
        let tip_label = SharedString::from(format!("{} (⌥+Click to split)", spec.label));
        let tip_key = rail_item_shortcut(spec.id).map(SharedString::from);

        app_buttons.push(render_rail_slot(
            SharedString::from(format!("rail-item-{}", spec.id)),
            rail_item_glyph(spec.id),
            active,
            true,
            None,
            &bt,
            move |window, cx| match tip_key.clone() {
                Some(key) => Tooltip::with_keystroke(tip_label.clone(), key, window, cx),
                None => Tooltip::text(tip_label.clone(), window, cx),
            },
            cx.listener(move |this, event: &ClickEvent, window, cx| {
                let force_split = matches!(event, ClickEvent::Mouse(m) if m.down.modifiers.alt);
                this.activate_rail_extension(ext_id, force_split, window, cx);
                cx.stop_propagation();
            }),
        ));
    }

    // User-installed external Tern Surface Protocol extensions — also open full-pane from the rail
    for ext in workspace.extension_registry.externals() {
        if !settings.is_extension_enabled(&ext.id) || !settings.is_rail_item_visible(&ext.id) {
            continue;
        }
        let ext_id = ext.id.clone();
        let kind = PrimaryViewKind::from_rail_extension_id(&ext_id);
        let active = active_primary.as_ref() == Some(&kind);
        let tip_label = SharedString::from(format!("{} (⌥+Click to split)", ext.name));
        let tip_key = ext.shortcut.clone().map(SharedString::from);

        app_buttons.push(render_rail_slot(
            SharedString::from(format!("rail-ext-{}", ext.id)),
            extension_icon_glyph(&ext.icon),
            active,
            true,
            None,
            &bt,
            move |window, cx| match tip_key.clone() {
                Some(key) => Tooltip::with_keystroke(tip_label.clone(), key, window, cx),
                None => Tooltip::text(tip_label.clone(), window, cx),
            },
            cx.listener(move |this, event: &ClickEvent, window, cx| {
                let force_split = matches!(event, ClickEvent::Mouse(m) if m.down.modifiers.alt);
                this.activate_rail_extension(&ext_id, force_split, window, cx);
                cx.stop_propagation();
            }),
        ));
    }

    let has_primary = !primary_buttons.is_empty();
    let has_apps = !app_buttons.is_empty();

    div()
        .id("activity-rail")
        .w(px(ACTIVITY_RAIL_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .font_family(bt.font_sans.clone())
        .bg(rail_bg)
        .border_r_1()
        .border_color(rail_border)
        // Always-present top Workspace Home anchor cleanly below the full-width titlebar
        .child(
            div()
                .w_full()
                .flex_none()
                .pt(px(8.0))
                .pb(px(4.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(render_rail_slot(
                    SharedString::from("rail-workspace-home"),
                    glyph::Layers,
                    workspace_home_active,
                    true,
                    None,
                    &bt,
                    move |window, cx| {
                        if workspace_home_active {
                            Tooltip::with_keystroke(
                                "Workspace (Terminals, Emu Agent, Browser, Editor)",
                                "⌘B",
                                window,
                                cx,
                            )
                        } else {
                            Tooltip::with_keystroke(
                                "Workspace — Terminals & Panes",
                                "Esc",
                                window,
                                cx,
                            )
                        }
                    },
                    cx.listener(|this, _, window, cx| {
                        if this.active_primary_view.is_some() {
                            this.exit_primary_view(window, cx);
                        } else {
                            this.toggle_sidebar(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                ))
                .child(render_rail_slot(
                    SharedString::from("rail-new-agent"),
                    glyph::Sparkles,
                    false,
                    true,
                    None,
                    &bt,
                    move |window, cx| {
                        Tooltip::with_keystroke("New Emu Agent Session", "⌘⇧A", window, cx)
                    },
                    cx.listener(|this, _, window, cx| {
                        this.spawn_new_agent_tab_in_active_space(window, cx);
                        cx.stop_propagation();
                    }),
                ))
                .when(has_primary || has_apps, |el| el.child(rail_divider(&bt))),
        )
        // Scrollable Primary Views & Workspace Apps / Inspectors
        .child(
            scroll::pane("activity-rail-scroll", scroll::Axes::Vertical)
                .flex_1()
                .min_h_0()
                .w_full()
                .py(px(2.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .children(primary_buttons)
                .when(has_primary && has_apps, |el| {
                    el.child(div().py(px(3.0)).child(rail_divider(&bt)))
                })
                .children(app_buttons),
        )
        // Bottom-pinned utility cluster: Toggle Sidebar, Command Palette, Settings
        .child(
            div()
                .mt_auto()
                .w_full()
                .flex_none()
                .pt(px(4.0))
                .pb(px(8.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(div().pb(px(2.0)).child(rail_divider(&bt)))
                .child(
                    render_utility_btn(
                        "rail-toggle-sidebar",
                        glyph::PanelLeft,
                        sidebar_visible,
                        hover_bg,
                        active_bg,
                        &bt,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::with_keystroke("Toggle Workspaces Sidebar", "⌘B", window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_sidebar(window, cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    render_utility_btn(
                        "rail-command-palette",
                        glyph::Command,
                        palette_active,
                        hover_bg,
                        active_bg,
                        &bt,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::with_keystroke("Command Palette", "⌘K", window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    render_utility_btn(
                        "rail-settings",
                        glyph::Settings,
                        settings_active,
                        hover_bg,
                        active_bg,
                        &bt,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::with_keystroke(
                            "Settings & Customize Rail (⌥+Click for Rail)",
                            "⌘,",
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        let open_rail_settings =
                            matches!(event, ClickEvent::Mouse(m) if m.down.modifiers.alt);
                        if open_rail_settings {
                            if !matches!(this.overlay, OverlayKind::Settings) {
                                this.toggle_settings(window, cx);
                            }
                            this.select_settings_category(
                                SettingsCategory::Extensions,
                                window,
                                cx,
                            );
                        } else {
                            this.toggle_settings(window, cx);
                        }
                        cx.stop_propagation();
                    })),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_rail_slot(
    id: SharedString,
    icon_bytes: &'static [u8],
    active: bool,
    primary_pill: bool,
    badge_count: Option<usize>,
    bt: &BezelTheme,
    tooltip: impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let hover_bg = bt.element_hover;
    let active_bg = bt.element_active;
    let pill_height = if primary_pill { 18.0 } else { 12.0 };
    let pill_color = if primary_pill {
        bt.accent_strong
    } else {
        bt.accent
    };

    div()
        .relative()
        .w_full()
        .h(px(36.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(active, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(3.0))
                    .h(px(pill_height))
                    .rounded_r_full()
                    .bg(pill_color),
            )
        })
        .child(
            div()
                .id(id)
                .relative()
                .size(px(36.0))
                .rounded(px(BezelTheme::button_radius()))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(active, |el| el.bg(active_bg))
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .tooltip(tooltip)
                .on_click(on_click)
                .child(
                    bicons::icon(icon_bytes)
                        .size(px(17.0))
                        .text_color(if active { bt.text } else { bt.text_muted }),
                )
                .when_some(badge_count, |el, count| {
                    let badge_text = if count > 99 {
                        "99+".to_string()
                    } else {
                        count.to_string()
                    };
                    el.child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .right(px(2.0))
                            .h(px(14.0))
                            .min_w(px(14.0))
                            .px(px(3.5))
                            .rounded_full()
                            .bg(bt.accent_strong)
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(bt.font_mono.clone())
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.on_accent)
                            .child(badge_text),
                    )
                }),
        )
        .into_any_element()
}

fn render_utility_btn(
    id: &'static str,
    icon_bytes: &'static [u8],
    active: bool,
    hover_bg: gpui::Hsla,
    active_bg: gpui::Hsla,
    bt: &BezelTheme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(34.0))
        .rounded(px(BezelTheme::button_radius()))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |el| el.bg(active_bg))
        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
        .child(
            bicons::icon(icon_bytes)
                .size(px(16.0))
                .text_color(if active { bt.text } else { bt.text_muted }),
        )
}

fn rail_divider(bt: &BezelTheme) -> gpui::Div {
    div()
        .w(px(24.0))
        .h(px(1.0))
        .flex_none()
        .bg(bt.border_faint)
}

pub(crate) fn extension_icon_glyph(icon: &str) -> &'static [u8] {
    match icon.to_lowercase().as_str() {
        "sparkles" | "agent" | "ai" => glyph::Sparkles,
        "bot" => glyph::Bot,
        "pi" => glyph::Pi,
        "code" | "editor" => glyph::Code,
        "globe" | "browser" => glyph::Globe,
        "folder-tree" | "folder" | "files" => glyph::FolderTree,
        "git-branch" | "git-worktree" | "worktrees" => glyph::GitBranch,
        "git-commit" | "scm" => glyph::GitCommitHorizontal,
        "file-diff" | "diff" => glyph::FileDiff,
        "search" => glyph::Search,
        "kanban" | "tasks" => glyph::SquareKanban,
        "inbox" => glyph::Inbox,
        "zap" | "automations" => glyph::Zap,
        "file-text" | "markdown" | "notes" => glyph::FileText,
        "layout-grid" | "design" | "palette" => glyph::Palette,
        "whiteboard" | "pencil" | "pen-tool" => glyph::Pencil,
        "send" | "api-client" | "http" => glyph::Send,
        "database" | "db-client" | "sql" => glyph::Database,
        "terminal" => glyph::SquareTerminal,
        _ => glyph::Puzzle,
    }
}

fn parse_trailing_paren_count(title: &str) -> Option<usize> {
    let trimmed = title.trim();
    let open = trimmed.rfind('(')?;
    let rest = trimmed.get(open + 1..)?.strip_suffix(')')?;
    rest.trim().parse::<usize>().ok().filter(|&n| n > 0)
}

pub(crate) fn primary_view_badge_count(
    workspace: &WorkspaceView,
    kind: &PrimaryViewKind,
    cx: &gpui::App,
) -> Option<usize> {
    let active_space_id = workspace.model.active_space_id;
    match kind {
        PrimaryViewKind::Inbox => {
            if let Some(PaneSurface::Inbox(view)) = workspace
                .primary_view_surfaces
                .get(&(active_space_id, PrimaryViewKind::Inbox))
            {
                return parse_trailing_paren_count(view.read(cx).display_title().as_ref());
            }
            for surface in workspace.pane_surfaces.values() {
                if let PaneSurface::Inbox(view) = surface {
                    return parse_trailing_paren_count(view.read(cx).display_title().as_ref());
                }
            }
            None
        }
        PrimaryViewKind::Kanban => {
            let space = workspace.model.active_space()?;
            let running_or_in_progress = space
                .tasks
                .iter()
                .filter(|task| {
                    task.column == TaskColumn::InProgress
                        || task.linked_pane_id.is_some_and(|pid| {
                            matches!(workspace.activity.pane_state(pid), ActivityState::Working)
                        })
                })
                .count();
            if running_or_in_progress > 0 {
                return Some(running_or_in_progress);
            }
            let open_tasks = space
                .tasks
                .iter()
                .filter(|task| task.column != TaskColumn::Done)
                .count();
            (open_tasks > 0).then_some(open_tasks)
        }
        PrimaryViewKind::Automations => {
            if let Some(PaneSurface::Automations(view)) = workspace
                .primary_view_surfaces
                .get(&(active_space_id, PrimaryViewKind::Automations))
                && let Some(count) =
                    parse_trailing_paren_count(view.read(cx).display_title().as_ref())
            {
                return Some(count);
            }
            let working_automations = workspace
                .model
                .panes
                .iter()
                .filter(|(pid, desc)| {
                    matches!(desc, PaneDescriptor::Automations { .. })
                        && matches!(workspace.activity.pane_state(**pid), ActivityState::Working)
                })
                .count();
            (working_automations > 0).then_some(working_automations)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        parse_trailing_paren_count, rail_item_extension_id, rail_item_glyph, rail_item_shortcut,
    };
    use bezel::icons::glyph;
    use std::collections::HashSet;
    use term_core::{RAIL_ITEM_SPECS, RailItemGroup};

    #[test]
    fn parses_trailing_paren_counts_safely() {
        assert_eq!(parse_trailing_paren_count("inbox (5)"), Some(5));
        assert_eq!(parse_trailing_paren_count("inbox (0)"), None);
        assert_eq!(parse_trailing_paren_count("inbox"), None);
        assert_eq!(parse_trailing_paren_count("notes (draft)"), None);
    }

    #[test]
    fn every_rail_spec_has_glyph_extension_and_shortcut_mapping() {
        assert!(!RAIL_ITEM_SPECS.iter().any(|spec| spec.id == "terminal"));
        let mut seen_extensions = HashSet::new();
        let mut seen_shortcuts = HashSet::new();

        for spec in RAIL_ITEM_SPECS {
            let icon = rail_item_glyph(spec.id);
            assert!(
                !icon.is_empty() && icon != glyph::Puzzle,
                "missing dedicated glyph for rail item {}",
                spec.id
            );

            let ext_id = rail_item_extension_id(spec.id).unwrap_or_else(|| {
                panic!("missing extension id mapping for rail item {}", spec.id)
            });
            assert!(
                seen_extensions.insert(ext_id),
                "duplicate extension id mapping {ext_id} for rail item {}",
                spec.id
            );

            let shortcut = rail_item_shortcut(spec.id)
                .unwrap_or_else(|| panic!("missing shortcut for rail item {}", spec.id));
            assert!(
                seen_shortcuts.insert(shortcut),
                "duplicate shortcut {shortcut} for rail item {}",
                spec.id
            );
        }
    }

    #[test]
    fn pure_destination_rail_defaults_only_primary_views_visible() {
        for spec in RAIL_ITEM_SPECS {
            let expected = spec.group == RailItemGroup::PrimaryViews;
            assert_eq!(
                spec.default_visible, expected,
                "unexpected default_visible for rail item {} ({:?})",
                spec.id, spec.group
            );
        }
    }
}
