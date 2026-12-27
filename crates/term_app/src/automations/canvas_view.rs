use super::{
    AutomationsPaneEvent, AutomationsPaneView, CanvasSelection, NODE_CARD_H, NODE_CARD_W,
    NodeDragState, PanDragState, WiringState, edge_condition_color, event_source_icon,
    node_kind_color, node_kind_icon, run_status_color, step_status_color,
};
use crate::theme::{AppThemeState, ThemeTokens, mix_hsla, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, ClipboardItem, Context, Corners, CursorStyle, Edges,
    FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PathBuilder, Pixels, SharedString, StatefulInteractiveElement,
    Styled, Window, canvas, div, point, quad, size,
};
use std::path::PathBuf;
use std::rc::Rc;
use term_core::{
    AutomationWorkflow, CRON_PRESETS, CivilDateTime, ConditionRule, CronSchedule, EdgeCondition,
    EventSource, EventTriggerFilter, GitOperation, RunMode, RunStatus, ScheduleSpec,
    SimMockOutcome, StepRunRecord, StepRunStatus, TriggerSpec, ValidationSeverity,
    WorkflowNodeKind, WorkflowRun, automations_now_ms, describe_cron_human,
    format_duration_compact, local_tz_offset_secs, sample_event_for_source, truncate_one_line,
    validate_workflow,
};

impl AutomationsPaneView {
    pub(super) fn render_canvas_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let Some(wf) = self.active_workflow().cloned() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(
                    Icon::new(IconName::Workflow)
                        .size(px(28.0))
                        .text_color(tokens.text_faint),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.text_muted)
                        .child("Select or create a workflow to open the canvas."),
                )
                .into_any_element();
        };

        let active_run = self.active_run().cloned();
        let toolbar = self.render_canvas_toolbar(&wf, active_run.as_ref(), cx);
        let stage = self.render_canvas_stage(&wf, active_run.as_ref(), window, cx);
        let inspector = self.render_inspector(&wf, window, cx);
        let drawer = if self.run_drawer_open
            && let Some(run) = &active_run
        {
            Some(self.render_run_drawer(run, cx))
        } else {
            None
        };

        div()
            .size_full()
            .flex()
            .flex_row()
            .items_stretch()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(toolbar)
                    .child(div().flex_1().min_h_0().w_full().child(stage))
                    .when_some(drawer, |d, el| d.child(el)),
            )
            .child(inspector)
            .into_any_element()
    }

    fn render_canvas_toolbar(
        &self,
        wf: &AutomationWorkflow,
        active_run: Option<&WorkflowRun>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;

        let _ = hover_bg;
        let add_btn = |id: &'static str,
                       icon: IconName,
                       label: &'static str,
                       _accent: Hsla,
                       on_click: Box<
            dyn Fn(&mut AutomationsPaneView, &mut Window, &mut Context<AutomationsPaneView>),
        >| {
            Button::new(id)
                .label(label)
                .icon(icon)
                .xsmall()
                .outline()
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                }))
        };

        let zoom_pct = (self.zoom * 100.0).round() as i32;
        let has_sim_pass = active_run.is_some_and(|r| {
            r.mode == RunMode::Simulation
                && matches!(r.status, RunStatus::Succeeded | RunStatus::Warning)
        });

        div()
            .id("canvas-toolbar")
            .w_full()
            .h(px(40.0))
            .px(px(12.0))
            .flex_none()
            .bg(if tokens.is_dark {
                Hsla::white().opacity(0.025)
            } else {
                Hsla::black().opacity(0.02)
            })
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_faint)
                            .mr(px(2.0))
                            .child("ADD"),
                    )
                    .child(add_btn(
                        "canvas-add-agent",
                        IconName::Sparkles,
                        "OMP Agent",
                        tokens.accent,
                        Box::new(|this, w, cx| {
                            this.add_step_node(
                                "agent",
                                "OMP Agent",
                                WorkflowNodeKind::Agent {
                                    prompt: "Inspect {{workspace.cwd}} and complete the next step.\nPrevious output:\n{{prev.output}}".to_string(),
                                    model: String::new(),
                                    thinking: "auto".to_string(),
                                    approval_mode: "yolo".to_string(),
                                    tools: String::new(),
                                    read_only: false,
                                    max_cost_usd: Some(1.00),
                                    timeout_secs: 600,
                                },
                                w,
                                cx,
                            );
                        }),
                    ))
                    .child(add_btn(
                        "canvas-add-tests",
                        IconName::TestTubeDiagonal,
                        "Tests",
                        tokens.ansi_palette[2],
                        Box::new(|this, w, cx| {
                            this.add_step_node(
                                "tests",
                                "Run Tests",
                                WorkflowNodeKind::Tests {
                                    command: "cargo test --workspace".to_string(),
                                    subdir: String::new(),
                                    timeout_secs: 300,
                                    sim_outcome: SimMockOutcome::Auto,
                                },
                                w,
                                cx,
                            );
                        }),
                    ))
                    .child(add_btn(
                        "canvas-add-git",
                        IconName::GitBranch,
                        "Git",
                        tokens.ansi_palette[3],
                        Box::new(|this, w, cx| {
                            this.add_step_node(
                                "git",
                                "Git Step",
                                WorkflowNodeKind::Git {
                                    operation: GitOperation::Status,
                                    branch: String::new(),
                                    commit_message: String::new(),
                                    pr_title: String::new(),
                                    pr_body: String::new(),
                                    custom_args: String::new(),
                                },
                                w,
                                cx,
                            );
                        }),
                    ))
                    .child(add_btn(
                        "canvas-add-cond",
                        IconName::Split,
                        "Condition",
                        tokens.ansi_palette[5],
                        Box::new(|this, w, cx| {
                            this.add_step_node(
                                "cond",
                                "Condition Gate",
                                WorkflowNodeKind::Condition {
                                    rule: ConditionRule::PreviousSucceeded,
                                    pattern: String::new(),
                                },
                                w,
                                cx,
                            );
                        }),
                    ))
                    .child(add_btn(
                        "canvas-add-notify",
                        IconName::BellRing,
                        "Notify",
                        kt.info,
                        Box::new(|this, w, cx| {
                            this.add_step_node(
                                "notify",
                                "Notify",
                                WorkflowNodeKind::Notify {
                                    title: "{{workflow.name}} finished".to_string(),
                                    body: "{{prev.output}}".to_string(),
                                    severity: "completed".to_string(),
                                },
                                w,
                                cx,
                            );
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("canvas-sim-branch-toggle")
                            .label(if self.sim_fail_branch {
                                "Sim: fail branch"
                            } else {
                                "Sim: pass branch"
                            })
                            .icon(IconName::FlaskConical)
                            .xsmall()
                            .outline()
                            .tooltip("Toggle whether Tests simulate passing or failing to preview recovery branches")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sim_fail_branch = !this.sim_fail_branch;
                                cx.notify();
                            })),
                    )
                    .when(has_sim_pass, |d| {
                        d.child(
                            Button::new("canvas-promote-live-btn")
                                .label("Promote to live")
                                .icon(IconName::Play)
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.start_live_run(cx);
                                })),
                        )
                    })
                    .child(
                        div()
                            .w(px(1.0))
                            .h(px(16.0))
                            .bg(tokens.border_subtle),
                    )
                    .child(
                        Button::new("canvas-auto-layout")
                            .icon(IconName::LayoutGrid)
                            .xsmall()
                            .ghost()
                            .tooltip("Auto-layout nodes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.auto_layout_active(cx);
                            })),
                    )
                    .child(
                        Button::new("canvas-zoom-out")
                            .icon(IconName::ZoomOut)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom - 0.1).clamp(0.5, 1.5);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("canvas-zoom-reset")
                            .px(px(4.0))
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.5))
                            .text_color(tokens.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fit_canvas(cx);
                            }))
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        Button::new("canvas-zoom-in")
                            .icon(IconName::ZoomIn)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = (this.zoom + 0.1).clamp(0.5, 1.5);
                                cx.notify();
                            })),
                    )
                    .when(active_run.is_some(), |d| {
                        d.child(
                            Button::new("canvas-toggle-drawer")
                                .icon(if self.run_drawer_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronUp
                                })
                                .label(if self.run_drawer_open { "Hide run" } else { "Show run" })
                                .xsmall()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.run_drawer_open = !this.run_drawer_open;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(wf.nodes.is_empty(), |d| d),
            )
            .into_any_element()
    }

    fn render_canvas_stage(
        &mut self,
        wf: &AutomationWorkflow,
        active_run: Option<&WorkflowRun>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let zoom = self.zoom;
        let pan_x = self.pan_x;
        let pan_y = self.pan_y;
        let bounds_writer = Rc::clone(&self.canvas_bounds);
        let anim_phase = self.anim_epoch.elapsed().as_secs_f32();
        let run_is_active = active_run.is_some_and(|r| r.status.is_active());

        // Precompute edges for GPU painting.
        struct PaintEdge {
            x1: f32,
            y1: f32,
            x2: f32,
            y2: f32,
            color: Hsla,
            selected: bool,
            traversed: bool,
            dimmed: bool,
        }
        let mut paint_edges = Vec::with_capacity(wf.edges.len());
        let mut edge_badges: Vec<(String, f32, f32, EdgeCondition, Hsla, bool)> = Vec::new();
        let has_run = active_run.is_some();

        for edge in &wf.edges {
            let (Some(from_n), Some(to_n)) = (wf.node_by_id(&edge.from), wf.node_by_id(&edge.to))
            else {
                continue;
            };
            let x1 = (from_n.x + NODE_CARD_W) * zoom + pan_x;
            let y1 = (from_n.y + NODE_CARD_H * 0.5) * zoom + pan_y;
            let x2 = to_n.x * zoom + pan_x;
            let y2 = (to_n.y + NODE_CARD_H * 0.5) * zoom + pan_y;
            let selected = self.selection == CanvasSelection::Edge(edge.id.clone());
            let traversed = active_run.is_some_and(|r| r.traversed_edges.contains(&edge.id));
            let base_color = edge_condition_color(edge.condition, &tokens, &kt);
            let color = if selected {
                tokens.accent
            } else if traversed {
                match edge.condition {
                    EdgeCondition::OnFailure => kt.danger,
                    EdgeCondition::OnSuccess => kt.success,
                    EdgeCondition::Always => tokens.accent,
                }
            } else {
                base_color
            };
            paint_edges.push(PaintEdge {
                x1,
                y1,
                x2,
                y2,
                color,
                selected,
                traversed,
                dimmed: has_run && !traversed && !selected,
            });
            let mx = (x1 + x2) * 0.5;
            let my = (y1 + y2) * 0.5;
            edge_badges.push((edge.id.clone(), mx, my, edge.condition, color, selected));
        }

        // Rubber-band edge while wiring from an output port.
        let rubber_wire = self.wiring.as_ref().and_then(|w| {
            let from_n = wf.node_by_id(&w.from_node)?;
            let (px_end, py_end) = self.pointer_canvas?;
            let x1 = (from_n.x + NODE_CARD_W) * zoom + pan_x;
            let y1 = (from_n.y + NODE_CARD_H * 0.5) * zoom + pan_y;
            Some((x1, y1, px_end, py_end, tokens.accent))
        });

        let dot_color = if tokens.is_dark {
            Hsla::white().opacity(0.085)
        } else {
            Hsla::black().opacity(0.095)
        };

        let bg_and_wires = canvas(
            move |bounds, _window, _cx| {
                bounds_writer.set(bounds);
                bounds
            },
            move |bounds: Bounds<Pixels>, _b, window, _cx| {
                let ox: f32 = bounds.origin.x.into();
                let oy: f32 = bounds.origin.y.into();
                let bw: f32 = bounds.size.width.into();
                let bh: f32 = bounds.size.height.into();

                // 1. Subtle architectural dot grid
                let step = (24.0 * zoom).clamp(14.0, 44.0);
                let start_x = pan_x.rem_euclid(step);
                let start_y = pan_y.rem_euclid(step);
                let mut gx = start_x;
                while gx < bw {
                    let mut gy = start_y;
                    while gy < bh {
                        window.paint_quad(quad(
                            Bounds::new(
                                point(gpui_kit::px(ox + gx), gpui_kit::px(oy + gy)),
                                size(gpui_kit::px(2.0), gpui_kit::px(2.0)),
                            ),
                            Corners::all(gpui_kit::px(1.0)),
                            dot_color,
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                        gy += step;
                    }
                    gx += step;
                }

                // 2. Paint cubic Bezier workflow edges + arrowheads + animated flow bead
                let draw_bezier = |x1: f32,
                                   y1: f32,
                                   x2: f32,
                                   y2: f32,
                                   color: Hsla,
                                   stroke_w: f32,
                                   pulse: bool,
                                   window: &mut Window| {
                    let dx = (x2 - x1).abs().max(56.0) * 0.48;
                    let c1x = x1 + dx;
                    let c1y = y1;
                    let c2x = x2 - dx;
                    let c2y = y2;

                    let eval_pt = |t: f32| -> (f32, f32) {
                        let u = 1.0 - t;
                        let px_v = u * u * u * x1
                            + 3.0 * u * u * t * c1x
                            + 3.0 * u * t * t * c2x
                            + t * t * t * x2;
                        let py_v = u * u * u * y1
                            + 3.0 * u * u * t * c1y
                            + 3.0 * u * t * t * c2y
                            + t * t * t * y2;
                        (ox + px_v, oy + py_v)
                    };

                    let mut stroke = PathBuilder::stroke(gpui_kit::px(stroke_w));
                    const SEGS: usize = 28;
                    for i in 0..=SEGS {
                        let (px_v, py_v) = eval_pt(i as f32 / SEGS as f32);
                        let p = point(gpui_kit::px(px_v), gpui_kit::px(py_v));
                        if i == 0 {
                            stroke.move_to(p);
                        } else {
                            stroke.line_to(p);
                        }
                    }
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, color);
                    }

                    // Arrowhead at target input port
                    let (ax, ay) = eval_pt(1.0);
                    let (bx, by) = eval_pt(0.92);
                    let ang = (ay - by).atan2(ax - bx);
                    let len = 8.0 * zoom.clamp(0.75, 1.15);
                    let spread = 0.44f32;
                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(point(gpui_kit::px(ax), gpui_kit::px(ay)));
                    arrow.line_to(point(
                        gpui_kit::px(ax - len * (ang - spread).cos()),
                        gpui_kit::px(ay - len * (ang - spread).sin()),
                    ));
                    arrow.line_to(point(
                        gpui_kit::px(ax - len * (ang + spread).cos()),
                        gpui_kit::px(ay - len * (ang + spread).sin()),
                    ));
                    arrow.close();
                    if let Ok(path) = arrow.build() {
                        window.paint_path(path, color);
                    }

                    // Animated directional bead on traversed wires during active simulation/live run
                    if pulse {
                        let t = (anim_phase * 0.72).fract();
                        let (px_b, py_b) = eval_pt(t);
                        let r = 3.8 * zoom.clamp(0.75, 1.2);
                        window.paint_quad(quad(
                            Bounds::new(
                                point(gpui_kit::px(px_b - r), gpui_kit::px(py_b - r)),
                                size(gpui_kit::px(r * 2.0), gpui_kit::px(r * 2.0)),
                            ),
                            Corners::all(gpui_kit::px(r)),
                            color,
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }
                };

                for e in &paint_edges {
                    let c = if e.dimmed {
                        e.color.opacity(0.26)
                    } else if e.traversed || e.selected {
                        e.color
                    } else {
                        e.color.opacity(0.72)
                    };
                    let w = if e.selected || e.traversed { 2.4 } else { 1.75 };
                    draw_bezier(e.x1, e.y1, e.x2, e.y2, c, w, e.traversed && run_is_active, window);
                }

                if let Some((x1, y1, x2, y2, c)) = rubber_wire {
                    draw_bezier(x1, y1, x2, y2, c.opacity(0.88), 2.2, false, window);
                }
            },
        )
        .size_full();

        // Midpoint edge pills (click to select or cycle condition)
        let edge_pill_els: Vec<AnyElement> = edge_badges
            .into_iter()
            .map(|(eid, mx, my, cond, color, selected)| {
                let eid_click = eid.clone();
                let pill_text = cond.badge().unwrap_or("•");
                let show_full = cond != EdgeCondition::Always || selected;
                div()
                    .id(SharedString::from(format!("edge-pill-{eid}")))
                    .absolute()
                    .left(gpui_kit::px(mx - if show_full { 22.0 } else { 10.0 }))
                    .top(gpui_kit::px(my - 10.0))
                    .h(gpui_kit::px(20.0))
                    .px(gpui_kit::px(if show_full { 7.0 } else { 5.0 }))
                    .rounded_full()
                    .bg(if selected {
                        tokens.accent
                    } else {
                        tokens.surface_dialog
                    })
                    .border_1()
                    .border_color(if selected { tokens.accent } else { color.opacity(0.65) })
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(gpui_kit::px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if selected {
                        Hsla::white()
                    } else if show_full {
                        color
                    } else {
                        tokens.text_faint
                    })
                    .tooltip(|w, cx| {
                        Tooltip::new("Click to select wire · Right-click to cycle Always / Pass / Fail")
                            .build(w, cx)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.select_edge(eid_click.clone(), cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            this.cycle_edge_condition(&eid, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(pill_text)
                    .into_any_element()
            })
            .collect();

        // Render interactive node cards
        let wiring_active = self.wiring.is_some();
        let node_cards: Vec<AnyElement> = wf
            .nodes
            .iter()
            .map(|node| {
                let nid = node.id.clone();
                let is_trigger = matches!(node.kind, WorkflowNodeKind::Trigger { .. });
                let selected = self.selection == CanvasSelection::Node(nid.clone());
                let kind_c = node_kind_color(&node.kind, &tokens, &kt);
                let step_rec = active_run.and_then(|r| r.step_for_node(&nid));
                let step_mode = active_run.map(|r| r.mode).unwrap_or(RunMode::Simulation);
                let is_skipped =
                    step_rec.is_some_and(|s| s.status == StepRunStatus::Skipped);

                let sx = node.x * zoom + pan_x;
                let sy = node.y * zoom + pan_y;
                let sw = NODE_CARD_W * zoom;
                let sh = NODE_CARD_H * zoom;

                let card_bg = if tokens.is_dark {
                    mix_hsla(tokens.surface_dialog, tokens.pane_bg, 0.25)
                } else {
                    Hsla::white().opacity(0.95)
                };
                let border_c = if selected {
                    tokens.accent
                } else if let Some(sr) = step_rec {
                    step_status_color(sr.status, &tokens, &kt).opacity(0.75)
                } else {
                    tokens.border_strong
                };

                let nid_drag = nid.clone();
                let nid_in = nid.clone();
                let nid_out = nid.clone();
                let orig_x = node.x;
                let orig_y = node.y;

                div()
                    .id(SharedString::from(format!("wf-node-{nid}")))
                    .absolute()
                    .left(gpui_kit::px(sx))
                    .top(gpui_kit::px(sy))
                    .w(gpui_kit::px(sw))
                    .h(gpui_kit::px(sh))
                    .rounded(gpui_kit::px(10.0 * zoom))
                    .bg(card_bg)
                    .border_1()
                    .border_color(border_c)
                    .when(is_skipped, |d| d.opacity(0.46))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            // If user was wiring from another node, clicking a non-trigger node completes the wire!
                            if let Some(w) = this.wiring.take() {
                                if !is_trigger && w.from_node != nid_drag {
                                    this.connect_nodes(w.from_node, nid_drag.clone(), w.condition, cx);
                                }
                                cx.stop_propagation();
                                return;
                            }
                            this.select_node(nid_drag.clone(), window, cx);
                            this.dragging_node = Some(NodeDragState {
                                node_id: nid_drag.clone(),
                                start_mouse_x: f32::from(ev.position.x),
                                start_mouse_y: f32::from(ev.position.y),
                                orig_x,
                                orig_y,
                                moved: false,
                            });
                            cx.stop_propagation();
                        }),
                    )
                    // Top accent bar + card content
                    .child(
                        div()
                            .size_full()
                            .rounded(gpui_kit::px(9.0 * zoom))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
                                    .h(gpui_kit::px(3.0))
                                    .flex_none()
                                    .bg(kind_c),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .px(gpui_kit::px(11.0 * zoom))
                                    .py(gpui_kit::px(8.0 * zoom))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(gpui_kit::px(6.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(gpui_kit::px(5.0))
                                                    .min_w_0()
                                                    .child(
                                                        Icon::new(node_kind_icon(&node.kind))
                                                            .size(gpui_kit::px(12.5 * zoom))
                                                            .text_color(kind_c),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(tokens.ui_mono.clone())
                                                            .text_size(gpui_kit::px(9.5 * zoom))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(kind_c)
                                                            .child(node.kind.type_label()),
                                                    ),
                                            )
                                            .when_some(step_rec, |d, sr| {
                                                let sc = step_status_color(sr.status, &tokens, &kt);
                                                d.child(
                                                    div()
                                                        .px(gpui_kit::px(5.5))
                                                        .py(gpui_kit::px(1.5))
                                                        .rounded(gpui_kit::px(4.5))
                                                        .bg(sc.opacity(0.16))
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(gpui_kit::px(9.0 * zoom))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(sc)
                                                        .child(sr.status.label(step_mode)),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_sans.clone())
                                            .text_size(gpui_kit::px(12.5 * zoom))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .truncate()
                                            .child(node.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(gpui_kit::px(10.0 * zoom))
                                            .text_color(tokens.text_faint)
                                            .truncate()
                                            .child(
                                                step_rec
                                                    .filter(|s| !s.summary.is_empty())
                                                    .map(|s| s.summary.clone())
                                                    .unwrap_or_else(|| node.kind.summary()),
                                            ),
                                    ),
                            ),
                    )
                    // Input Port (left center) for all non-trigger nodes
                    .when(!is_trigger, |d| {
                        let port_r = 6.5 * zoom;
                        d.child(
                            div()
                                .id(SharedString::from(format!("port-in-{nid_in}")))
                                .absolute()
                                .left(gpui_kit::px(-port_r))
                                .top(gpui_kit::px(sh * 0.5 - port_r))
                                .w(gpui_kit::px(port_r * 2.0))
                                .h(gpui_kit::px(port_r * 2.0))
                                .rounded_full()
                                .bg(if wiring_active {
                                    tokens.accent
                                } else {
                                    tokens.surface_dialog
                                })
                                .border_2()
                                .border_color(if wiring_active {
                                    Hsla::white()
                                } else {
                                    tokens.border_strong
                                })
                                .tooltip(|w, cx| Tooltip::new("Input port").build(w, cx))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(w) = this.wiring.take() {
                                            this.connect_nodes(w.from_node, nid_in.clone(), w.condition, cx);
                                        }
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                    })
                    // Output Port (right center) — click to start wiring to any target step
                    .child({
                        let port_r = 6.5 * zoom;
                        let is_src = self
                            .wiring
                            .as_ref()
                            .is_some_and(|w| w.from_node == nid_out);
                        div()
                            .id(SharedString::from(format!("port-out-{nid_out}")))
                            .absolute()
                            .right(gpui_kit::px(-port_r))
                            .top(gpui_kit::px(sh * 0.5 - port_r))
                            .w(gpui_kit::px(port_r * 2.0))
                            .h(gpui_kit::px(port_r * 2.0))
                            .rounded_full()
                            .bg(if is_src { tokens.accent } else { kind_c })
                            .border_2()
                            .border_color(tokens.surface_dialog)
                            .tooltip(|w, cx| {
                                Tooltip::new("Click to wire this step to another step").build(w, cx)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.wiring = Some(WiringState {
                                        from_node: nid_out.clone(),
                                        condition: EdgeCondition::Always,
                                    });
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                    })
                    .into_any_element()
            })
            .collect();

        // Hint pill when actively wiring
        let wire_hint = self.wiring.as_ref().map(|w| {
            div()
                .absolute()
                .top(px(12.0))
                .left(px(14.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(tokens.accent)
                .text_color(Hsla::white())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .child(format!(
                    "Wiring from `{}` — click any target step or press Esc to cancel",
                    w.from_node
                ))
        });

        div()
            .id("workflow-canvas-stage")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(if tokens.is_dark {
                mix_hsla(tokens.term_bg, tokens.pane_bg, 0.45)
            } else {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.35)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    this.template_menu_open = false;
                    if this.wiring.is_some() {
                        this.wiring = None;
                        cx.notify();
                        return;
                    }
                    this.clear_selection(window, cx);
                    this.panning = Some(PanDragState {
                        start_mouse_x: f32::from(ev.position.x),
                        start_mouse_y: f32::from(ev.position.y),
                        orig_pan_x: this.pan_x,
                        orig_pan_y: this.pan_y,
                    });
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let bounds = this.canvas_bounds.get();
                let local_x = f32::from(ev.position.x) - f32::from(bounds.origin.x);
                let local_y = f32::from(ev.position.y) - f32::from(bounds.origin.y);
                this.pointer_canvas = Some((local_x, local_y));

                if let Some(drag) = &mut this.dragging_node {
                    let dx = (f32::from(ev.position.x) - drag.start_mouse_x) / this.zoom;
                    let dy = (f32::from(ev.position.y) - drag.start_mouse_y) / this.zoom;
                    if dx.abs() > 2.0 || dy.abs() > 2.0 {
                        drag.moved = true;
                    }
                    let nx = ((drag.orig_x + dx) / 16.0).round() * 16.0;
                    let ny = ((drag.orig_y + dy) / 16.0).round() * 16.0;
                    let nid = drag.node_id.clone();
                    if let Some(wf_id) = this.selected_workflow_id
                        && let Some(wf) =
                            this.snapshot.workflows.iter_mut().find(|w| w.id == wf_id)
                        && let Some(n) = wf.node_by_id_mut(&nid)
                    {
                        n.x = nx.max(16.0);
                        n.y = ny.max(16.0);
                    }
                    cx.notify();
                } else if let Some(pan) = this.panning {
                    let dx = f32::from(ev.position.x) - pan.start_mouse_x;
                    let dy = f32::from(ev.position.y) - pan.start_mouse_y;
                    this.pan_x = pan.orig_pan_x + dx;
                    this.pan_y = pan.orig_pan_y + dy;
                    cx.notify();
                } else if this.wiring.is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if let Some(drag) = this.dragging_node.take()
                        && drag.moved
                        && let Some(wf_id) = this.selected_workflow_id
                        && let Some((nx, ny)) = this
                            .snapshot
                            .workflows
                            .iter()
                            .find(|w| w.id == wf_id)
                            .and_then(|w| w.node_by_id(&drag.node_id))
                            .map(|n| (n.x, n.y))
                    {
                        let nid = drag.node_id;
                        this.mutate_active_workflow(
                            |wf| {
                                if let Some(n) = wf.node_by_id_mut(&nid) {
                                    n.x = nx;
                                    n.y = ny;
                                }
                            },
                            cx,
                        );
                    }
                    this.panning = None;
                }),
            )
            .child(bg_and_wires)
            .children(edge_pill_els)
            .children(node_cards)
            .when_some(wire_hint, |d, el| d.child(el))
            .into_any_element()
    }

    // ── Context-Sensitive Right Inspector ────────────────────────────────────

    fn render_inspector(
        &mut self,
        wf: &AutomationWorkflow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let body: AnyElement = match &self.selection {
            CanvasSelection::Node(nid) => {
                if let Some(node) = wf.node_by_id(nid).cloned() {
                    self.render_node_inspector(wf, &node, window, cx)
                } else {
                    self.render_workflow_overview_inspector(wf, cx)
                }
            }
            CanvasSelection::Edge(eid) => {
                if let Some(edge) = wf.edges.iter().find(|e| e.id == *eid).cloned() {
                    self.render_edge_inspector(wf, &edge, cx)
                } else {
                    self.render_workflow_overview_inspector(wf, cx)
                }
            }
            CanvasSelection::None => self.render_workflow_overview_inspector(wf, cx),
        };

        div()
            .id("workflow-inspector")
            .w(px(316.0))
            .h_full()
            .flex_none()
            .bg(if tokens.is_dark {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.35)
            } else {
                mix_hsla(tokens.pane_bg, tokens.rail_bg, 0.45)
            })
            .border_l_1()
            .border_color(tokens.border_subtle)
            .flex()
            .flex_col()
            .child(
                div()
                    .id("workflow-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(body),
            )
            .into_any_element()
    }

    fn render_workflow_overview_inspector(
        &self,
        wf: &AutomationWorkflow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let issues = validate_workflow(wf);
        let wf_id = wf.id;
        let recent_runs: Vec<WorkflowRun> = self
            .snapshot
            .runs
            .iter()
            .filter(|r| r.workflow_id == wf_id)
            .take(6)
            .cloned()
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_heading("WORKFLOW", &tokens))
            .child(labeled_field("Name", Input::new(&self.wf_name_input).small(), &tokens))
            .child(labeled_field(
                "Description",
                Input::new(&self.wf_desc_input).small(),
                &tokens,
            ))
            .child(labeled_field(
                "Working directory",
                Input::new(&self.wf_cwd_input).small(),
                &tokens,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("wf-dup-btn")
                            .label("Duplicate")
                            .icon(IconName::Copy)
                            .xsmall()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.duplicate_active_workflow(window, cx);
                            })),
                    )
                    .child(
                        Button::new("wf-req-del-btn")
                            .label("Delete")
                            .icon(IconName::Trash)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_delete_id = Some(wf_id);
                                cx.notify();
                            })),
                    ),
            )
            .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
            .child(section_heading("PREFLIGHT VALIDATION", &tokens))
            .child(if issues.is_empty() {
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(kt.success.opacity(0.10))
                    .border_1()
                    .border_color(kt.success.opacity(0.28))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .size(px(13.0))
                            .text_color(kt.success),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(tokens.text)
                            .child("DAG valid · Ready to simulate or run"),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .children(issues.into_iter().enumerate().map(|(ix, issue)| {
                        let is_err = issue.severity == ValidationSeverity::Error;
                        let col = if is_err { kt.danger } else { kt.warning };
                        let target = issue.node_id.clone();
                        div()
                            .id(SharedString::from(format!("val-iss-{ix}")))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.5))
                            .bg(col.opacity(0.11))
                            .border_1()
                            .border_color(col.opacity(0.32))
                            .flex()
                            .items_start()
                            .gap(px(6.0))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(nid) = &target {
                                    this.select_node(nid.clone(), window, cx);
                                }
                            }))
                            .child(
                                Icon::new(if is_err {
                                    IconName::CircleX
                                } else {
                                    IconName::TriangleAlert
                                })
                                .size(px(12.0))
                                .text_color(col),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text)
                                    .child(issue.message),
                            )
                    }))
                    .into_any_element()
            })
            .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
            .child(section_heading("RECENT RUNS", &tokens))
            .child(if recent_runs.is_empty() {
                div()
                    .text_size(px(11.5))
                    .text_color(tokens.text_faint)
                    .child("No runs yet. Click Simulate to dry-run this workflow safely.")
                    .into_any_element()
            } else {
                let hover_bg = tokens.hover_bg;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(recent_runs.into_iter().map(|r| {
                        let rid = r.id;
                        let sc = run_status_color(r.status, r.mode, &tokens, &kt);
                        let dt = CivilDateTime::from_unix_ms(r.started_at_ms, local_tz_offset_secs());
                        div()
                            .id(SharedString::from(format!("insp-run-{rid}")))
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.5))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_run_id = Some(rid);
                                this.run_drawer_open = true;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(sc))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(tokens.text)
                                            .truncate()
                                            .child(format!(
                                                "{} · {}",
                                                r.mode.label(),
                                                dt.format_short()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(sc)
                                    .child(format_duration_compact(r.duration_ms())),
                            )
                    }))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_edge_inspector(
        &self,
        wf: &AutomationWorkflow,
        edge: &term_core::WorkflowEdge,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let from_name = wf
            .node_by_id(&edge.from)
            .map(|n| n.label.clone())
            .unwrap_or_else(|| edge.from.clone());
        let to_name = wf
            .node_by_id(&edge.to)
            .map(|n| n.label.clone())
            .unwrap_or_else(|| edge.to.clone());
        let eid = edge.id.clone();
        let eid_del = eid.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(section_heading("CONNECTION", &tokens))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child(from_name))
                    .child(Icon::new(IconName::ArrowRight).size(px(12.0)).text_color(tokens.text_faint))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child(to_name)),
            )
            .child(section_heading("ROUTING CONDITION", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.0))
                    .children(EdgeCondition::ALL.iter().copied().map(|cond| {
                        let active = edge.condition == cond;
                        let eid_c = eid.clone();
                        let col = edge_condition_color(cond, &tokens, &kt);
                        chip_button(
                            SharedString::from(format!("edge-cond-{cond:?}")),
                            cond.label(),
                            active,
                            col,
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.set_edge_condition(&eid_c, cond, cx);
                            }),
                        )
                    })),
            )
            .child(
                Button::new("edge-delete-btn")
                    .label("Delete connection")
                    .icon(IconName::Trash)
                    .small()
                    .danger()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete_edge(&eid_del, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_node_inspector(
        &self,
        wf: &AutomationWorkflow,
        node: &term_core::WorkflowNode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let nid = node.id.clone();
        let is_trigger = matches!(node.kind, WorkflowNodeKind::Trigger { .. });
        let kind_c = node_kind_color(&node.kind, &tokens, &kt);

        let kind_specific: AnyElement = match &node.kind {
            WorkflowNodeKind::Trigger { trigger } => {
                self.render_trigger_node_inspector(trigger, cx)
            }
            WorkflowNodeKind::Agent {
                thinking,
                approval_mode,
                read_only,
                ..
            } => self.render_agent_node_inspector(thinking, approval_mode, *read_only, cx),
            WorkflowNodeKind::Tests { sim_outcome, .. } => {
                self.render_tests_node_inspector(*sim_outcome, cx)
            }
            WorkflowNodeKind::Git { operation, .. } => {
                self.render_git_node_inspector(*operation, cx)
            }
            WorkflowNodeKind::Condition { rule, .. } => {
                self.render_condition_node_inspector(*rule, cx)
            }
            WorkflowNodeKind::Notify { severity, .. } => {
                self.render_notify_node_inspector(severity, cx)
            }
        };

        // Accessible edge manager for connecting/disconnecting outgoing wires without requiring mouse drag.
        let outgoing = wf.outgoing_edges(&nid);
        let connect_candidates: Vec<(String, String)> = wf
            .nodes
            .iter()
            .filter(|other| {
                other.id != nid
                    && !matches!(other.kind, WorkflowNodeKind::Trigger { .. })
                    && !outgoing.iter().any(|e| e.to == other.id)
            })
            .map(|n| (n.id.clone(), n.label.clone()))
            .collect();

        let nid_del = nid.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Icon::new(node_kind_icon(&node.kind))
                                    .size(px(14.0))
                                    .text_color(kind_c),
                            )
                            .child(
                                div()
                                    .font_size_label(&tokens)
                                    .text_color(kind_c)
                                    .child(node.kind.type_label().to_uppercase()),
                            ),
                    )
                    .when(!is_trigger, |d| {
                        d.child(
                            Button::new("insp-node-del")
                                .icon(IconName::Trash)
                                .xsmall()
                                .ghost()
                                .tooltip("Delete step")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_node(&nid_del, window, cx);
                                })),
                        )
                    }),
            )
            .child(labeled_field("Step label", Input::new(&self.node_label_input).small(), &tokens))
            .child(kind_specific)
            .child(div().w_full().h(px(1.0)).bg(tokens.border_subtle))
            .child(section_heading("OUTGOING CONNECTIONS", &tokens))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(outgoing.into_iter().map(|e| {
                        let eid = e.id.clone();
                        let eid_c = eid.clone();
                        let target_name = wf
                            .node_by_id(&e.to)
                            .map(|n| n.label.clone())
                            .unwrap_or_else(|| e.to.clone());
                        let cc = edge_condition_color(e.condition, &tokens, &kt);
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(tokens.border_subtle)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(tokens.text)
                                    .truncate()
                                    .child(format!("→ {target_name}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("insp-ec-{eid_c}")))
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.5))
                                            .bg(cc.opacity(0.15))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(cc)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.cycle_edge_condition(&eid_c, cx);
                                            }))
                                            .child(e.condition.label()),
                                    )
                                    .child(
                                        Button::new(SharedString::from(format!("insp-ed-{eid}")))
                                            .icon(IconName::X)
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.delete_edge(&eid, cx);
                                            })),
                                    ),
                            )
                    })),
            )
            .when(!connect_candidates.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(connect_candidates.into_iter().map(|(tid, tlabel)| {
                            let from = nid.clone();
                            let to = tid.clone();
                            Button::new(SharedString::from(format!("conn-{from}-{to}")))
                                .label(format!("+ → {}", truncate_one_line(&tlabel, 18)))
                                .xsmall()
                                .outline()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.connect_nodes(
                                        from.clone(),
                                        to.clone(),
                                        EdgeCondition::Always,
                                        cx,
                                    );
                                }))
                        })),
                )
            })
            .into_any_element()
    }

    fn render_trigger_node_inspector(
        &self,
        trigger: &TriggerSpec,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let port = self.snapshot.webhook.port;

        let mode_row = div()
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .child(chip_button(
                "trig-mode-sched".into(),
                "Schedule",
                matches!(trigger, TriggerSpec::Schedule(_)),
                tokens.accent,
                &tokens,
                cx.listener(|this, _, window, cx| {
                    this.mutate_selected_node(
                        |n| {
                            n.kind = WorkflowNodeKind::Trigger {
                                trigger: TriggerSpec::Schedule(ScheduleSpec::default()),
                            };
                        },
                        cx,
                    );
                    this.sync_inspector_inputs(window, cx);
                }),
            ))
            .children(EventSource::ALL.iter().copied().map(|src| {
                let active = matches!(trigger, TriggerSpec::Event(f) if f.source == src);
                chip_button(
                    SharedString::from(format!("trig-mode-{}", src.id())),
                    src.label(),
                    active,
                    super::event_source_color(src, &tokens, &kt),
                    &tokens,
                    cx.listener(move |this, _, window, cx| {
                        this.mutate_selected_node(
                            |n| {
                                n.kind = WorkflowNodeKind::Trigger {
                                    trigger: TriggerSpec::Event(EventTriggerFilter::new(src)),
                                };
                            },
                            cx,
                        );
                        this.sync_inspector_inputs(window, cx);
                    }),
                )
            }))
            .child(chip_button(
                "trig-mode-manual".into(),
                "Manual",
                matches!(trigger, TriggerSpec::Manual),
                tokens.text_muted,
                &tokens,
                cx.listener(|this, _, window, cx| {
                    this.mutate_selected_node(
                        |n| {
                            n.kind = WorkflowNodeKind::Trigger {
                                trigger: TriggerSpec::Manual,
                            };
                        },
                        cx,
                    );
                    this.sync_inspector_inputs(window, cx);
                }),
            ));

        let detail: AnyElement = match trigger {
            TriggerSpec::Schedule(spec) => {
                let tz = local_tz_offset_secs();
                let now = automations_now_ms();
                let next_runs = CronSchedule::parse(&spec.cron)
                    .map(|c| {
                        c.occurrences_in_range(
                            now,
                            now.saturating_add(31 * 86_400 * 1_000),
                            tz,
                            3,
                        )
                    })
                    .unwrap_or_default();
                let human = describe_cron_human(&spec.cron);
                let is_err = CronSchedule::parse(&spec.cron).is_err();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(labeled_field("Cron expression (5 fields)", Input::new(&self.cron_input).small(), &tokens))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if is_err { kt.danger } else { tokens.text_muted })
                            .child(human),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(CRON_PRESETS.iter().map(|preset| {
                                let cron_str = preset.cron;
                                chip_button(
                                    SharedString::from(format!("cron-p-{}", preset.label)),
                                    preset.label,
                                    spec.cron.trim() == cron_str,
                                    tokens.accent,
                                    &tokens,
                                    cx.listener(move |this, _, window, cx| {
                                        this.mutate_selected_node(
                                            |n| {
                                                if let WorkflowNodeKind::Trigger {
                                                    trigger: TriggerSpec::Schedule(s),
                                                } = &mut n.kind
                                                {
                                                    s.cron = cron_str.to_string();
                                                }
                                            },
                                            cx,
                                        );
                                        this.sync_inspector_inputs(window, cx);
                                    }),
                                )
                            })),
                    )
                    .when(!next_runs.is_empty(), |d| {
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(px(7.0))
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(tokens.text_faint)
                                        .child("UPCOMING RUNS"),
                                )
                                .children(next_runs.into_iter().map(|ts| {
                                    let dt = CivilDateTime::from_unix_ms(ts, tz);
                                    div()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(tokens.text_muted)
                                        .child(format!(
                                            "{} · {}",
                                            dt.date.format_long(),
                                            dt.format_hh_mm()
                                        ))
                                })),
                        )
                    })
                    .into_any_element()
            }
            TriggerSpec::Event(filter) => {
                let src = filter.source;
                let src_c = super::event_source_color(src, &tokens, &kt);
                let url = format!("http://127.0.0.1:{port}{}", src.webhook_path());
                let url_copy = url.clone();

                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(section_heading("EVENT TYPES", &tokens))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(src.default_event_types().iter().copied().map(|ev_ty| {
                                let active = filter.event_types.iter().any(|x| x == ev_ty);
                                chip_button(
                                    SharedString::from(format!("ev-ty-{ev_ty}")),
                                    ev_ty,
                                    active,
                                    src_c,
                                    &tokens,
                                    cx.listener(move |this, _, _, cx| {
                                        this.mutate_selected_node(
                                            |n| {
                                                if let WorkflowNodeKind::Trigger {
                                                    trigger: TriggerSpec::Event(f),
                                                } = &mut n.kind
                                                {
                                                    if let Some(pos) =
                                                        f.event_types.iter().position(|x| x == ev_ty)
                                                    {
                                                        f.event_types.remove(pos);
                                                    } else {
                                                        f.event_types.push(ev_ty.to_string());
                                                    }
                                                }
                                            },
                                            cx,
                                        );
                                    }),
                                )
                            })),
                    )
                    .child(labeled_field(
                        match src {
                            EventSource::GitHub => "Repository filter",
                            EventSource::Slack => "Workspace / team filter",
                            EventSource::Linear => "Team key filter",
                            EventSource::Sentry => "Project slug filter",
                        },
                        Input::new(&self.filter_repo_input).small(),
                        &tokens,
                    ))
                    .child(labeled_field(
                        match src {
                            EventSource::GitHub => "Branch or label filter",
                            EventSource::Slack => "Channel filter",
                            EventSource::Linear => "State or label filter",
                            EventSource::Sentry => "Level or environment filter",
                        },
                        Input::new(&self.filter_branch_input).small(),
                        &tokens,
                    ))
                    .child(labeled_field(
                        "Title / body contains",
                        Input::new(&self.filter_text_input).small(),
                        &tokens,
                    ))
                    .child(
                        div()
                            .p(px(8.0))
                            .rounded(px(7.0))
                            .border_1()
                            .border_color(tokens.border_subtle)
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
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text_faint)
                                            .child("LOCAL WEBHOOK ENDPOINT"),
                                    )
                                    .child(
                                        Button::new("insp-copy-wh-url")
                                            .icon(if self.is_recently_copied("insp-wh") {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            })
                                            .xsmall()
                                            .ghost()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    url_copy.clone(),
                                                ));
                                                this.mark_copied("insp-wh", cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_muted)
                                    .child(url),
                            ),
                    )
                    .child(
                        Button::new("insp-sim-sample-event")
                            .label(format!("Simulate sample {} event", src.label()))
                            .icon(event_source_icon(src))
                            .small()
                            .outline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let ev = sample_event_for_source(src);
                                if let Some(wf) = this.active_workflow().cloned()
                                    && let Some(rid) = this.runtime.launch_workflow_run(
                                        wf.id,
                                        RunMode::Simulation,
                                        term_core::RunTriggerKind::Event(src),
                                        format!("Sample {} · {}", src.label(), ev.title),
                                        Some(ev),
                                        this.sim_fail_branch,
                                    )
                                {
                                    this.active_run_id = Some(rid);
                                    this.run_drawer_open = true;
                                    this.snapshot = this.runtime.snapshot();
                                    this.last_revision = this.runtime.revision();
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            }
            TriggerSpec::Manual => div()
                .text_size(px(11.5))
                .text_color(tokens.text_muted)
                .child("Runs on demand when you click Simulate or Run live.")
                .into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading("TRIGGER SOURCE", &tokens))
            .child(mode_row)
            .child(detail)
            .into_any_element()
    }

    fn render_agent_node_inspector(
        &self,
        thinking: &str,
        approval_mode: &str,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let vars = [
            "{{event.title}}",
            "{{event.body}}",
            "{{event.branch}}",
            "{{prev.output}}",
        ];
        let thinking_levels = ["auto", "off", "low", "medium", "high", "xhigh"];
        let approval_modes = ["yolo", "write", "always-ask"];

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(labeled_field(
                "OMP prompt template",
                Textarea::new(&self.agent_prompt_input),
                &tokens,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(vars.into_iter().map(|var| {
                        Button::new(SharedString::from(format!("ins-var-{var}")))
                            .label(var)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Agent { prompt, .. } = &mut n.kind
                                        {
                                            if !prompt.is_empty() && !prompt.ends_with(' ') {
                                                prompt.push(' ');
                                            }
                                            prompt.push_str(var);
                                        }
                                    },
                                    cx,
                                );
                                this.sync_inspector_inputs(window, cx);
                            }))
                    })),
            )
            .child(labeled_field(
                "Model (blank = OMP default)",
                Input::new(&self.agent_model_input).small(),
                &tokens,
            ))
            .child(section_heading("THINKING EFFORT", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(thinking_levels.into_iter().map(|lvl| {
                        chip_button(
                            SharedString::from(format!("ag-thk-{lvl}")),
                            lvl,
                            thinking.eq_ignore_ascii_case(lvl),
                            tokens.accent,
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Agent { thinking, .. } =
                                            &mut n.kind
                                        {
                                            *thinking = lvl.to_string();
                                        }
                                    },
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(tokens.text)
                            .child("Readonly tools only"),
                    )
                    .child(
                        Switch::new("ag-readonly-sw")
                            .checked(read_only)
                            .xsmall()
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                let v = *checked;
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Agent { read_only, .. } =
                                            &mut n.kind
                                        {
                                            *read_only = v;
                                        }
                                    },
                                    cx,
                                );
                            })),
                    ),
            )
            .when(!read_only, |d| {
                d.child(section_heading("APPROVAL MODE", &tokens)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.0))
                        .children(approval_modes.into_iter().map(|ap| {
                            chip_button(
                                SharedString::from(format!("ag-ap-{ap}")),
                                ap,
                                approval_mode.eq_ignore_ascii_case(ap),
                                tokens.accent,
                                &tokens,
                                cx.listener(move |this, _, _, cx| {
                                    this.mutate_selected_node(
                                        |n| {
                                            if let WorkflowNodeKind::Agent {
                                                approval_mode, ..
                                            } = &mut n.kind
                                            {
                                                *approval_mode = ap.to_string();
                                            }
                                        },
                                        cx,
                                    );
                                }),
                            )
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().flex_1().child(labeled_field(
                            "Max cost ($)",
                            Input::new(&self.agent_cost_input).small(),
                            &tokens,
                        )),
                    )
                    .child(
                        div().flex_1().child(labeled_field(
                            "Timeout (s)",
                            Input::new(&self.agent_timeout_input).small(),
                            &tokens,
                        )),
                    ),
            )
            .child(labeled_field(
                "Tools allowlist (optional)",
                Input::new(&self.agent_tools_input).small(),
                &tokens,
            ))
            .into_any_element()
    }

    fn render_tests_node_inspector(
        &self,
        sim_outcome: SimMockOutcome,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(labeled_field(
                "Test command",
                Input::new(&self.test_cmd_input).small(),
                &tokens,
            ))
            .child(labeled_field(
                "Relative subdirectory (optional)",
                Input::new(&self.test_subdir_input).small(),
                &tokens,
            ))
            .child(labeled_field(
                "Timeout (seconds)",
                Input::new(&self.test_timeout_input).small(),
                &tokens,
            ))
            .child(section_heading("SIMULATION OUTCOME", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(SimMockOutcome::ALL.iter().copied().map(|o| {
                        let col = match o {
                            SimMockOutcome::ForceFail => kt.danger,
                            SimMockOutcome::ForcePass => kt.success,
                            SimMockOutcome::Auto => tokens.accent,
                        };
                        chip_button(
                            SharedString::from(format!("test-sim-{o:?}")),
                            o.label(),
                            sim_outcome == o,
                            col,
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Tests { sim_outcome, .. } =
                                            &mut n.kind
                                        {
                                            *sim_outcome = o;
                                        }
                                    },
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .into_any_element()
    }

    fn render_git_node_inspector(
        &self,
        operation: GitOperation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading("GIT OPERATION", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(GitOperation::ALL.iter().copied().map(|op| {
                        chip_button(
                            SharedString::from(format!("git-op-{op:?}")),
                            op.label(),
                            operation == op,
                            tokens.ansi_palette[3],
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Git { operation, .. } = &mut n.kind
                                        {
                                            *operation = op;
                                        }
                                    },
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .when(
                matches!(operation, GitOperation::CreateBranch | GitOperation::Push),
                |d| {
                    d.child(labeled_field(
                        "Branch name",
                        Input::new(&self.git_branch_input).small(),
                        &tokens,
                    ))
                },
            )
            .when(operation == GitOperation::StageAndCommit, |d| {
                d.child(labeled_field(
                    "Commit message",
                    Input::new(&self.git_commit_input).small(),
                    &tokens,
                ))
            })
            .when(operation == GitOperation::CreatePr, |d| {
                d.child(labeled_field(
                    "Pull request title",
                    Input::new(&self.git_pr_title_input).small(),
                    &tokens,
                ))
                .child(labeled_field(
                    "Pull request body",
                    Textarea::new(&self.git_pr_body_input),
                    &tokens,
                ))
            })
            .when(operation == GitOperation::Custom, |d| {
                d.child(labeled_field(
                    "Git arguments (after `git`)",
                    Input::new(&self.git_custom_input).small(),
                    &tokens,
                ))
            })
            .when(operation.is_mutating(), |d| {
                d.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(6.5))
                        .bg(kt.warning.opacity(0.10))
                        .border_1()
                        .border_color(kt.warning.opacity(0.28))
                        .text_size(px(11.0))
                        .text_color(tokens.text_muted)
                        .child("Mutating Git step — Simulation previews the exact command and repo status without modifying git state."),
                )
            })
            .into_any_element()
    }

    fn render_condition_node_inspector(
        &self,
        rule: ConditionRule,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading("EVALUATION RULE", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(ConditionRule::ALL.iter().copied().map(|r| {
                        chip_button(
                            SharedString::from(format!("cond-r-{r:?}")),
                            r.label(),
                            rule == r,
                            tokens.ansi_palette[5],
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Condition { rule, .. } = &mut n.kind
                                        {
                                            *rule = r;
                                        }
                                    },
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .when(rule.needs_pattern(), |d| {
                d.child(labeled_field(
                    "Match pattern",
                    Input::new(&self.cond_pattern_input).small(),
                    &tokens,
                ))
            })
            .into_any_element()
    }

    fn render_notify_node_inspector(
        &self,
        severity: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let severities = [
            ("info", "Info", kt.info),
            ("completed", "Completed", kt.success),
            ("needs-input", "Needs input", kt.warning),
            ("error", "Error", kt.danger),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(labeled_field(
                "Title",
                Input::new(&self.notify_title_input).small(),
                &tokens,
            ))
            .child(labeled_field(
                "Body",
                Textarea::new(&self.notify_body_input),
                &tokens,
            ))
            .child(section_heading("SEVERITY", &tokens))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(severities.into_iter().map(|(key, lbl, col)| {
                        chip_button(
                            SharedString::from(format!("notif-sev-{key}")),
                            lbl,
                            severity.eq_ignore_ascii_case(key),
                            col,
                            &tokens,
                            cx.listener(move |this, _, _, cx| {
                                this.mutate_selected_node(
                                    |n| {
                                        if let WorkflowNodeKind::Notify { severity, .. } =
                                            &mut n.kind
                                        {
                                            *severity = key.to_string();
                                        }
                                    },
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .into_any_element()
    }

    // ── Bottom Collapsible Run / Simulation Drawer ───────────────────────────

    fn render_run_drawer(&self, run: &WorkflowRun, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.global::<AppThemeState>().tokens.clone();
        let kt = cx.theme().clone();
        let hover_bg = tokens.hover_bg;
        let run_c = run_status_color(run.status, run.mode, &tokens, &kt);
        let selected_step: Option<&StepRunRecord> = self
            .selected_step_node_id
            .as_deref()
            .and_then(|nid| run.step_for_node(nid))
            .or_else(|| {
                run.steps
                    .iter()
                    .find(|s| s.status == StepRunStatus::Running || s.status == StepRunStatus::Failed)
            })
            .or_else(|| run.steps.first());

        let is_sim_ready = run.mode == RunMode::Simulation
            && matches!(run.status, RunStatus::Succeeded | RunStatus::Warning);

        div()
            .id("workflow-run-drawer")
            .w_full()
            .h(px(238.0))
            .flex_none()
            .bg(if tokens.is_dark {
                mix_hsla(tokens.pane_bg, tokens.surface_dialog, 0.45)
            } else {
                mix_hsla(tokens.pane_bg, tokens.surface_dialog, 0.55)
            })
            .border_t_1()
            .border_color(tokens.border_strong)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(36.0))
                    .px(px(12.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(6.5))
                                    .py(px(2.0))
                                    .rounded(px(4.5))
                                    .bg(run_c.opacity(0.16))
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(run_c)
                                    .child(if run.mode == RunMode::Simulation {
                                        "SIMULATION · DRY RUN"
                                    } else {
                                        "LIVE RUN"
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tokens.text)
                                    .child(run.status.label(run.mode)),
                            )
                            .child(
                                div()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .truncate()
                                    .child(format!(
                                        "{} · {}{}",
                                        format_duration_compact(run.duration_ms()),
                                        run.trigger_detail,
                                        if run.total_cost_usd > 0.0 {
                                            format!(" · ${:.3}", run.total_cost_usd)
                                        } else {
                                            String::new()
                                        }
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(is_sim_ready, |d| {
                                d.child(
                                    Button::new("drawer-promote-live")
                                        .label("Run live now")
                                        .icon(IconName::Play)
                                        .xsmall()
                                        .primary()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.start_live_run(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("drawer-close-btn")
                                    .icon(IconName::X)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.run_drawer_open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    // Left step timeline
                    .child(
                        div()
                            .id("run-drawer-steps")
                            .w(px(230.0))
                            .h_full()
                            .flex_none()
                            .overflow_y_scrollbar()
                            .border_r_1()
                            .border_color(tokens.border_subtle)
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .children(run.steps.iter().map(|st| {
                                let nid = st.node_id.clone();
                                let sc = step_status_color(st.status, &tokens, &kt);
                                let sel = selected_step
                                    .is_some_and(|cur| cur.node_id == st.node_id);
                                div()
                                    .id(SharedString::from(format!("dr-step-{nid}")))
                                    .px(px(8.0))
                                    .py(px(5.5))
                                    .rounded(px(6.0))
                                    .when(sel, |d| {
                                        d.bg(tokens.active_bg)
                                            .border_1()
                                            .border_color(tokens.border_strong)
                                    })
                                    .when(!sel, |d| d.hover(move |s| s.bg(hover_bg)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_step_node_id = Some(nid.clone());
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .w(px(6.5))
                                                    .h(px(6.5))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(sc),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(tokens.text)
                                                    .truncate()
                                                    .child(st.node_label.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(sc)
                                            .child(st.status.label(run.mode)),
                                    )
                            })),
                    )
                    // Right step output & preflight detail
                    .child(
                        div()
                            .id("run-drawer-detail")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scrollbar()
                            .p(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .when_some(selected_step, |d, st| {
                                let sid_opt = st.omp_session_id.clone();
                                let cwd_for_open = PathBuf::from(&run.cwd);
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(tokens.text)
                                                        .child(st.node_label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(tokens.ui_mono.clone())
                                                        .text_size(px(10.5))
                                                        .text_color(tokens.text_faint)
                                                        .child(format_duration_compact(
                                                            st.duration_ms(),
                                                        )),
                                                ),
                                        )
                                        .when_some(sid_opt, |r, sid| {
                                            r.child(
                                                Button::new("drawer-open-omp-sess")
                                                    .label("Open in OMP Agent")
                                                    .icon(IconName::ExternalLink)
                                                    .xsmall()
                                                    .outline()
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.emit(
                                                            AutomationsPaneEvent::OpenOmpSession {
                                                                session_id: sid.clone(),
                                                                cwd: cwd_for_open.clone(),
                                                            },
                                                        );
                                                    })),
                                            )
                                        }),
                                )
                                .when(!st.command_preview.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px(px(8.0))
                                            .py(px(5.0))
                                            .rounded(px(5.5))
                                            .bg(tokens.term_bg.opacity(0.65))
                                            .border_1()
                                            .border_color(tokens.border_subtle)
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_muted)
                                            .child(format!("$ {}", st.command_preview)),
                                    )
                                })
                                .when(!st.warnings.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .p(px(7.0))
                                            .rounded(px(6.0))
                                            .bg(kt.warning.opacity(0.10))
                                            .border_1()
                                            .border_color(kt.warning.opacity(0.30))
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .children(st.warnings.iter().map(|w| {
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(kt.warning)
                                                    .child(format!("! {w}"))
                                            })),
                                    )
                                })
                                .child(
                                    div()
                                        .p(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(tokens.term_bg.opacity(0.45))
                                        .border_1()
                                        .border_color(tokens.border_subtle)
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(11.0))
                                        .text_color(tokens.text)
                                        .child(if st.output.trim().is_empty() {
                                            st.summary.clone()
                                        } else {
                                            st.output.clone()
                                        }),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

trait InspectorLabelExt: Styled {
    fn font_size_label(self, tokens: &ThemeTokens) -> Self {
        self.font_family(tokens.ui_sans.clone())
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
    }
}

impl InspectorLabelExt for gpui_kit::Div {}

pub(super) fn section_heading(title: &str, tokens: &ThemeTokens) -> AnyElement {
    div()
        .font_family(tokens.ui_sans.clone())
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tokens.text_faint)
        .child(title.to_string())
        .into_any_element()
}

pub(super) fn labeled_field(
    label: &str,
    control: impl IntoElement,
    tokens: &ThemeTokens,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text_muted)
                .child(label.to_string()),
        )
        .child(control)
        .into_any_element()
}

pub(super) fn chip_button(
    id: SharedString,
    label: &str,
    active: bool,
    accent: Hsla,
    tokens: &ThemeTokens,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    div()
        .id(id)
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if active {
            accent.opacity(0.65)
        } else {
            tokens.border_subtle
        })
        .when(active, |d| d.bg(accent.opacity(0.16)))
        .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active { tokens.text } else { tokens.text_muted })
        .on_click(on_click)
        .child(label.to_string())
        .into_any_element()
}
