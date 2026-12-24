use crate::theme::{AppThemeState, px};
use crate::workspace_view::{PaneSurface, WorkspaceView};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{Theme as BezelTheme, surface_shadows};
use bezel::ui::loaders;
use bezel::ui::popover;
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{SPLIT_HANDLE_HIT, status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, Bounds, Context, CursorStyle, DragMoveEvent, FontWeight,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, relative,
};
use std::rc::Rc;
use term_core::{
    ActivityState, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneDescriptor, PaneDropZone,
    PaneId, SplitAxis, SplitId, SplitNode,
};

#[derive(Clone, Copy)]
pub struct DraggedPane {
    pub pane_id: PaneId,
}

struct DraggedPaneGhost {
    label: SharedString,
}

impl Render for DraggedPaneGhost {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = BezelTheme::of(cx);
        div()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(BezelTheme::button_radius()))
            .bg(bt.surface_overlay)
            .border_1()
            .border_color(bt.border_strong)
            .shadow(surface_shadows())
            .font_family(bt.font_sans.clone())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(bt.text)
            .child(self.label.clone())
    }
}

/// Computes the drop zone within a target pane's bounds from a window pointer position.
pub fn compute_drop_zone(pos_x: f32, pos_y: f32, bounds: Bounds<Pixels>) -> PaneDropZone {
    let bx = f32::from(bounds.origin.x);
    let by = f32::from(bounds.origin.y);
    let bw = f32::from(bounds.size.width).max(1.0);
    let bh = f32::from(bounds.size.height).max(1.0);

    let rx = ((pos_x - bx) / bw).clamp(0.0, 1.0);
    let ry = ((pos_y - by) / bh).clamp(0.0, 1.0);

    const EDGE: f32 = 0.28;
    let dist_left = rx;
    let dist_right = 1.0 - rx;
    let dist_top = ry;
    let dist_bottom = 1.0 - ry;

    let min_edge = dist_left.min(dist_right).min(dist_top).min(dist_bottom);
    if min_edge >= EDGE {
        PaneDropZone::Center
    } else if min_edge == dist_left {
        PaneDropZone::Left
    } else if min_edge == dist_right {
        PaneDropZone::Right
    } else if min_edge == dist_top {
        PaneDropZone::Top
    } else {
        PaneDropZone::Bottom
    }
}

pub fn render_split_canvas(
    workspace: &WorkspaceView,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let bt = BezelTheme::of(cx).clone();
    let app_state = cx.global::<AppThemeState>();
    let settings = app_state.settings.clone();
    let floating_cards = settings.floating_cards;
    let pane_gutter = px(settings.pane_margin.clamp(0.0, 28.0));
    let left_pad = pane_gutter;
    let pane_bg = bt.bg;
    let term_pane_bg = bt.terminal_bg.opacity(settings.pane_opacity);
    let card_radius = if floating_cards {
        px(settings.pane_radius.clamp(8.0, 10.0))
    } else {
        px(0.0)
    };

    // Full-Canvas Primary View (every built-in or user-added sidebar rail app)
    // Renders edge-to-edge inside main_col's rounded inset with zero redundant double-frame.
    if let Some(primary_kind) = workspace.active_primary_view.clone()
        && let Some(surface) = workspace
            .primary_view_surfaces
            .get(&(workspace.model.active_space_id, primary_kind))
    {
        return div()
            .id("primary-view-canvas-card")
            .relative()
            .size_full()
            .overflow_hidden()
            .child(surface.render_any())
            .into_any_element();
    }

    let Some(tab) = workspace.model.active_tab() else {
        return div()
            .size_full()
            .pt(pane_gutter)
            .pr(pane_gutter)
            .pb(pane_gutter)
            .pl(left_pad)
            .child(render_no_pane_state(
                workspace,
                floating_cards,
                card_radius,
                pane_bg,
                &bt,
                cx,
            ))
            .into_any_element();
    };
    let focused_pane = tab.focused_pane_id;
    let root = tab.root.clone();
    let multi_pane = root.pane_count() > 1;
    let unfocused_opacity = settings.unfocused_pane_opacity.clamp(0.45, 1.0);

    let frame_ctx = PaneFrameConfig {
        floating_cards,
        card_radius,
        pane_gutter,
        pane_bg,
        term_pane_bg,
        unfocused_opacity,
    };

    let inner = if let Some(max_id) = workspace.maximized_pane
        && multi_pane
        && root.contains_pane(max_id)
    {
        render_leaf_card(workspace, max_id, true, true, true, frame_ctx, &bt, cx)
    } else {
        render_node(workspace, &root, focused_pane, multi_pane, frame_ctx, &bt, cx)
    };
    let canvas_bounds = Rc::clone(&workspace.canvas_bounds);

    div()
        .size_full()
        .on_children_prepainted(move |bounds, _window, _cx| {
            if let Some(first) = bounds.first().copied() {
                canvas_bounds.set(Some(first));
            }
        })
        .child(
            div()
                .size_full()
                .pt(pane_gutter)
                .pr(pane_gutter)
                .pb(pane_gutter)
                .pl(left_pad)
                .child(inner),
        )
        .into_any_element()
}

#[derive(Clone, Copy)]
struct PaneFrameConfig {
    floating_cards: bool,
    card_radius: Pixels,
    pane_gutter: Pixels,
    pane_bg: gpui::Hsla,
    term_pane_bg: gpui::Hsla,
    unfocused_opacity: f32,
}

fn render_no_pane_state(
    workspace: &WorkspaceView,
    floating_cards: bool,
    card_radius: Pixels,
    pane_bg: gpui::Hsla,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let active_space = workspace.model.active_space();
    let space_name = active_space
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "Workspace".to_string());
    let branch = active_space
        .and_then(|s| s.git.as_ref())
        .and_then(|g| g.branch.clone());
    let disabled = cx
        .global::<AppThemeState>()
        .settings
        .disabled_extensions
        .clone();

    let mut tiles: Vec<AnyElement> = Vec::new();
    let tile_bg = if bt.appearance.is_dark() {
        bt.surface_card
    } else {
        bt.surface_raised
    };
    let hover_bg = bt.surface_raised_hover;
    let hover_border = bt.border_strong;

    tiles.push(
        div()
            .id("empty-launch-terminal")
            .w(px(196.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(BezelTheme::button_radius()))
            .bg(tile_bg)
            .border_1()
            .border_color(bt.border)
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                this.spawn_new_tab_in_active_space(window, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        bicons::icon(glyph::Terminal)
                            .size(px(14.0))
                            .text_color(bt.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child("Terminal"),
                    ),
            )
            .child(popover::kbd_hint(bt, "⌘T"))
            .into_any_element(),
    );

    for ext in workspace.extension_registry.enabled_manifests(&disabled) {
        if matches!(ext.id.as_str(), "builtin.worktrees" | "builtin.diff") {
            continue;
        }
        let ext_id = ext.id.clone();
        let glyph_bytes = extension_icon_glyph(&ext.icon);
        let shortcut = ext.shortcut.clone();
        tiles.push(
            div()
                .id(SharedString::from(format!("empty-launch-ext-{}", ext.id)))
                .w(px(196.0))
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(tile_bg)
                .border_1()
                .border_color(bt.border)
                .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate_extension(&ext_id, false, window, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            bicons::icon(glyph_bytes)
                                .size(px(14.0))
                                .text_color(bt.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text)
                                .truncate()
                                .child(ext.name.clone()),
                        ),
                )
                .when_some(shortcut, |el, sc| el.child(popover::kbd_hint(bt, sc)))
                .into_any_element(),
        );
    }

    let launchpad_inner = div()
        .id("no-pane-launchpad")
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_start()
        .p(px(28.0))
        .child(
            div()
                .my_auto()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(20.0))
                .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .size(px(40.0))
                        .rounded(px(BezelTheme::panel_radius()))
                        .bg(bt.surface_raised)
                        .border_1()
                        .border_color(bt.border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            bicons::icon(glyph::Layers)
                                .size(px(18.0))
                                .text_color(bt.text_muted),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(space_name),
                        )
                        .when_some(branch, |el, br| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .child(
                                        bicons::icon(glyph::GitBranch)
                                            .size(px(11.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .font_family(bt.font_mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(bt.text_muted)
                                            .child(br),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(bt.text_muted)
                        .child("No open panes — launch a surface or press ⌘K"),
                ),
        )
        .child(
            div()
                .max_w(px(640.0))
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .children(tiles),
        ),
        );

    div()
        .size_full()
        .font_family(bt.font_sans.clone())
        .rounded(if floating_cards { card_radius } else { px(0.0) })
        .bg(pane_bg)
        .when(floating_cards, |el| el.border_1().border_color(bt.border))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            scroll::Viewport::new(
                "no-pane-launchpad-viewport",
                launchpad_inner,
                Axis::Vertical,
            )
            .fill(),
        )
        .into_any_element()
}

fn pane_chrome_meta(
    workspace: &WorkspaceView,
    pane_id: PaneId,
    cx: &gpui::App,
) -> (&'static [u8], SharedString) {
    if let Some(surface) = workspace.pane_surfaces.get(&pane_id) {
        match surface {
            PaneSurface::Terminal(_) => {
                let title = workspace
                    .pane_sessions
                    .get(&pane_id)
                    .map(|s| s.read(cx).display_title())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        workspace
                            .model
                            .panes
                            .get(&pane_id)
                            .and_then(|d| d.cwd().file_name())
                            .and_then(|n| n.to_str())
                            .map(|n| SharedString::from(n.to_string()))
                            .unwrap_or_else(|| SharedString::from("Terminal"))
                    });
                return (glyph::Terminal, title);
            }
            PaneSurface::Agent(view) => {
                let icon = glyph::Pi;
                let base = view.read(cx).display_title();
                let title = match workspace.activity.pane_state(pane_id) {
                    ActivityState::Working => SharedString::from(format!("{base} · running")),
                    ActivityState::NeedsAttention { .. } => {
                        SharedString::from(format!("{base} · waiting"))
                    }
                    ActivityState::Exited(_) => SharedString::from(format!("{base} · exited")),
                    ActivityState::Idle => base,
                };
                return (icon, title);
            }
            PaneSurface::Diff(view) => return (glyph::FileDiff, view.read(cx).display_title()),
            PaneSurface::FileExplorer(view) => {
                return (glyph::FolderTree, view.read(cx).display_title());
            }
            PaneSurface::Kanban(view) => return (glyph::Kanban, view.read(cx).display_title()),
            PaneSurface::DesignStudio(view) => {
                return (glyph::LayoutGrid, view.read(cx).display_title());
            }
            PaneSurface::Whiteboard(view) => {
                let count = view.read(cx).element_count();
                let title = if count > 0 {
                    SharedString::from(format!("Whiteboard ({count})"))
                } else {
                    SharedString::from("Whiteboard")
                };
                return (glyph::Pencil, title);
            }
            PaneSurface::ApiClient(view) => {
                return (glyph::Send, SharedString::from(view.read(cx).summary_title()));
            }
            PaneSurface::DbClient(view) => {
                return (
                    glyph::Database,
                    SharedString::from(view.read(cx).summary_title()),
                );
            }
            PaneSurface::MarkdownEditor(view) => {
                return (glyph::FileText, view.read(cx).display_title());
            }
            PaneSurface::Browser(view) => return (glyph::Globe, view.read(cx).display_title()),
            PaneSurface::SourceControl(view) => {
                return (glyph::GitCommitHorizontal, view.read(cx).display_title());
            }
            PaneSurface::CodeEditor(view) => return (glyph::Code, view.read(cx).display_title()),
            PaneSurface::ProjectSearch(view) => {
                return (glyph::Search, view.read(cx).display_title());
            }
            PaneSurface::Inbox(view) => return (glyph::Inbox, view.read(cx).display_title()),
            PaneSurface::Automations(view) => return (glyph::Zap, view.read(cx).display_title()),
            PaneSurface::SurfaceExtension(view) => {
                return (glyph::Puzzle, view.read(cx).display_title());
            }
        }
    }

    match workspace.model.panes.get(&pane_id) {
        Some(PaneDescriptor::Terminal { cwd, .. }) => {
            let label = cwd
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Terminal");
            (glyph::Terminal, SharedString::from(label.to_string()))
        }
        Some(PaneDescriptor::Agent { backend, .. }) => {
            (glyph::Pi, SharedString::from(backend.display_name()))
        }
        Some(PaneDescriptor::DiffView { .. }) => (glyph::FileDiff, SharedString::from("Git Diff")),
        Some(PaneDescriptor::FileExplorer { .. }) => {
            (glyph::FolderTree, SharedString::from("Files"))
        }
        Some(PaneDescriptor::Worktrees { .. }) => {
            (glyph::GitBranch, SharedString::from("Git"))
        }
        Some(PaneDescriptor::Kanban { .. }) => (glyph::Kanban, SharedString::from("Kanban")),
        Some(PaneDescriptor::DesignStudio { .. }) => {
            (glyph::LayoutGrid, SharedString::from("Design Studio"))
        }
        Some(PaneDescriptor::Whiteboard { .. }) => {
            (glyph::Pencil, SharedString::from("Whiteboard"))
        }
        Some(PaneDescriptor::ApiClient { .. }) => {
            (glyph::Send, SharedString::from("API Client"))
        }
        Some(PaneDescriptor::DbClient { .. }) => {
            (glyph::Database, SharedString::from("DB Client"))
        }
        Some(PaneDescriptor::MarkdownEditor { .. }) => {
            (glyph::FileText, SharedString::from("Notes"))
        }
        Some(PaneDescriptor::Browser { .. }) => (glyph::Globe, SharedString::from("Browser")),
        Some(PaneDescriptor::SourceControl { .. }) => {
            (glyph::GitCommitHorizontal, SharedString::from("Git"))
        }
        Some(PaneDescriptor::CodeEditor { file_path, .. }) => {
            let label = file_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Code");
            (glyph::Code, SharedString::from(label.to_string()))
        }
        Some(PaneDescriptor::ProjectSearch { .. }) => {
            (glyph::Search, SharedString::from("Search"))
        }
        Some(PaneDescriptor::Inbox { .. }) => (glyph::Inbox, SharedString::from("Inbox")),
        Some(PaneDescriptor::Automations { .. }) => {
            (glyph::Zap, SharedString::from("Automations"))
        }
        Some(PaneDescriptor::SurfaceExtension { extension_id, .. }) => {
            let label = workspace
                .extension_registry
                .get(extension_id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| extension_id.clone());
            (glyph::Puzzle, SharedString::from(label))
        }
        None => (glyph::Terminal, SharedString::from("Pane")),
    }
}

fn pane_chrome_kind_tag(workspace: &WorkspaceView, pane_id: PaneId) -> &'static str {
    if let Some(surface) = workspace.pane_surfaces.get(&pane_id) {
        return match surface {
            PaneSurface::Terminal(_) => "Terminal",
            PaneSurface::Agent(_) => "Agent",
            PaneSurface::Diff(_) => "Diff",
            PaneSurface::FileExplorer(_) => "Files",
            PaneSurface::Kanban(_) => "Board",
            PaneSurface::DesignStudio(_) => "Design",
            PaneSurface::Whiteboard(_) => "Whiteboard",
            PaneSurface::ApiClient(_) => "API",
            PaneSurface::DbClient(_) => "DB",
            PaneSurface::MarkdownEditor(_) => "Notes",
            PaneSurface::Browser(_) => "Browser",
            PaneSurface::SourceControl(_) => "Git",
            PaneSurface::CodeEditor(_) => "Editor",
            PaneSurface::ProjectSearch(_) => "Search",
            PaneSurface::Inbox(_) => "Inbox",
            PaneSurface::Automations(_) => "Automations",
            PaneSurface::SurfaceExtension(_) => "Extension",
        };
    }

    match workspace.model.panes.get(&pane_id) {
        Some(PaneDescriptor::Terminal { .. }) => "Terminal",
        Some(PaneDescriptor::Agent { .. }) => "Agent",
        Some(PaneDescriptor::DiffView { .. }) => "Diff",
        Some(PaneDescriptor::FileExplorer { .. }) => "Files",
        Some(PaneDescriptor::Worktrees { .. }) => "Git",
        Some(PaneDescriptor::Kanban { .. }) => "Board",
        Some(PaneDescriptor::DesignStudio { .. }) => "Design",
        Some(PaneDescriptor::Whiteboard { .. }) => "Whiteboard",
        Some(PaneDescriptor::ApiClient { .. }) => "API",
        Some(PaneDescriptor::DbClient { .. }) => "DB",
        Some(PaneDescriptor::MarkdownEditor { .. }) => "Notes",
        Some(PaneDescriptor::Browser { .. }) => "Browser",
        Some(PaneDescriptor::SourceControl { .. }) => "Git",
        Some(PaneDescriptor::CodeEditor { .. }) => "Editor",
        Some(PaneDescriptor::ProjectSearch { .. }) => "Search",
        Some(PaneDescriptor::Inbox { .. }) => "Inbox",
        Some(PaneDescriptor::Automations { .. }) => "Automations",
        Some(PaneDescriptor::SurfaceExtension { .. }) => "Extension",
        None => "Pane",
    }
}

fn render_pane_grip_dots(dot_color: gpui::Hsla) -> impl IntoElement {
    let dot = || div().size(px(2.0)).rounded_full().bg(dot_color);
    let col = || div().flex().flex_col().gap(px(2.0)).child(dot()).child(dot());
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(col())
        .child(col())
        .child(col())
}

#[allow(clippy::too_many_arguments)]
fn render_leaf_card(
    workspace: &WorkspaceView,
    pane_id: PaneId,
    is_focused: bool,
    multi_pane: bool,
    is_maximized: bool,
    frame: PaneFrameConfig,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    let pane_key = pane_id.0.as_u64_pair().0;
    let is_drag_source = workspace.dragged_pane_source == Some(pane_id);
    let drop_zone = workspace.pane_drop_target.and_then(|(target_id, zone)| {
        if target_id == pane_id {
            Some(zone)
        } else {
            None
        }
    });

    let has_outer_margin = f32::from(frame.pane_gutter) > 0.5;
    let draw_card_frame = multi_pane || (frame.floating_cards && has_outer_margin);
    let border_color = if drop_zone.is_some() || is_drag_source {
        bt.accent
    } else if multi_pane && is_focused {
        bt.border_strong
    } else {
        bt.border_faint
    };
    let hover_border = bt.border_strong;
    let card_radius = if draw_card_frame {
        frame.card_radius
    } else {
        px(0.0)
    };
    let inner_radius = if draw_card_frame {
        gpui::px((f32::from(card_radius) - 1.0).max(0.0))
    } else {
        gpui::px(0.0)
    };
    let show_chrome_strip = multi_pane || is_maximized;
    let show_focus_top_bar = is_focused && (multi_pane || is_maximized);
    let card_group = SharedString::from(format!("pane-card-grp-{pane_key}"));
    let (pane_glyph, pane_label) = pane_chrome_meta(workspace, pane_id, cx);
    let is_terminal_pane = match workspace.pane_surfaces.get(&pane_id) {
        Some(surface) => matches!(surface, PaneSurface::Terminal(_)),
        None => matches!(
            workspace.model.panes.get(&pane_id),
            Some(PaneDescriptor::Terminal { .. })
        ),
    };
    let pane_kind_tag = pane_chrome_kind_tag(workspace, pane_id);
    let pane_activity_el: Option<AnyElement> = if show_chrome_strip {
        match workspace.activity.pane_state(pane_id) {
            ActivityState::Working => Some(
                loaders::mini_gradient_spinner(
                    SharedString::from(format!("pane-chrome-spin-{pane_key}")),
                    1.8,
                    Painter::of(cx),
                    cx,
                )
                .into_any_element(),
            ),
            ActivityState::NeedsAttention { .. } => {
                Some(status_dot(bt.warning).into_any_element())
            }
            ActivityState::Exited(_) => Some(status_dot(bt.danger).into_any_element()),
            ActivityState::Idle => None,
        }
    } else {
        None
    };
    let drag_label = pane_label.clone();
    let hover_bg = bt.element_hover;
    let raised_hover_bg = bt.surface_raised_hover;
    let danger_hover = bt.danger.opacity(0.14);

    // AgentView paints its own themed pane tint, including pane opacity.
    let agent_canvas = matches!(workspace.model.panes.get(&pane_id), Some(PaneDescriptor::Agent { .. }));
    let card_bg = if is_terminal_pane {
        frame.term_pane_bg
    } else if !draw_card_frame || agent_canvas {
        gpui::transparent_black()
    } else {
        frame.pane_bg
    };

    div()
        .id(("pane-card", pane_key))
        .group(card_group.clone())
        .relative()
        .size_full()
        .when(draw_card_frame, |el| el.p(px(1.0)))
        .flex()
        .flex_col()
        .rounded(card_radius)
        .bg(card_bg)
        .overflow_hidden()
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<DraggedPane>()
                .is_some_and(|drag| drag.pane_id != pane_id)
        })
        .on_drag_move::<DraggedPane>(cx.listener(
            move |this, event: &DragMoveEvent<DraggedPane>, _, cx| {
                let source = event.drag(cx).pane_id;
                if source == pane_id {
                    return;
                }
                if event.bounds.contains(&event.event.position) {
                    let zone = compute_drop_zone(
                        f32::from(event.event.position.x),
                        f32::from(event.event.position.y),
                        event.bounds,
                    );
                    this.update_pane_drop_target(source, Some((pane_id, zone)), cx);
                } else if this
                    .pane_drop_target
                    .is_some_and(|(target_id, _)| target_id == pane_id)
                {
                    this.update_pane_drop_target(source, None, cx);
                }
            },
        ))
        .on_drop::<DraggedPane>(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
            this.finish_pane_drop(dragged.pane_id, pane_id, window, cx);
        }))
        // Subtle 26px multi-pane micro-header strip ONLY when >1 pane or maximized
        .when(show_chrome_strip, |el| {
            el.child(
                div()
                    .id(("pane-chrome-strip", pane_key))
                    .relative()
                    .h(px(26.0))
                    .w_full()
                    .px(px(10.0))
                    .flex_none()
                    .font_family(bt.font_sans.clone())
                    .rounded_t(inner_radius)
                    .overflow_hidden()
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .when(show_focus_top_bar, |strip| {
                        strip.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(px(2.0))
                                .bg(bt.accent),
                        )
                    })
                    .child(
                        div()
                            .id(("pane-drag-handle", pane_key))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(5.5))
                            .cursor(if is_drag_source {
                                CursorStyle::ClosedHand
                            } else {
                                CursorStyle::OpenHand
                            })
                            .on_drag(DraggedPane { pane_id }, move |_, _, _, cx| {
                                let label = drag_label.clone();
                                cx.new(|_| DraggedPaneGhost { label })
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.jump_to_pane(pane_id, window, cx);
                                cx.stop_propagation();
                            }))
                            .when(is_terminal_pane, |el| {
                                el.child(
                                    bicons::icon(pane_glyph)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(if is_focused {
                                            bt.accent
                                        } else {
                                            bt.text_faint
                                        }),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .font_weight(if is_focused {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_focused {
                                            bt.text
                                        } else {
                                            bt.text_muted
                                        })
                                        .truncate()
                                        .child(pane_label.clone()),
                                )
                            })
                            .when(!is_terminal_pane, |el| {
                                el.child(render_pane_grip_dots(if is_focused {
                                    bt.text_muted
                                } else {
                                    bt.text_faint
                                }))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_focused {
                                            bt.text_muted
                                        } else {
                                            bt.text_faint
                                        })
                                        .truncate()
                                        .child(pane_kind_tag),
                                )
                            })
                            .when_some(pane_activity_el, |el, indicator| {
                                el.child(div().flex_none().flex().items_center().child(indicator))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_none()
                            .child(
                                div()
                                    .id(("pane-split-right-btn", pane_key))
                                    .size(px(18.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::with_keystroke("Split Right", "⌘D", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.jump_to_pane(pane_id, window, cx);
                                        this.split_focused_pane(SplitAxis::Horizontal, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Columns2)
                                            .size(px(10.5))
                                            .text_color(bt.text_muted),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("pane-split-down-btn", pane_key))
                                    .size(px(18.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::with_keystroke("Split Down", "⌘⇧D", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.jump_to_pane(pane_id, window, cx);
                                        this.split_focused_pane(SplitAxis::Vertical, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Rows2)
                                            .size(px(10.5))
                                            .text_color(bt.text_muted),
                                    ),
                            )
                            .child(if is_maximized {
                                div()
                                    .id(("pane-restore-btn", pane_key))
                                    .h(px(18.0))
                                    .px(px(6.0))
                                    .rounded(px(4.5))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .hover(move |s| s.bg(raised_hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_maximize_pane(pane_id, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Minimize2)
                                            .size(px(10.0))
                                            .text_color(bt.text_muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.text)
                                            .child("Restore"),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .id(("pane-max-btn", pane_key))
                                    .size(px(18.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Maximize Pane", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_maximize_pane(pane_id, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::Maximize2)
                                            .size(px(10.5))
                                            .text_color(bt.text_muted),
                                    )
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .id(("pane-close-btn", pane_key))
                                    .size(px(18.0))
                                    .rounded(px(4.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(danger_hover))
                                    .tooltip(|window, cx| {
                                        Tooltip::with_keystroke("Close Pane", "⌘W", window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_specific_pane(pane_id, window, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(10.5))
                                            .text_color(bt.text_muted),
                                    ),
                            ),
                    ),
            )
        })
        // Edge-to-edge surface content below the chrome strip
        .when_some(workspace.pane_surfaces.get(&pane_id), |el, surface| {
            let dim_opacity = if is_drag_source {
                0.65
            } else if multi_pane && !is_focused && !is_maximized {
                frame.unfocused_opacity
            } else {
                1.0
            };
            let content_div = div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .opacity(dim_opacity);
            let content_div = if show_chrome_strip {
                content_div.rounded_b(inner_radius)
            } else {
                content_div.rounded(inner_radius)
            };
            el.child(content_div.child(surface.render_any()))
        })
        .when_some(drop_zone, |el, zone| {
            el.child(render_minimal_drop_preview(zone, bt))
        })
        // Crisp 1px rounded card border overlay ONLY when framed (multi-pane or outer margin > 0)
        .when(draw_card_frame, |el| {
            el.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(card_radius)
                    .border_1()
                    .border_color(border_color)
                    .when(multi_pane && !is_focused && drop_zone.is_none() && !is_drag_source, |b| {
                        b.group_hover(card_group, move |s| s.border_color(hover_border))
                    }),
            )
        })
        .into_any_element()
}

fn render_node(
    workspace: &WorkspaceView,
    node: &SplitNode,
    focused_pane: PaneId,
    multi_pane: bool,
    frame: PaneFrameConfig,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> AnyElement {
    match node {
        SplitNode::Leaf { pane_id } => {
            let pane_id = *pane_id;
            let is_focused = pane_id == focused_pane;
            render_leaf_card(workspace, pane_id, is_focused, multi_pane, false, frame, bt, cx)
        }
        SplitNode::Split {
            id,
            axis,
            ratio,
            first,
            second,
        } => {
            let split_id = *id;
            let split_key = split_id.0.as_u64_pair().0;
            let axis = *axis;
            let clamped_ratio = ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
            let divider_size = gpui::px(
                (SPLIT_HANDLE_HIT * crate::theme::app_zoom()).max(f32::from(frame.pane_gutter)),
            );
            let is_resizing = workspace
                .active_split_resize
                .is_some_and(|(active_id, _)| active_id == split_id);
            let split_bounds_ref = Rc::clone(&workspace.split_bounds);

            let first_el = render_node(workspace, first, focused_pane, multi_pane, frame, bt, cx);
            let second_el = render_node(workspace, second, focused_pane, multi_pane, frame, bt, cx);

            let first_grow = clamped_ratio;
            let second_grow = 1.0 - clamped_ratio;

            let record_bounds = move |children: Vec<Bounds<Pixels>>,
                                      _window: &mut gpui::Window,
                                      _cx: &mut gpui::App| {
                if let (Some(first_b), Some(last_b)) = (children.first(), children.last()) {
                    let min_x = first_b.origin.x.min(last_b.origin.x);
                    let min_y = first_b.origin.y.min(last_b.origin.y);
                    let max_x = (first_b.origin.x + first_b.size.width)
                        .max(last_b.origin.x + last_b.size.width);
                    let max_y = (first_b.origin.y + first_b.size.height)
                        .max(last_b.origin.y + last_b.size.height);
                    split_bounds_ref.borrow_mut().insert(
                        split_id,
                        Bounds {
                            origin: Point::new(min_x, min_y),
                            size: Size::new(max_x - min_x, max_y - min_y),
                        },
                    );
                }
            };

            let container = match axis {
                SplitAxis::Horizontal => div()
                    .size_full()
                    .flex()
                    .flex_row()
                    .on_children_prepainted(record_bounds)
                    .child(
                        div()
                            .h_full()
                            .min_w_0()
                            .flex_basis(px(0.0))
                            .style_flex_grow(first_grow)
                            .child(first_el),
                    )
                    .child(render_divider(
                        split_id,
                        split_key,
                        axis,
                        divider_size,
                        is_resizing,
                        bt,
                        cx,
                    ))
                    .child(
                        div()
                            .h_full()
                            .min_w_0()
                            .flex_basis(px(0.0))
                            .style_flex_grow(second_grow)
                            .child(second_el),
                    ),
                SplitAxis::Vertical => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(record_bounds)
                    .child(
                        div()
                            .w_full()
                            .min_h_0()
                            .flex_basis(px(0.0))
                            .style_flex_grow(first_grow)
                            .child(first_el),
                    )
                    .child(render_divider(
                        split_id,
                        split_key,
                        axis,
                        divider_size,
                        is_resizing,
                        bt,
                        cx,
                    ))
                    .child(
                        div()
                            .w_full()
                            .min_h_0()
                            .flex_basis(px(0.0))
                            .style_flex_grow(second_grow)
                            .child(second_el),
                    ),
            };

            container.into_any_element()
        }
    }
}

/// Clean Bezel drop preview: subtle translucent `drop_target` wash + crisp `accent` edge bar.
fn render_minimal_drop_preview(zone: PaneDropZone, bt: &BezelTheme) -> AnyElement {
    let wash = bt.drop_target;
    let accent = bt.accent;
    let radius = px(BezelTheme::button_radius());

    let preview = match zone {
        PaneDropZone::Center => div()
            .absolute()
            .inset(px(4.0))
            .rounded(radius)
            .bg(wash)
            .border_2()
            .border_color(accent),
        PaneDropZone::Left => div()
            .absolute()
            .top(px(4.0))
            .bottom(px(4.0))
            .left(px(4.0))
            .w(relative(0.49))
            .rounded(radius)
            .bg(wash)
            .border_l_2()
            .border_color(accent),
        PaneDropZone::Right => div()
            .absolute()
            .top(px(4.0))
            .bottom(px(4.0))
            .right(px(4.0))
            .w(relative(0.49))
            .rounded(radius)
            .bg(wash)
            .border_r_2()
            .border_color(accent),
        PaneDropZone::Top => div()
            .absolute()
            .top(px(4.0))
            .left(px(4.0))
            .right(px(4.0))
            .h(relative(0.49))
            .rounded(radius)
            .bg(wash)
            .border_t_2()
            .border_color(accent),
        PaneDropZone::Bottom => div()
            .absolute()
            .bottom(px(4.0))
            .left(px(4.0))
            .right(px(4.0))
            .h(relative(0.49))
            .rounded(radius)
            .bg(wash)
            .border_b_2()
            .border_color(accent),
    };

    preview.into_any_element()
}

/// Crisp 1px hairline divider (`bt.border_faint` at rest -> `bt.accent` on hover/drag)
/// centered inside a 9px grab target (`SPLIT_HANDLE_HIT`).
fn render_divider(
    split_id: SplitId,
    split_key: u64,
    axis: SplitAxis,
    divider_size: Pixels,
    is_resizing: bool,
    bt: &BezelTheme,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let group_name = SharedString::from(format!("split-div-grp-{split_key}"));
    let accent = bt.accent;
    let idle_line = bt.border_faint;

    let base = div()
        .id(("split-div", split_key))
        .group(group_name.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if event.click_count >= 2 {
                    this.reset_split_ratio(split_id, cx);
                } else {
                    this.begin_split_resize(split_id, axis, cx);
                }
                cx.stop_propagation();
            }),
        );

    match axis {
        SplitAxis::Horizontal => base
            .w(divider_size)
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .child(
                div()
                    .w(if is_resizing { px(2.0) } else { px(1.0) })
                    .h_full()
                    .bg(if is_resizing { accent } else { idle_line })
                    .group_hover(group_name, move |s| s.w(px(2.0)).bg(accent)),
            ),
        SplitAxis::Vertical => base
            .h(divider_size)
            .w_full()
            .cursor(CursorStyle::ResizeUpDown)
            .child(
                div()
                    .h(if is_resizing { px(2.0) } else { px(1.0) })
                    .w_full()
                    .bg(if is_resizing { accent } else { idle_line })
                    .group_hover(group_name, move |s| s.h(px(2.0)).bg(accent)),
            ),
    }
}

fn extension_icon_glyph(icon: &str) -> &'static [u8] {
    match icon.to_lowercase().as_str() {
        "sparkles" | "agent" | "ai" => glyph::Sparkles,
        "bot" => glyph::Bot,
        "pi" => glyph::Pi,
        "code" | "editor" => glyph::Code,
        "globe" | "browser" => glyph::Globe,
        "folder-tree" | "files" => glyph::FolderTree,
        "git-branch" | "worktrees" => glyph::GitBranch,
        "git-commit" | "scm" => glyph::GitCommitHorizontal,
        "file-diff" | "diff" => glyph::FileDiff,
        "search" => glyph::Search,
        "kanban" | "tasks" => glyph::Kanban,
        "inbox" => glyph::Inbox,
        "zap" | "automations" => glyph::Zap,
        "file-text" | "notes" => glyph::FileText,
        "layout-grid" | "design" => glyph::LayoutGrid,
        "whiteboard" | "pencil" | "pen-tool" => glyph::Pencil,
        "send" | "api-client" | "http" => glyph::Send,
        "database" | "db-client" | "sql" => glyph::Database,
        "terminal" => glyph::Terminal,
        _ => glyph::Puzzle,
    }
}

trait FlexGrowExt: Styled {
    fn style_flex_grow(mut self, grow: f32) -> Self {
        self.style().flex_grow = Some(grow);
        self
    }
}

impl FlexGrowExt for gpui::Div {}
